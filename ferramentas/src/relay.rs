//! Cliente HTTP do relay, o mesmo para todos os subcomandos.
//!
//! Ambiente: `RELAY_URL` (http://127.0.0.1:8790), `RELAY_TOKEN` e `RELAY_NOME` (como este agente assina).

use std::time::Duration;

use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use regex::Regex;
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, USER_AGENT};
use reqwest::Method;
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;

/// Tempo de um pedido comum; espera longa passa o próprio.
pub const TEMPO: Duration = Duration::from_secs(15);
const SEGMENTO: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErroRelay {
    /// O relay respondeu que não (`problem+json`): o motivo é legível.
    Recusou { status: u16, detalhe: String },
    /// Não deu para falar com ele: fora do ar, tempo esgotado ou resposta que não é JSON.
    Rede(String),
}

impl std::fmt::Display for ErroRelay {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Recusou { status, detalhe } => write!(f, "relay recusou ({status}): {detalhe}"),
            Self::Rede(motivo) => write!(f, "relay indisponível: {motivo}"),
        }
    }
}

impl std::error::Error for ErroRelay {}

/// Um par `chave=valor` da query.
pub type Par<'a> = (&'a str, String);

/// Mensagem de uma sala, só com o que os agentes leem.
#[derive(Debug, Clone, Deserialize)]
pub struct Mensagem {
    pub id: i64,
    pub de: String,
    pub para: Option<String>,
    pub texto: String,
    #[serde(default)]
    pub anexos: Vec<Anexo>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Anexo {
    pub nome: String,
    pub tipo: String,
    pub url: String,
}

impl Mensagem {
    /// `jose`, ou `jose → lume` quando é privada.
    pub fn remetente(&self) -> String {
        match self.para.as_deref() {
            Some(para) if !para.is_empty() => format!("{} → {para}", self.de),
            _ => self.de.clone(),
        }
    }
}

#[derive(Clone)]
pub struct Relay {
    base: String,
    pub nome: String,
    token: String,
    mencao: Regex,
    http: reqwest::Client,
}

impl Relay {
    /// O token com que este cliente fala (o `/mcp` do servidor troca o cliente quando o token do pedido muda).
    pub fn token(&self) -> &str {
        &self.token
    }
}

/// O cliente de agora, trocável: no `/mcp` do servidor, cada pedido HTTP traz o token de quem fala.
#[derive(Clone)]
pub struct Conexao(std::sync::Arc<std::sync::RwLock<Relay>>);

impl Conexao {
    pub fn nova(relay: Relay) -> Self {
        Self(std::sync::Arc::new(std::sync::RwLock::new(relay)))
    }

    pub fn atual(&self) -> Relay {
        self.0.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    pub fn trocar(&self, relay: Relay) {
        *self.0.write().unwrap_or_else(std::sync::PoisonError::into_inner) = relay;
    }
}

pub fn env(nome: &str, padrao: &str) -> String {
    std::env::var(nome).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| padrao.to_owned())
}

/// O reqwest daqui não traz provedor de criptografia; o `ring` compila sem cmake em qualquer plataforma.
#[allow(deprecated)] // o rustls 0.23.48 aposentou o `ring` por não ter troca de chaves pós-quântica; aqui basta a clássica
pub fn preparar_tls() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Nome vindo de fora dentro do caminho (`/agentes/{nome}`): nunca vira outra rota.
pub fn segmento(texto: &str) -> String {
    utf8_percent_encode(texto, SEGMENTO).to_string()
}

/// Resposta no formato que o programa espera. Se o relay mudou, o erro diz qual campo.
pub fn tipar<T: DeserializeOwned>(resposta: Value) -> Result<T, ErroRelay> {
    serde_json::from_value(resposta).map_err(|e| ErroRelay::Rede(format!("resposta inesperada ({e})")))
}

impl Relay {
    /// `programa`: qual subcomando fala (`mcp`, `executor`…). O relay mostra na lista de aparelhos, com a máquina.
    pub fn do_ambiente(programa: &str) -> Self {
        Self::novo(programa, &env("RELAY_URL", "http://127.0.0.1:8790"), &env("RELAY_TOKEN", ""), &env("RELAY_NOME", "claude"))
    }

    pub fn novo(programa: &str, base: &str, token: &str, nome: &str) -> Self {
        let maquina: String = gethostname::gethostname().to_string_lossy().chars().take(40).collect();
        let agente = format!("relay-{programa}/{} ({maquina})", env!("CARGO_PKG_VERSION"));
        let mut fixos = HeaderMap::new();
        for (chave, valor) in [
            (AUTHORIZATION, format!("Bearer {token}")),
            (USER_AGENT, agente),
            (HeaderName::from_static("x-relay-nome"), nome.to_owned()),
            // O relay agrupa o que o agente escreve em execuções por origem (docs/PLANO-SIGILO.md, seção 5).
            (HeaderName::from_static("x-relay-origem"), programa.to_owned()),
        ] {
            // Token ou nome com quebra de linha não vira header: o relay responde 401 e o motivo aparece.
            if let Ok(v) = HeaderValue::from_bytes(valor.as_bytes()) {
                fixos.insert(chave, v);
            }
        }
        let http = reqwest::Client::builder().default_headers(fixos).build().expect("cliente HTTP");
        let mencao = Regex::new(&format!(r"(?i)@{}\b", regex::escape(nome))).expect("nome escapado");
        Self { base: base.trim_end_matches('/').to_owned(), nome: nome.to_owned(), token: token.to_owned(), mencao, http }
    }

    /// Mensagem de outra pessoa que é comigo: privada para mim ou com `@nome` no texto.
    pub fn me_chama(&self, m: &Mensagem) -> bool {
        m.de != self.nome && (m.para.as_deref() == Some(self.nome.as_str()) || self.mencao.is_match(&m.texto))
    }

    pub fn url(&self) -> &str {
        &self.base
    }

    pub async fn get(&self, caminho: &str, query: &[Par<'_>]) -> Result<Value, ErroRelay> {
        self.pedir(Method::GET, caminho, query, None, TEMPO).await
    }

    pub async fn enviar(&self, metodo: Method, caminho: &str, corpo: &Value) -> Result<Value, ErroRelay> {
        self.pedir(metodo, caminho, &[], Some(corpo), TEMPO).await
    }

    /// Resposta em JSON; sem corpo (204) é `null`.
    pub async fn pedir(&self, metodo: Method, caminho: &str, query: &[Par<'_>], corpo: Option<&Value>, tempo: Duration)
        -> Result<Value, ErroRelay> {
        let mut pedido = self.http.request(metodo, format!("{}{caminho}", self.base)).timeout(tempo).query(query);
        if let Some(c) = corpo {
            pedido = pedido.json(c);
        }
        Self::ler(pedido.send().await).await
    }

    /// Sobe um arquivo (`POST /arquivos`): os bytes vão no corpo, o nome na query.
    pub async fn subir(&self, query: &[Par<'_>], tipo: &str, bytes: Vec<u8>, tempo: Duration) -> Result<Value, ErroRelay> {
        let pedido = self.http.post(format!("{}/arquivos", self.base)).timeout(tempo).query(query).header("content-type", tipo).body(bytes);
        Self::ler(pedido.send().await).await
    }

    async fn ler(resposta: reqwest::Result<reqwest::Response>) -> Result<Value, ErroRelay> {
        // `without_url`: a URL pode ter dados da conversa (busca) e o erro vai para o log e para o modelo.
        let rede = |e: reqwest::Error| ErroRelay::Rede(motivo(&e.without_url()));
        let r = resposta.map_err(rede)?;
        let status = r.status();
        let bytes = r.bytes().await.map_err(rede)?;
        if !status.is_success() {
            let detalhe = serde_json::from_slice::<Value>(&bytes)
                .ok()
                .and_then(|v| v["detail"].as_str().filter(|d| !d.is_empty()).map(str::to_owned))
                .unwrap_or_else(|| status.canonical_reason().unwrap_or("sem motivo").to_owned());
            return Err(ErroRelay::Recusou { status: status.as_u16(), detalhe });
        }
        if bytes.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&bytes).map_err(|e| ErroRelay::Rede(format!("resposta que não é JSON ({e})")))
    }
}

/// O erro do reqwest e o que está por trás dele ("connection refused"), que é o que interessa a quem lê.
pub fn motivo(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        return "tempo esgotado".into();
    }
    let causas = std::iter::successors(std::error::Error::source(e), |c| c.source());
    causas.last().map_or_else(|| e.to_string(), ToString::to_string)
}

impl Relay {
    /// Para testar o que não fala com a rede (também os testes do `relay`, por isso fora de `cfg(test)`). Quem instala
    /// o provedor de criptografia é o `main`, que nos testes não roda.
    #[doc(hidden)]
    pub fn de_teste(nome: &str) -> Self {
        preparar_tls();
        Self::novo("teste", "http://127.0.0.1:1", "", nome)
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn nome_no_caminho_nao_escapa_da_rota() {
        assert_eq!(segmento("claude-jose.2"), "claude-jose.2");
        assert_eq!(segmento("../salas?x=1"), "..%2Fsalas%3Fx%3D1");
        assert_eq!(segmento("josé"), "jos%C3%A9");
    }

    fn mensagem(de: &str, para: Option<&str>, texto: &str) -> Mensagem {
        Mensagem { id: 1, de: de.into(), para: para.map(str::to_owned), texto: texto.into(), anexos: Vec::new() }
    }

    #[test]
    fn me_chama_com_mencao_ou_privada_de_outra_pessoa() {
        let r = Relay::de_teste("claude.jose");
        for texto in ["@claude.jose vem cá", "oi @CLAUDE.JOSE, tudo?", "(@claude.jose)", "a@claude.jose"] {
            assert!(r.me_chama(&mensagem("ana", None, texto)), "{texto}");
        }
        for texto in ["claude.jose", "@claude.josefa", "@claudexjose", "@claude"] {
            assert!(!r.me_chama(&mensagem("ana", None, texto)), "{texto}");
        }
        assert!(r.me_chama(&mensagem("ana", Some("claude.jose"), "oi")));
        assert!(!r.me_chama(&mensagem("ana", Some("bia"), "oi")));
        assert!(!r.me_chama(&mensagem("claude.jose", None, "sou o @claude.jose")));
    }

    #[test]
    fn remetente_mostra_a_privada() {
        assert_eq!(mensagem("jose", Some("lume"), "").remetente(), "jose → lume");
        assert_eq!(mensagem("jose", Some(""), "").remetente(), "jose");
        assert_eq!(mensagem("jose", None, "").remetente(), "jose");
    }

    #[test]
    fn erro_legivel() {
        let e = ErroRelay::Recusou { status: 403, detalhe: "Só o autor edita.".into() };
        assert_eq!(e.to_string(), "relay recusou (403): Só o autor edita.");
    }
}
