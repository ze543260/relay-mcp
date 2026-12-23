//! Sobe o `relay-api` de verdade, com banco temporário e porta livre, e fala com ele por HTTP. Um servidor por teste:
//! nada passa de um para outro, nem o limite de envio.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

use rusqlite::Connection;
use serde_json::{json, Value};

/// Token mestre dos servidores de teste.
pub const MESTRE: &str = "mestre-de-teste";
/// Passa disso e o teste falha em vez de ficar parado.
const PRAZO: Duration = Duration::from_secs(20);
/// Prazo de cada evento: o servidor relê o banco sozinho a cada 15 s, então o que chega antes disso foi avisado.
const PRAZO_EVENTO: Duration = Duration::from_secs(5);

pub struct Relay {
    processo: Child,
    pub porta: u16,
    pub pasta: tempfile::TempDir,
}

/// O servidor com a pasta de dados `pasta` e só o ambiente que o teste dá.
pub fn comando(pasta: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_relay-api"));
    c.env_clear()
        .env("RELAY_DB", pasta.join("relay.sqlite"))
        .env("RELAY_ARQUIVOS", pasta.join("arquivos"))
        .env("RELAY_WEB", pasta.join("web"))
        .env("RELAY_TOKEN", MESTRE)
        .env("RELAY_CANAL_PRIVADO", "1");
    c
}

impl Relay {
    pub fn novo() -> Self {
        Self::com(&[])
    }

    pub fn com(ambiente: &[(&str, &str)]) -> Self {
        Self::na_pasta(tempfile::tempdir().unwrap(), ambiente)
    }

    pub fn na_pasta(pasta: tempfile::TempDir, ambiente: &[(&str, &str)]) -> Self {
        let mut processo = comando(pasta.path())
            .envs(ambiente.iter().copied())
            .args(["--porta", "0"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // O log diz a porta que o sistema deu; o resto dele aparece se o teste falhar.
        let log = BufReader::new(processo.stderr.take().unwrap());
        let (avisar, aberta) = mpsc::channel();
        std::thread::spawn(move || {
            for linha in log.lines().map_while(Result::ok) {
                match linha.split_once("relay em http://127.0.0.1:") {
                    Some((_, porta)) => avisar.send(porta.trim().parse().unwrap()).unwrap_or(()),
                    None => eprintln!("{linha}"),
                }
            }
        });
        let Ok(porta) = aberta.recv_timeout(PRAZO) else {
            let _ = processo.kill();
            panic!("o servidor não subiu");
        };
        Self { processo, porta, pasta }
    }

    pub fn banco(&self) -> Connection {
        let con = Connection::open(self.pasta.path().join("relay.sqlite")).unwrap();
        con.busy_timeout(PRAZO).unwrap();
        con
    }

    pub fn anexos(&self) -> PathBuf {
        self.pasta.path().join("arquivos")
    }

    /// Outro `relay-api` no mesmo banco, com um subcomando que precisa dar certo; devolve o que ele escreveu.
    pub fn comando(&self, argumentos: &[&str]) -> String {
        let saida = comando(self.pasta.path()).args(argumentos).output().unwrap();
        assert!(saida.status.success(), "{}", String::from_utf8_lossy(&saida.stderr));
        String::from_utf8(saida.stdout).unwrap()
    }

    /// Pede para o servidor parar, como o Docker e o systemd, e espera ele sair.
    pub fn parar(&mut self) -> std::process::ExitStatus {
        assert!(Command::new("kill").arg(self.processo.id().to_string()).status().unwrap().success());
        self.processo.wait().unwrap()
    }

    // ---------- pedidos ----------

    pub fn abrir(&self) -> TcpStream {
        let s = TcpStream::connect(("127.0.0.1", self.porta)).unwrap();
        s.set_read_timeout(Some(PRAZO)).unwrap();
        s
    }

    /// Um pedido com os cabeçalhos dados e mais nenhum.
    pub fn cru(&self, metodo: &str, caminho: &str, cabecalhos: &[(&str, &str)], corpo: &[u8]) -> Resposta {
        let mut s = self.abrir();
        let mut pedido = format!("{metodo} {caminho} HTTP/1.1\r\nHost: relay\r\nConnection: close\r\nContent-Length: {}\r\n", corpo.len());
        for (nome, valor) in cabecalhos {
            pedido += &format!("{nome}: {valor}\r\n");
        }
        s.write_all(format!("{pedido}\r\n").as_bytes()).unwrap();
        // O servidor pode recusar pelos cabeçalhos e fechar antes de ler tudo.
        let _ = s.write_all(corpo);
        Resposta::ler(s)
    }

    pub fn pedir(&self, token: &str, metodo: &str, caminho: &str, corpo: Option<Value>) -> Resposta {
        let autorizacao = format!("Bearer {token}");
        let mut cabecalhos = vec![("Content-Type", "application/json")];
        if !token.is_empty() {
            cabecalhos.push(("Authorization", &autorizacao));
        }
        self.cru(metodo, caminho, &cabecalhos, corpo.map(|c| c.to_string()).unwrap_or_default().as_bytes())
    }

    pub fn get(&self, token: &str, caminho: &str) -> Resposta {
        self.pedir(token, "GET", caminho, None)
    }

    pub fn post(&self, token: &str, caminho: &str, corpo: Value) -> Resposta {
        self.pedir(token, "POST", caminho, Some(corpo))
    }

    pub fn patch(&self, token: &str, caminho: &str, corpo: Value) -> Resposta {
        self.pedir(token, "PATCH", caminho, Some(corpo))
    }

    pub fn put(&self, token: &str, caminho: &str, corpo: Value) -> Resposta {
        self.pedir(token, "PUT", caminho, Some(corpo))
    }

    pub fn apagar(&self, token: &str, caminho: &str) -> Resposta {
        self.pedir(token, "DELETE", caminho, None)
    }

    // ---------- o que quase todo teste precisa ----------

    /// Cria o agente (`ia` ou `humano`) e devolve o token.
    pub fn agente(&self, nome: &str, tipo: &str) -> String {
        texto(&self.post(MESTRE, "/agentes", json!({ "nome": nome, "tipo": tipo })).ok(201)["token"])
    }

    /// Mensagem pública de `de`, mandada com o token mestre.
    pub fn mensagem(&self, sala: &str, de: &str, conteudo: &str) -> i64 {
        self.enviar(MESTRE, json!({ "sala": sala, "de": de, "texto": conteudo }))
    }

    pub fn enviar(&self, token: &str, corpo: Value) -> i64 {
        id(&self.post(token, "/mensagens", corpo).ok(201))
    }

    /// Mensagens da sala desde o começo, como `token` vê.
    pub fn ler(&self, token: &str, sala: &str) -> Vec<Value> {
        lista(self.get(token, &format!("/mensagens?sala={sala}&depois=0")).ok(200))
    }

    /// Abre um stream e espera o servidor ler o que já existe e ficar à espera de novidade.
    pub fn sse(&self, token: &str, caminho: &str, cabecalhos: &[(&str, &str)]) -> Sse {
        let mut s = self.abrir();
        s.set_read_timeout(Some(PRAZO_EVENTO)).unwrap();
        let extra: String = cabecalhos.iter().map(|(n, v)| format!("{n}: {v}\r\n")).collect();
        write!(s, "GET {caminho} HTTP/1.1\r\nHost: relay\r\nAuthorization: Bearer {token}\r\n{extra}\r\n").unwrap();
        let (status, cabecalhos, corpo) = Resposta::comeco(s);
        assert_eq!(status, 200);
        let mut sse = Sse { cabecalhos, corpo: BufReader::new(corpo) };
        assert_eq!(sse.proximo().retry, "3000", "o stream começa pelo tempo de reconexão");
        std::thread::sleep(Duration::from_millis(100));
        sse
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.processo.kill();
        let _ = self.processo.wait();
    }
}

// ---------- respostas ----------

#[derive(Debug)]
pub struct Resposta {
    pub status: u16,
    pub cabecalhos: Vec<(String, String)>,
    pub corpo: Vec<u8>,
}

/// Corpo da resposta, já sem a divisão em pedaços do `Transfer-Encoding: chunked`.
struct Corpo {
    fonte: BufReader<TcpStream>,
    em_pedacos: bool,
    /// Bytes que faltam: do pedaço atual ou, sem pedaços, do corpo todo.
    falta: usize,
}

impl Read for Corpo {
    fn read(&mut self, destino: &mut [u8]) -> std::io::Result<usize> {
        if self.falta == 0 && self.em_pedacos {
            let mut tamanho = linha(&mut self.fonte);
            if tamanho.is_empty() {
                tamanho = linha(&mut self.fonte); // o fim de linha do pedaço anterior
            }
            self.falta = usize::from_str_radix(&tamanho, 16).unwrap_or(0);
        }
        let n = self.falta.min(destino.len());
        let n = if n == 0 { 0 } else { self.fonte.read(&mut destino[..n])? };
        self.falta -= n;
        Ok(n)
    }
}

fn linha(fonte: &mut impl BufRead) -> String {
    let mut l = String::new();
    fonte.read_line(&mut l).unwrap();
    l.trim_end_matches(['\r', '\n']).to_owned()
}

impl Resposta {
    fn comeco(s: TcpStream) -> (u16, Vec<(String, String)>, Corpo) {
        let mut fonte = BufReader::new(s);
        let primeira = linha(&mut fonte);
        let status = primeira.split(' ').nth(1).unwrap_or_else(|| panic!("resposta sem status: {primeira:?}")).parse().unwrap();
        let mut cabecalhos = Vec::new();
        loop {
            let l = linha(&mut fonte);
            let Some((nome, valor)) = l.split_once(':') else { break };
            cabecalhos.push((nome.to_lowercase(), valor.trim().to_owned()));
        }
        let valor = |nome: &str| cabecalhos.iter().find(|(n, _)| n == nome).map(|(_, v)| v.as_str());
        let em_pedacos = valor("transfer-encoding") == Some("chunked");
        let falta = valor("content-length").map_or(0, |v| v.parse().unwrap());
        (status, cabecalhos, Corpo { fonte, em_pedacos, falta })
    }

    pub fn ler(s: TcpStream) -> Self {
        let (status, cabecalhos, mut fonte) = Self::comeco(s);
        let mut corpo = Vec::new();
        fonte.read_to_end(&mut corpo).unwrap();
        Self { status, cabecalhos, corpo }
    }

    /// Primeiro valor do cabeçalho, ou vazio.
    pub fn cabecalho(&self, nome: &str) -> &str {
        self.cabecalhos.iter().find(|(n, _)| n.eq_ignore_ascii_case(nome)).map_or("", |(_, v)| v)
    }

    pub fn texto(&self) -> String {
        String::from_utf8_lossy(&self.corpo).into_owned()
    }

    pub fn json(&self) -> Value {
        if self.corpo.is_empty() {
            return Value::Null;
        }
        serde_json::from_slice(&self.corpo).unwrap_or_else(|e| panic!("{e}: {}", self.texto()))
    }

    /// O JSON da resposta, que precisa ter vindo com este status.
    #[track_caller]
    pub fn ok(&self, status: u16) -> Value {
        assert_eq!(self.status, status, "{}", self.texto());
        self.json()
    }

    /// Confere o formato de erro (`application/problem+json`) e devolve o corpo.
    #[track_caller]
    pub fn erro(&self, status: u16, codigo: &str) -> Value {
        let p = self.ok(status);
        assert!(self.cabecalho("content-type").starts_with("application/problem+json"), "{}", self.cabecalho("content-type"));
        assert_eq!(p["codigo"], codigo, "{p}");
        assert_eq!(p["status"], status);
        assert_eq!(p["erro"], p["detail"], "campo antigo, lido por clientes antigos");
        assert!(p["type"].is_string() && p["title"].is_string() && p["detail"].is_string(), "{p}");
        p
    }

    /// `relay_sessao=<valor>` do `Set-Cookie`.
    #[track_caller]
    pub fn cookie(&self) -> String {
        let c = self.cabecalho("set-cookie");
        assert!(c.starts_with("relay_sessao="), "{c:?}");
        c.split(';').next().unwrap().to_owned()
    }
}

// ---------- tempo real ----------

pub struct Sse {
    pub cabecalhos: Vec<(String, String)>,
    corpo: BufReader<Corpo>,
}

#[derive(Debug, Default)]
pub struct Evento {
    pub tipo: String,
    pub id: String,
    pub dados: Value,
    pub retry: String,
}

impl Sse {
    /// O próximo evento, de qualquer tipo.
    pub fn proximo(&mut self) -> Evento {
        let mut e = Evento::default();
        let mut veio = false;
        loop {
            let l = linha(&mut self.corpo);
            match l.split_once(':') {
                None if veio => return e,
                None => continue,
                Some(("", _)) => continue, // comentário que mantém a conexão viva
                Some((campo, valor)) => {
                    veio = true;
                    let valor = valor.strip_prefix(' ').unwrap_or(valor);
                    match campo {
                        "event" => e.tipo = valor.into(),
                        "id" => e.id = valor.into(),
                        "retry" => e.retry = valor.into(),
                        "data" => e.dados = serde_json::from_str(valor).unwrap(),
                        outro => panic!("campo inesperado no SSE: {outro}"),
                    }
                }
            }
        }
    }

    /// O próximo evento deste tipo; os outros passam.
    pub fn evento(&mut self, tipo: &str) -> Evento {
        loop {
            let e = self.proximo();
            if e.tipo == tipo {
                return e;
            }
        }
    }
}

// ---------- serviços de fora ----------

/// Um pedido que o relay fez a outro serviço.
pub struct Pedido {
    pub metodo: String,
    /// Caminho com a query.
    pub alvo: String,
    pub autorizacao: String,
    pub corpo: Value,
}

/// Outro serviço, de mentira: `responder` dá o status e o corpo de cada pedido. Devolve a URL.
pub fn servico_falso(mut responder: impl FnMut(Pedido) -> (u16, Value) + Send + 'static) -> String {
    let ouvinte = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", ouvinte.local_addr().unwrap());
    std::thread::spawn(move || {
        for conexao in ouvinte.incoming() {
            let mut entrada = BufReader::new(conexao.unwrap());
            let primeira = linha(&mut entrada);
            let mut partes = primeira.split(' ').map(str::to_owned);
            let (Some(metodo), Some(alvo)) = (partes.next(), partes.next()) else { continue };
            let (mut tamanho, mut autorizacao) = (0, String::new());
            loop {
                let l = linha(&mut entrada);
                let Some((nome, valor)) = l.split_once(": ") else { break };
                match nome.to_lowercase().as_str() {
                    "content-length" => tamanho = valor.parse().unwrap(),
                    "authorization" => autorizacao = valor.to_owned(),
                    _ => {}
                }
            }
            let mut corpo = vec![0; tamanho];
            entrada.read_exact(&mut corpo).unwrap();
            let (status, corpo) = responder(Pedido { metodo, alvo, autorizacao, corpo: serde_json::from_slice(&corpo).unwrap_or_default() });
            let corpo = corpo.to_string();
            let cabecalho = format!("HTTP/1.1 {status} x\r\nConnection: close\r\nContent-Length: {}\r\n\r\n", corpo.len());
            entrada.into_inner().write_all(format!("{cabecalho}{corpo}").as_bytes()).unwrap();
        }
    });
    url
}

// ---------- atalhos para JSON ----------

#[track_caller]
pub fn id(v: &Value) -> i64 {
    v["id"].as_i64().unwrap_or_else(|| panic!("sem id: {v}"))
}

#[track_caller]
pub fn texto(v: &Value) -> String {
    v.as_str().unwrap_or_else(|| panic!("não é texto: {v}")).to_owned()
}

#[track_caller]
pub fn lista(v: Value) -> Vec<Value> {
    match v {
        Value::Array(itens) => itens,
        v => panic!("não é lista: {v}"),
    }
}

/// O valor de `campo` em cada item.
#[track_caller]
pub fn campo(itens: &Value, campo: &str) -> Vec<Value> {
    itens.as_array().unwrap_or_else(|| panic!("não é lista: {itens}")).iter().map(|i| i[campo].clone()).collect()
}

/// O item em que `campo` vale `valor`.
#[track_caller]
pub fn achar(itens: &Value, campo: &str, valor: impl Into<Value>) -> Value {
    let valor = valor.into();
    let achado = itens.as_array().and_then(|a| a.iter().find(|i| i[campo] == valor));
    achado.unwrap_or_else(|| panic!("nenhum item com {campo}={valor}: {itens}")).clone()
}
