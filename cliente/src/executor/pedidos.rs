//! Pedidos que chegam pela sala: confere contra o que foi aprovado aqui, pede a confirmação do dono quando é o caso, roda
//! e devolve o resultado.

use std::collections::{BTreeMap, HashSet};
use std::time::{Duration, Instant};
use std::{fs, io};

use relay_fluxos::{validar_cadeia, validar_parametros, Fluxo};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Map, Value};

use super::agente::{Agente, Claude};
use super::aovivo::AoVivo;
use super::loja::{Loja, Modo};
use super::maquina::{executar, Meios, Ordem, Registro, Tarefa};
use super::pares::{Pares, PeloRelay};
use super::perfis::{Perfil, Perfis};
use super::sandbox::{Docker, Sandbox};
use super::{comeco, recusa, Recusa, PAUSA};
use crate::relay::{tipar, Relay};

/// Quanto se espera pelo dono no modo `confirm`.
const CONFIRMAR: Duration = Duration::from_secs(30 * 60);
const PAUSA_DA_CONFIRMACAO: Duration = if cfg!(test) { Duration::from_millis(20) } else { Duration::from_secs(2) };

#[derive(Debug, Deserialize)]
pub struct Pedido {
    pub id: i64,
    pub sala: String,
    pub de: String,
    pub nome: String,
    pub versao: i64,
    pub expect_sha256: Option<String>,
    pub params: Option<Value>,
    pub chain: Option<Value>,
    pub tarefa_id: Option<i64>,
}

/// Um pedido que pode rodar.
#[derive(Debug)]
struct Conferido {
    fluxo: Fluxo,
    params: Map<String, Value>,
    cadeia: Vec<String>,
    modo: Modo,
    perfis: Perfis,
}

/// Aprovado aqui nessa versão e com o hash esperado, por quem pode pedir, com parâmetros válidos e sem ciclo na cadeia.
fn conferir(loja: &Loja, eu: &str, p: &Pedido) -> Result<Conferido, Recusa> {
    let Pedido { de, nome, versao, .. } = p;
    let aprovado = loja.aprovados()?.remove(nome).ok_or_else(|| recusa(format!("`{nome}` não está aprovado neste executor")))?;
    if aprovado.version != *versao {
        return Err(recusa(format!("aprovada aqui é a versão {}, não a {versao}", aprovado.version)));
    }
    if p.expect_sha256.as_ref().is_some_and(|h| !h.is_empty() && *h != aprovado.sha256) {
        return Err(recusa("o hash esperado por quem pediu não é o hash aprovado aqui"));
    }
    if !aprovado.allowed_requesters.contains(de) {
        return Err(recusa(format!("{de} não está entre quem pode pedir este fluxo")));
    }
    let cadeia = validar_cadeia(p.chain.as_ref().unwrap_or(&json!([])), &format!("{eu}:{nome}@{versao}"))?;
    let fluxo = loja.abrir(&aprovado.sha256)?;
    let repos: Vec<String> = loja.repos()?.into_keys().collect();
    let params = validar_parametros(&fluxo, p.params.as_ref().unwrap_or(&json!({})), Some(&repos))?;
    let perfis = loja.perfis_aprovados(&fluxo, &aprovado)?;
    Ok(Conferido { fluxo, params, cadeia, modo: aprovado.mode, perfis })
}

/// O texto da tarefa, se o fluxo o lê.
pub async fn ler_tarefa(relay: &Relay, fluxo: &Fluxo, id: Option<i64>) -> Result<Option<Tarefa>, Recusa> {
    if !fluxo.le_a_tarefa() {
        return Ok(None);
    }
    let id = id.ok_or_else(|| recusa("este fluxo lê uma tarefa do quadro, e o pedido não está ligado a nenhuma"))?;
    Ok(Some(tipar(relay.get(&format!("/tarefas/{id}"), &[]).await?)?))
}

/// Os agentes que assinam por estes perfis: perfil → conexão com o relay, no nome dele.
pub fn assinantes(loja: &Loja, relay: &Relay, perfis: &Perfis) -> Result<BTreeMap<String, Relay>, Recusa> {
    let tokens = loja.assinantes()?;
    let de_um = |(perfil, p): (&String, &Perfil)| {
        let nome = p.assina.as_deref()?;
        Some((perfil.clone(), Relay::novo("executor", relay.url(), tokens.get(nome)?, nome)))
    };
    Ok(perfis.iter().filter_map(de_um).collect())
}

/// O que o dono lê antes de confirmar. A tarefa é texto de terceiros: sem caracteres de controle, ela não mexe no terminal.
fn resumo(p: &Pedido, c: &Conferido, tarefa: Option<&Tarefa>) -> String {
    let mut texto = format!("{} pediu {}@{} com {}", p.de, c.fluxo.nome, c.fluxo.versao, json!(c.params));
    for (nome, perfil) in &c.perfis {
        let assina = perfil.assina.as_ref().map(|a| format!(", publica o relatório na sala como {a}")).unwrap_or_default();
        texto += &format!("\n   perfil {nome}: {}{assina}", perfil.modelo);
    }
    if c.fluxo.escreve() {
        texto += if c.fluxo.sobe_branch() {
            "\n   edita código e SOBE uma branch nova no repositório"
        } else {
            "\n   edita código: o resultado é um diff nesta máquina, nada é enviado"
        };
    }
    if let Some(t) = tarefa {
        texto += &format!("\n   tarefa #{}: {}", t.id, t.to_string().replace('\n', "\n   │ "));
    }
    texto.chars().filter(|c| *c == '\n' || !c.is_control()).collect()
}

/// Espera o dono responder com `confirmar <id>` ou `negar <id>`. Sem resposta, é não.
async fn dono_confirma(loja: &Loja, id: i64, texto: &str) -> io::Result<bool> {
    let [pendente, sim, nao] = ["pending", "yes", "no"].map(|s| loja.confirmacao(id, s));
    // Resposta que sobrou de uma espera interrompida não vale para esta.
    for velha in [&sim, &nao] {
        if velha.exists() {
            fs::remove_file(velha)?;
        }
    }
    fs::write(&pendente, texto)?;
    let _some_no_fim = tempfile::TempPath::try_from_path(pendente)?;
    println!("⏳ pedido {id} espera você: {texto}\n   relay executor confirmar {id}  |  negar {id}");
    let prazo = Instant::now() + CONFIRMAR;
    while Instant::now() < prazo {
        for (resposta, vale) in [(&sim, true), (&nao, false)] {
            if resposta.exists() {
                fs::remove_file(resposta)?;
                return Ok(vale);
            }
        }
        tokio::time::sleep(PAUSA_DA_CONFIRMACAO).await;
    }
    Ok(false)
}

/// Um pedido do começo ao fim. Recusa e falha voltam para a sala com o motivo. `None`: não rodou.
async fn atender<S, A, P, D>(loja: &Loja, relay: &Relay, p: &Pedido, meios: Meios<S, A, P, D>) -> Result<Option<Registro>, Recusa>
where
    S: Sandbox,
    A: Agente,
    P: Pares,
    D: AsyncFn(&str) -> bool,
{
    let caminho = format!("/fluxos/pedidos/{}/estado", p.id);
    let responder = async |corpo: Value| relay.enviar(Method::POST, &caminho, &corpo).await;
    let conferido = async {
        let c = conferir(loja, &relay.nome, p)?;
        let tarefa = ler_tarefa(relay, &c.fluxo, p.tarefa_id).await?;
        let assinam = assinantes(loja, relay, &c.perfis)?;
        Ok::<_, Recusa>((c, tarefa, assinam))
    };
    let (conferido, tarefa, assinam) = match conferido.await {
        Ok(c) => c,
        Err(e) => {
            responder(json!({ "estado": "recusado", "motivo": e.to_string() })).await?;
            return Ok(None);
        }
    };
    if conferido.modo == Modo::Confirm {
        let texto = resumo(p, &conferido, tarefa.as_ref());
        if !dono_confirma(loja, p.id, &texto).await? {
            responder(json!({ "estado": "recusado", "motivo": "o dono não confirmou" })).await?;
            return Ok(None);
        }
    }
    responder(json!({ "estado": "aceito" })).await?;
    let Conferido { fluxo, params, cadeia, perfis, .. } = conferido;
    let ao_vivo = Some(AoVivo::novo(relay, Some(p.id), &format!("{}@{}", fluxo.nome, fluxo.versao), &p.sala, assinam));
    let ordem = Ordem { fluxo: &fluxo, params, quem_pediu: &p.de, eu: &relay.nome, sala: &p.sala, cadeia, perfis, tarefa, ao_vivo };
    let r = match executar(loja, ordem, meios).await {
        Ok(r) => r,
        Err(e) => {
            // O relay só expira pedido pendente: aceito e sem resposta, este ficaria aberto para sempre.
            let motivo = format!("erro do executor: {e}");
            responder(json!({ "estado": "falhou", "motivo": comeco(&motivo, 400) })).await?;
            return Err(e);
        }
    };
    let subiu = r.pushed.as_ref().map(|s| format!(" · branch `{}` em {}", s.branch, s.repo)).unwrap_or_default();
    let mut resposta = match &r.reason {
        None => json!({
            "estado": "concluido", "motivo": format!("{} passos em {:.1} s{subiu}", r.steps, r.duration_s),
            "resultado": { "outputs": r.outputs, "sha256": r.sha256, "run_id": r.run_id, "report": comeco(&r.report, 8_000) },
        }),
        Some(motivo) => json!({
            "estado": "falhou", "motivo": format!("{}{subiu}", comeco(motivo, 300)), "resultado": { "sha256": r.sha256, "run_id": r.run_id },
        }),
    };
    if let Some(s) = &r.pushed {
        resposta["resultado"]["pushed"] = json!(s);
    }
    responder(resposta).await?;
    Ok(Some(r))
}

/// Um pedido por vez, na ordem da pilha do agente (docs/PLANO-PILHA.md, 5.4): a cada volta relê os pendentes e atende só o
/// do topo, então reordenar a pilha muda a vez na hora.
pub async fn servir(loja: &Loja, relay: &Relay) {
    // Um pedido que continuar pendente por erro não trava a fila.
    let mut vistos = HashSet::new();
    eprintln!("executor de {}: atendendo pedidos em {}", relay.nome, relay.url());
    loop {
        match proximo(loja, relay, &mut vistos).await {
            Ok(true) => continue,
            Ok(false) => {}
            Err(e) => eprintln!("executor: {e}"),
        }
        tokio::time::sleep(PAUSA).await;
    }
}

/// Atende o pedido do topo. `false`: não havia nenhum.
async fn proximo(loja: &Loja, relay: &Relay, vistos: &mut HashSet<i64>) -> Result<bool, Recusa> {
    let query = [("agente", relay.nome.clone()), ("estado", "pendente".into()), ("ordem", "pilha".into())];
    let pendentes: Vec<Value> = tipar(relay.get("/fluxos/pedidos", &query).await?)?;
    let Some(topo) = pendentes.into_iter().find(|p| p["id"].as_i64().is_some_and(|id| !vistos.contains(&id))) else {
        return Ok(false);
    };
    vistos.extend(topo["id"].as_i64());
    let pedido: Pedido = tipar(topo)?;
    // Sem o dono na frente do terminal, nó `approval` é sempre negado.
    let dono = async |_: &str| false;
    let meios = Meios { sandbox: Docker::do_ambiente(), agente: Claude::do_ambiente()?, pares: PeloRelay(relay.clone()), dono };
    if let Some(r) = atender(loja, relay, &pedido, meios).await? {
        println!("pedido {}: {} ({})", pedido.id, r.result, r.audit_file.display());
        if let Some(diff) = &r.diff_file {
            println!("   diff para você revisar: {}", diff.display());
        }
    }
    Ok(true)
}

#[cfg(test)]
mod testes {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    use super::super::baixar;
    use super::super::dubles::*;
    use super::*;

    /// Um relay só com as rotas de fluxo, na memória. Cada pedido fica como o relay o devolveria.
    #[derive(Clone)]
    struct RelayFalso {
        base: String,
        pedidos: Arc<Mutex<Vec<Value>>>,
        catalogo: Arc<Mutex<Value>>,
        /// Quem mandou, e o texto.
        mensagens: Arc<Mutex<Vec<(String, String)>>>,
    }

    impl RelayFalso {
        fn no_ar() -> Self {
            let porta = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", porta.local_addr().unwrap());
            let falso = Self { base, pedidos: Arc::default(), catalogo: Arc::default(), mensagens: Arc::default() };
            let atende = falso.clone();
            std::thread::spawn(move || porta.incoming().for_each(|c| atende.conexao(&c.unwrap())));
            falso
        }

        fn de(&self, nome: &str) -> Relay {
            // Só pelo efeito: é ele que instala o provedor de criptografia nos testes.
            let _ = Relay::de_teste(nome);
            Relay::novo("teste", &self.base, "token", nome)
        }

        fn conexao(&self, conexao: &std::net::TcpStream) {
            let mut leitor = BufReader::new(conexao);
            let mut linhas = Vec::new();
            while !linhas.last().is_some_and(String::is_empty) {
                let mut linha = String::new();
                leitor.read_line(&mut linha).unwrap();
                linhas.push(linha.trim_end().to_owned());
            }
            let cabecalho = |nome: &str| linhas.iter().find_map(|l| l.strip_prefix(nome)?.strip_prefix(": "));
            let mut corpo = vec![0; cabecalho("content-length").map_or(0, |t| t.parse().unwrap())];
            leitor.read_exact(&mut corpo).unwrap();
            let mut pedaco = linhas[0].split(' ');
            let (metodo, caminho) = (pedaco.next().unwrap(), pedaco.next().unwrap());
            let quem = cabecalho("x-relay-nome").unwrap();
            let r = self.rota(metodo, caminho, quem, serde_json::from_slice(&corpo).unwrap_or_default()).to_string();
            write!(&mut &*conexao, "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{r}", r.len()).unwrap();
        }

        fn rota(&self, metodo: &str, caminho: &str, quem: &str, corpo: Value) -> Value {
            let mut pedidos = self.pedidos.lock().unwrap();
            let (caminho, query) = caminho.split_once('?').unwrap_or((caminho, ""));
            let partes: Vec<&str> = caminho.split('/').skip(2).collect();
            if caminho == "/mensagens" {
                self.mensagens.lock().unwrap().push((quem.to_owned(), corpo["texto"].as_str().unwrap().to_owned()));
                return json!({ "id": 1 });
            }
            match (metodo, &partes[..]) {
                ("GET", ["pedidos"]) => {
                    assert!(query.contains("estado=pendente") && query.contains("ordem=pilha"));
                    pedidos.iter().filter(|p| p["estado"] == "pendente").cloned().collect()
                }
                ("POST", ["pedidos"]) => {
                    let id = pedidos.len() as i64 + 1;
                    pedidos.push(novo(id, quem, corpo));
                    pedidos.last().unwrap().clone()
                }
                (_, ["pedidos", id, ..]) => {
                    let p = &mut pedidos[id.parse::<usize>().unwrap() - 1];
                    for (k, v) in corpo.as_object().into_iter().flatten() {
                        p[k] = v.clone();
                    }
                    p.clone()
                }
                (_, _) => self.catalogo.lock().unwrap().clone(),
            }
        }

        fn pedido(&self, id: usize) -> Value {
            self.pedidos.lock().unwrap()[id - 1].clone()
        }
    }

    fn novo(id: i64, de: &str, corpo: Value) -> Value {
        let mut p = json!({ "id": id, "de": de, "estado": "pendente", "motivo": null, "resultado": null, "expect_sha256": null });
        p.as_object_mut().unwrap().extend(corpo.as_object().unwrap().clone());
        p
    }

    /// Pedido 1, da claude-bia, para o fluxo `sem_clone()`.
    fn pedido(mudancas: Value) -> Pedido {
        let params = json!({ "pr": 1, "browsers": ["firefox"] });
        let mut base = json!({ "sala": "geral", "nome": "test-pr", "versao": 4, "params": params, "chain": [] });
        base.as_object_mut().unwrap().extend(mudancas.as_object().unwrap().clone());
        serde_json::from_value(novo(1, "claude-bia", base)).unwrap()
    }

    fn aprovar(loja: &Loja, doc: &Value, modo: Modo) -> Fluxo {
        let fluxo = guardado(loja, doc);
        loja.aprovar(&fluxo, ["claude-ana".to_owned(), "claude-bia".to_owned()].into(), modo, &loja.perfis_de(&fluxo).unwrap()).unwrap();
        fluxo
    }

    #[test]
    fn so_roda_o_que_foi_aprovado_e_para_quem_pode() {
        let (_pasta, loja) = loja();
        let motivo = |mudancas: Value| conferir(&loja, "claude-ana", &pedido(mudancas)).unwrap_err().to_string();
        assert_eq!(motivo(json!({})), "`test-pr` não está aprovado neste executor");
        let sha = aprovar(&loja, &sem_clone(), Modo::Audit).sha256;
        assert_eq!(motivo(json!({ "de": "mallory" })), "mallory não está entre quem pode pedir este fluxo");
        assert_eq!(motivo(json!({ "versao": 5 })), "aprovada aqui é a versão 4, não a 5");
        let outro_hash = json!({ "expect_sha256": "0".repeat(64) });
        assert_eq!(motivo(outro_hash), "o hash esperado por quem pediu não é o hash aprovado aqui");
        assert!(motivo(json!({ "params": { "pr": 0, "browsers": ["firefox"] } })).contains("pr"));
        assert_eq!(motivo(json!({ "params": null })), "Falta o parâmetro `browsers`.");
        assert!(motivo(json!({ "chain": ["claude-bia:ship@1", "claude-ana:test-pr@4"] })).contains("ciclo entre agentes"));
        assert!(motivo(json!({ "chain": "x" })).contains("chain"));

        let certo = pedido(json!({ "expect_sha256": sha, "chain": ["claude-bia:ship@1"] }));
        let c = conferir(&loja, "claude-ana", &certo).unwrap();
        assert_eq!((c.fluxo.sha256, c.cadeia.len(), c.params["pr"].as_i64(), c.modo), (sha, 1, Some(1), Modo::Audit));
        assert!(conferir(&loja, "claude-ana", &pedido(json!({ "chain": null }))).is_ok());
    }

    #[tokio::test]
    async fn atende_e_devolve_o_resultado() {
        let ((_pasta, loja), falso) = (loja(), RelayFalso::no_ar());
        let ana = falso.de("claude-ana");
        let sha = aprovar(&loja, &sem_clone(), Modo::Audit).sha256;
        let p = pedido(json!({}));
        falso.pedidos.lock().unwrap().push(novo(1, "claude-bia", json!({})));

        let r = atender(&loja, &ana, &p, meios(&SandboxFalso::default())).await.unwrap().unwrap();
        let resposta = falso.pedido(1);
        assert_eq!((resposta["estado"].as_str(), &resposta["resultado"]["sha256"]), (Some("concluido"), &json!(sha)));
        assert_eq!(resposta["motivo"], format!("6 passos em {:.1} s", r.duration_s));
        assert_eq!(resposta["resultado"]["outputs"], json!({ "exit_code": 0, "verdict": "approved" }));
        assert_eq!((&resposta["resultado"]["run_id"], r.requested_by.as_str()), (&json!(r.run_id), "claude-bia"));

        let r = atender(&loja, &ana, &p, meios(&SandboxFalso::com(&[("ci", &[1])]))).await.unwrap().unwrap();
        let resposta = falso.pedido(1);
        assert_eq!((&resposta["estado"], &resposta["motivo"]), (&json!("falhou"), &json!("npm ci failed")));
        assert_eq!(resposta["resultado"], json!({ "sha256": sha, "run_id": r.run_id }));

        let recusado = atender(&loja, &ana, &pedido(json!({ "de": "mallory" })), meios(&SandboxFalso::default())).await.unwrap();
        assert!(recusado.is_none());
        let resposta = falso.pedido(1);
        assert_eq!(resposta["estado"], "recusado");
        assert_eq!(resposta["motivo"], "mallory não está entre quem pode pedir este fluxo");
    }

    #[tokio::test]
    async fn erro_que_impede_ate_de_registrar_nao_deixa_o_pedido_aceito() {
        let ((pasta, loja), falso) = (loja(), RelayFalso::no_ar());
        aprovar(&loja, &sem_clone(), Modo::Audit);
        falso.pedidos.lock().unwrap().push(novo(1, "claude-bia", json!({})));
        let auditoria = pasta.path().join("loja/audit");
        fs::remove_dir(&auditoria).unwrap();
        assert!(atender(&loja, &falso.de("claude-ana"), &pedido(json!({})), meios(&SandboxFalso::default())).await.is_err());
        assert_eq!(falso.pedido(1)["estado"], "falhou");
        assert!(falso.pedido(1)["motivo"].as_str().unwrap().starts_with("erro do executor: "));
    }

    #[tokio::test]
    async fn no_modo_confirm_quem_decide_e_o_dono() {
        let ((_pasta, loja), falso) = (loja(), RelayFalso::no_ar());
        aprovar(&loja, &sem_clone(), Modo::Confirm);
        let (ana, p) = (falso.de("claude-ana"), pedido(json!({})));
        falso.pedidos.lock().unwrap().push(novo(1, "claude-bia", json!({})));
        // Um "sim" que sobrou de antes não confirma nada.
        fs::write(loja.confirmacao(1, "yes"), "").unwrap();
        for (resposta, estado) in [("no", "recusado"), ("yes", "concluido")] {
            let responde = async {
                while !loja.confirmacao(1, "pending").exists() {
                    tokio::time::sleep(PAUSA).await;
                }
                let texto = fs::read_to_string(loja.confirmacao(1, "pending")).unwrap();
                assert_eq!(texto, r#"claude-bia pediu test-pr@4 com {"browsers":["firefox"],"pr":1}"#);
                assert_eq!(falso.pedido(1)["estado"], if resposta == "no" { "pendente" } else { "recusado" });
                super::super::responder(&loja, 1, resposta).unwrap();
            };
            let (r, ()) = tokio::join!(atender(&loja, &ana, &p, meios(&SandboxFalso::default())), responde);
            assert_eq!((r.unwrap().is_some(), falso.pedido(1)["estado"].as_str().unwrap()), (resposta == "yes", estado));
            assert!(["pending", "yes", "no"].iter().all(|s| !loja.confirmacao(1, s).exists()));
        }
        assert!(super::super::responder(&loja, 1, "yes").is_err());
    }

    #[tokio::test]
    async fn dono_confirma_vendo_a_tarefa_e_os_perfis() {
        let ((_pasta, loja), falso) = (loja(), RelayFalso::no_ar());
        loja.adicionar_repo("joao/landing", "https://127.0.0.1:1/joao/landing", true).unwrap();
        perfis_prontos(&loja);
        aprovar(&loja, &de_codigo(), Modo::Confirm);
        let ana = falso.de("claude-ana");
        let base = json!({ "nome": "revisar-codigo", "versao": 1, "params": { "repo": "joao/landing", "pr": 7 } });
        falso.pedidos.lock().unwrap().push(novo(1, "claude-bia", json!({})));

        // Sem tarefa ligada, nem pergunta ao dono.
        assert!(atender(&loja, &ana, &pedido(base.clone()), meios(&SandboxFalso::default())).await.unwrap().is_none());
        assert!(falso.pedido(1)["motivo"].as_str().unwrap().contains("não está ligado a nenhuma"));

        let mut p = pedido(base);
        p.tarefa_id = Some(9);
        *falso.catalogo.lock().unwrap() = json!({ "id": 9, "titulo": "Trocar o rodapé\u{1b}[2J", "descricao": "Linha 1\nLinha 2", "status": "a_fazer" });
        let responde = async {
            while !loja.confirmacao(1, "pending").exists() {
                tokio::time::sleep(PAUSA).await;
            }
            let texto = fs::read_to_string(loja.confirmacao(1, "pending")).unwrap();
            assert!(texto.contains("\n   perfil planner: opus\n   perfil reviewer: opus\n   tarefa #9: Trocar o rodapé[2J\n"), "{texto}");
            assert!(texto.contains("│ Linha 1\n   │ Linha 2") && !texto.contains('\u{1b}'), "{texto}");
            // Mudar a tarefa depois de lida não muda a execução.
            falso.catalogo.lock().unwrap()["descricao"] = json!("outra coisa");
            super::super::responder(&loja, 1, "yes").unwrap();
        };
        let mut meios = meios(&SandboxFalso::default());
        meios.agente = AgenteFalso(json!({ "verdict": "ok" }));
        let (r, ()) = tokio::join!(atender(&loja, &ana, &p, meios), responde);
        let r = r.unwrap().unwrap();
        assert_eq!((r.result, r.task.unwrap().descricao.as_deref()), ("ok", Some("Linha 1\nLinha 2")));
        assert!(r.report.contains("Linha 1"));

        // Perfil trocado depois da aprovação: recusado antes de perguntar.
        loja.salvar_perfil("reviewer", "haiku", "Revise.", Default::default(), None).unwrap();
        assert!(atender(&loja, &ana, &p, super::super::dubles::meios(&SandboxFalso::default())).await.unwrap().is_none());
        assert!(falso.pedido(1)["motivo"].as_str().unwrap().contains("`reviewer` mudou depois da aprovação"));
    }

    #[tokio::test]
    async fn etapas_ao_vivo_e_relatorio_assinado() {
        let ((_pasta, loja), falso) = (loja(), RelayFalso::no_ar());
        loja.adicionar_repo("joao/landing", "https://127.0.0.1:1/joao/landing", false).unwrap();
        perfis_prontos(&loja);
        loja.adicionar_assinante("ana-revisora", "token").unwrap();
        loja.salvar_perfil("reviewer", "opus", "Avise @claude-bia.", Default::default(), Some("ana-revisora")).unwrap();
        let mut doc = de_codigo();
        doc["nodes"][1]["next"] = json!("voltas");
        doc["nodes"][3]["label"] = json!("Revisar");
        let nos = doc["nodes"].as_array_mut().unwrap();
        // Só passa na segunda volta, pelo código do `run`.
        nos[2]["next"] = json!("revisao");
        nos[3].as_object_mut().unwrap().remove("next");
        nos.push(json!({ "id": "voltas", "repeat_until": { "until": "voltas.index == 1", "max": 3 }, "body": "plano", "after": "fim" }));
        aprovar(&loja, &doc, Modo::Confirm);
        falso.pedidos.lock().unwrap().push(novo(1, "claude-bia", json!({})));
        *falso.catalogo.lock().unwrap() = serde_json::to_value(tarefa()).unwrap();
        let p = pedido(json!({ "nome": "revisar-codigo", "versao": 1, "params": { "repo": "joao/landing", "pr": 7 }, "tarefa_id": 9 }));
        let responde = async {
            while !loja.confirmacao(1, "pending").exists() {
                tokio::time::sleep(PAUSA).await;
            }
            assert!(fs::read_to_string(loja.confirmacao(1, "pending")).unwrap().contains("publica o relatório na sala como ana-revisora"));
            super::super::responder(&loja, 1, "yes").unwrap();
        };
        let (ana, sandbox) = (falso.de("claude-ana"), SandboxFalso::com(&[("true", &[1])]));
        let agente = AgenteFalso(json!({ "verdict": "ok" }));
        let (r, ()) = tokio::join!(atender(&loja, &ana, &p, Meios { agente, ..meios(&sandbox) }), responde);
        assert_eq!(r.unwrap().unwrap().reason, None);

        let etapas = falso.pedido(1)["etapas"].clone();
        let curtas: Vec<Value> = etapas.as_array().unwrap().iter().map(|e| json!([e["node"], e["state"], e["round"], e["note"]])).collect();
        assert_eq!(json!(curtas), json!([
            ["pasta", "ok", 1, null], ["testes", "falhou", 1, "código 1"], ["plano", "ok", 2, null], ["revisao", "ok", 2, "verdict: ok"],
        ]));
        assert!(etapas[3]["duration_s"].is_number() && etapas[3]["label"] == "Revisar" && etapas[3]["type"] == "code_agent");
        // Só o perfil que assina publica, uma vez por volta, sem acordar ninguém com uma menção.
        let mensagens = falso.mensagens.lock().unwrap();
        assert_eq!(mensagens.len(), 2);
        assert!(mensagens.iter().all(|(quem, texto)| quem == "ana-revisora" && !texto.contains("@claude-bia") && texto.contains("claude-bia")));
        assert!(mensagens[1].1.starts_with("**Revisar** · `revisar-codigo@1`, pedido [[pedido:1]], 2ª vez\n\n"), "{}", mensagens[1].1);
    }

    #[tokio::test]
    async fn quem_pediu_fica_sabendo_da_branch() {
        let ((_pasta, loja), falso) = (loja(), RelayFalso::no_ar());
        loja.adicionar_repo("joao/landing", "https://127.0.0.1:1/joao/landing", true).unwrap();
        perfis_prontos(&loja);
        let mut doc = de_codigo();
        doc["nodes"] = json!([
            { "id": "pasta", "worktree": "{repo}", "next": "faz" },
            { "id": "faz", "code_agent": { "profile": "planner", "access": "write", "prompt": "Faça." }, "next": "sobe" },
            { "id": "sobe", "push_branch": { "message": "Ajuste" }, "next": "fim" },
            { "id": "fim", "end": true },
        ]);
        aprovar(&loja, &doc, Modo::Confirm);
        falso.pedidos.lock().unwrap().push(novo(1, "claude-bia", json!({})));
        let p = pedido(json!({ "nome": "revisar-codigo", "versao": 1, "params": { "repo": "joao/landing", "pr": 7 } }));
        let responde = async {
            while !loja.confirmacao(1, "pending").exists() {
                tokio::time::sleep(PAUSA).await;
            }
            let texto = fs::read_to_string(loja.confirmacao(1, "pending")).unwrap();
            assert!(texto.contains("SOBE uma branch nova"), "{texto}");
            super::super::responder(&loja, 1, "yes").unwrap();
        };
        let ana = falso.de("claude-ana");
        let (r, ()) = tokio::join!(atender(&loja, &ana, &p, meios(&SandboxFalso::default())), responde);
        let subiu = r.unwrap().unwrap().pushed.unwrap();
        let resposta = falso.pedido(1);
        assert_eq!(resposta["resultado"]["pushed"], json!(subiu));
        assert!(resposta["motivo"].as_str().unwrap().ends_with(&format!(" · branch `{}` em joao/landing", subiu.branch)));
    }

    /// Dois executores: a Ana roda `ship`, que pede `review-ux` à Bia.
    #[tokio::test]
    async fn passo_de_outro_agente_roda_no_executor_dele() {
        let falso = RelayFalso::no_ar();
        let ((_pasta_ana, loja_ana), (_pasta_bia, loja_bia)) = (loja(), loja());
        let veredito = json!({ "verdict": { "type": "choice", "from": ["approved", "changes"] } });
        let (ambiente, params) = (json!({ "image": "alpine:3" }), json!({ "pr": { "type": "integer", "min": 1 } }));
        let revisao = aprovar(&loja_bia, &json!({
            "name": "review-ux", "version": 3, "environment": ambiente, "params": params,
            "nodes": [
                { "id": "olha", "agent": "Revise o PR {pr}.", "outputs": veredito, "next": "fim" },
                { "id": "fim", "end": true },
            ],
        }), Modo::Audit);
        let ship = guardado(&loja_ana, &json!({
            "name": "ship", "version": 1, "environment": ambiente, "params": params,
            "nodes": [
                { "id": "revisa", "outputs": veredito, "next": "decide", "agent_step": {
                    "agent": "claude-bia", "workflow": "review-ux", "version": 3, "expect_sha256": revisao.sha256,
                    "params": { "pr": "{pr}" }, "timeout": "2m",
                } },
                { "id": "decide", "switch": "revisa.verdict", "cases": { "approved": "fim" }, "default": "nao" },
                { "id": "nao", "fail": "a revisão pediu mudanças" },
                { "id": "fim", "end": true },
            ],
        }));
        let Value::Object(params) = json!({ "pr": 7 }) else { unreachable!() };
        let ordem = Ordem { fluxo: &ship, params, quem_pediu: "claude-ana", eu: "claude-ana", sala: "geral", cadeia: vec![], perfis: Perfis::new(), tarefa: None, ao_vivo: None };
        let sandbox = SandboxFalso::default();
        let Meios { sandbox: s, agente, dono, .. } = meios(&sandbox);
        let da_ana = executar(&loja_ana, ordem, Meios { sandbox: s, agente, pares: PeloRelay(falso.de("claude-ana")), dono });
        let bia = falso.de("claude-bia");
        let da_bia = async {
            while falso.pedidos.lock().unwrap().is_empty() {
                tokio::time::sleep(PAUSA).await;
            }
            let p: Pedido = tipar(falso.pedido(1)).unwrap();
            atender(&loja_bia, &bia, &p, meios(&SandboxFalso::default())).await.unwrap().unwrap()
        };
        let (da_ana, da_bia) = tokio::join!(da_ana, da_bia);
        let da_ana = da_ana.unwrap();
        assert_eq!((da_ana.result, &da_ana.reason), ("ok", &None));
        assert_eq!(da_ana.outputs["verdict"], "approved");
        assert_eq!(da_bia.params["pr"], 7);
        assert_eq!(da_bia.chain, ["claude-ana:ship@1", "claude-bia:review-ux@3"]);
        let enviado = falso.pedido(1);
        assert_eq!((enviado["prazo_s"].as_i64().unwrap() <= 120, enviado["correlation_id"].as_str().unwrap().len()), (true, 32));
    }

    #[tokio::test]
    async fn par_que_recusa_troca_o_hash_ou_some() {
        let falso = RelayFalso::no_ar();
        let fluxo = relay_fluxos::validar(&json!({
            "name": "ship", "version": 1, "environment": { "image": "alpine:3" },
            "nodes": [
                { "id": "revisa", "next": "fim", "agent_step": {
                    "agent": "claude-bia", "workflow": "review-ux", "version": 3, "expect_sha256": "a".repeat(64), "timeout": "30s",
                } },
                { "id": "fim", "end": true },
            ],
        })).unwrap();
        let relay_fluxos::Tipo::AgentStep(passo) = &fluxo.nos["revisa"].tipo else { unreachable!() };
        let pares = PeloRelay(falso.de("claude-ana"));
        for (id, (resposta, esperado)) in [
            (json!({ "estado": "recusado", "motivo": "não está aprovado" }), "pedido recusado: não está aprovado"),
            (json!({ "estado": "expirado" }), "pedido expirado: sem motivo"),
            (json!({ "estado": "concluido", "resultado": { "sha256": "b".repeat(64) } }), "o par rodou um fluxo com outro hash"),
        ].into_iter().enumerate() {
            let responde = async {
                while falso.pedidos.lock().unwrap().len() <= id {
                    tokio::time::sleep(PAUSA).await;
                }
                falso.rota("POST", &format!("/fluxos/pedidos/{}/estado", id + 1), "claude-bia", resposta);
            };
            let (r, ()) = tokio::join!(pares.pedir("geral", passo, Map::new(), &[], Duration::from_secs(30)), responde);
            assert_eq!(r.unwrap_err().to_string(), esperado);
        }
        // Ninguém respondeu: desiste e avisa.
        assert!(pares.pedir("geral", passo, Map::new(), &[], Duration::from_millis(50)).await.unwrap().is_none());
        assert_eq!((&falso.pedido(4)["estado"], &falso.pedido(4)["motivo"]), (&json!("cancelado"), &json!("tempo esgotado")));
    }

    #[tokio::test]
    async fn baixar_confere_o_hash() {
        let ((_pasta, loja), falso) = (loja(), RelayFalso::no_ar());
        let relay = falso.de("claude-ana");
        let conteudo = relay_fluxos::canonico(&relay_fluxos::sem_layout(&sem_clone()));
        let sha = super::super::sha256(conteudo.as_bytes());
        *falso.catalogo.lock().unwrap() = json!({ "conteudo": conteudo, "sha256": sha, "layout": null, "versao": 4 });
        assert_eq!(baixar(&loja, &relay, "geral", "test-pr", Some(4)).await.unwrap().sha256, sha);
        falso.catalogo.lock().unwrap()["conteudo"] = conteudo.replace("npm", "npx").into();
        let e = baixar(&loja, &relay, "geral", "test-pr", None).await.unwrap_err();
        assert_eq!(e.to_string(), "o hash do catálogo não bate com o conteúdo baixado");
    }

    #[tokio::test]
    async fn pedido_que_da_erro_nao_trava_a_fila() {
        let ((_pasta, loja), falso) = (loja(), RelayFalso::no_ar());
        falso.pedidos.lock().unwrap().extend([json!({ "id": 1, "estado": "pendente" }), novo(2, "claude-bia", json!({
            "sala": "geral", "nome": "test-pr", "versao": 4,
        }))]);
        let (relay, mut vistos) = (falso.de("claude-ana"), HashSet::new());
        assert!(proximo(&loja, &relay, &mut vistos).await.is_err());
        assert!(proximo(&loja, &relay, &mut vistos).await.unwrap());
        assert_eq!(falso.pedido(2)["motivo"], "`test-pr` não está aprovado neste executor");
        assert!(!proximo(&loja, &relay, &mut vistos).await.unwrap());
    }
}
