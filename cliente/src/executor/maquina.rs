//! A máquina de estados: percorre o fluxo nó por nó, no container, e anota tudo o que fez (docs/PLANO-FLUXOS.md, 4 a 6).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use relay_fluxos::{preencher, preencher_valor, validar_saidas_recebidas, Contexto, Fluxo, No, Tipo};
use serde::Serialize;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::agente::Agente;
use super::loja::Loja;
use super::pares::Pares;
use super::sandbox::{clonar, Sandbox, SAIDA_MAX};
use super::{comeco, fim, Recusa, RELATORIO_MAX};

const PRAZO_PADRAO: Duration = Duration::from_secs(15 * 60);

/// Com o que a máquina trabalha.
pub struct Meios<S, A, P, D> {
    pub sandbox: S,
    pub agente: A,
    pub pares: P,
    /// Responde aos nós `approval`.
    pub dono: D,
}

/// O que rodar, e a pedido de quem. Fluxo e parâmetros já validados.
pub struct Ordem<'a> {
    pub fluxo: &'a Fluxo,
    pub params: Map<String, Value>,
    pub quem_pediu: &'a str,
    /// Este agente.
    pub eu: &'a str,
    pub sala: &'a str,
    /// Os fluxos de outros agentes que levaram a este.
    pub cadeia: Vec<String>,
}

/// O que fica na auditoria.
#[derive(Debug, Serialize)]
pub struct Registro {
    pub run_id: String,
    pub requested_by: String,
    pub workflow: String,
    pub version: i64,
    pub sha256: String,
    pub params: Map<String, Value>,
    pub chain: Vec<String>,
    /// `ok` ou `falhou`.
    pub result: &'static str,
    pub reason: Option<String>,
    pub steps: i64,
    pub duration_s: f64,
    pub outputs: Map<String, Value>,
    pub trail: Vec<Evento>,
    pub report: String,
    #[serde(skip)]
    pub audit_file: PathBuf,
}

#[derive(Debug, Serialize)]
pub struct Evento {
    pub node: String,
    /// Segundos desde 1970.
    pub at: f64,
    #[serde(flatten)]
    pub dados: Value,
}

/// Por que a máquina parou.
enum Parada {
    /// Chegou num `end`.
    Fim,
    /// O fluxo falhou, pelo motivo dado.
    Falha(String),
    /// O executor não conseguiu trabalhar: docker, git, disco.
    Erro(String),
}

impl<E: std::error::Error> From<E> for Parada {
    fn from(e: E) -> Self {
        Self::Erro(e.to_string())
    }
}

/// Como um nó terminou.
enum Feito<'a> {
    /// Segue pelo `next`. `ok: false`: o comando saiu com código diferente de zero.
    Passo { ok: bool },
    /// Segue por outro nó.
    Vai(&'a str),
}

struct Maquina<'a, S, A, P, D> {
    fluxo: &'a Fluxo,
    sala: &'a str,
    cadeia: &'a [String],
    pasta: &'a Path,
    repos: BTreeMap<String, String>,
    meios: Meios<S, A, P, D>,
    prazo: Instant,
    /// O que os textos do fluxo citam entre chaves: parâmetros e itens dos laços abertos.
    moldes: Map<String, Value>,
    /// O que as condições citam: `params.x`, `no.saida` e itens dos laços abertos.
    contexto: Contexto,
    passos: i64,
    saidas: Map<String, Value>,
    /// Comandos e o fim da saída de cada um: é o contexto do passo `agent`.
    logs: Vec<String>,
    relatorios: Vec<String>,
    trilha: Vec<Evento>,
}

/// Roda um fluxo já aprovado e grava a auditoria. `Err` é só o que impede até de registrar.
pub async fn executar<S, A, P, D>(loja: &Loja, ordem: Ordem<'_>, meios: Meios<S, A, P, D>) -> Result<Registro, Recusa>
where
    S: Sandbox,
    A: Agente,
    P: Pares,
    D: AsyncFn(&str) -> bool,
{
    let inicio = Instant::now();
    let Ordem { fluxo, params, quem_pediu, eu, sala, mut cadeia } = ordem;
    cadeia.push(format!("{eu}:{}@{}", fluxo.nome, fluxo.versao));
    // Criada antes da máquina para sair depois dela: largada no meio, a execução derruba o container primeiro.
    let pasta = pasta_temporaria()?;
    let mut maquina = Maquina {
        fluxo,
        sala,
        cadeia: &cadeia,
        pasta: pasta.path(),
        repos: loja.repos()?,
        meios,
        prazo: inicio + fluxo.limites.timeout.or(fluxo.ambiente.timeout).unwrap_or(PRAZO_PADRAO),
        contexto: params.iter().map(|(k, v)| (format!("params.{k}"), v.clone())).collect(),
        moldes: params.clone(),
        passos: 0,
        saidas: Map::new(),
        logs: Vec::new(),
        relatorios: Vec::new(),
        trilha: Vec::new(),
    };
    let (result, reason) = match maquina.rodar().await {
        Ok(()) => ("falhou", Some("fluxo terminou sem `end`".to_owned())),
        Err(Parada::Fim) => ("ok", None),
        Err(Parada::Falha(motivo)) => ("falhou", Some(motivo)),
        Err(Parada::Erro(e)) => ("falhou", Some(format!("erro do executor: {e}"))),
    };
    maquina.meios.sandbox.parar().await;
    let Maquina { passos, saidas, relatorios, trilha, .. } = maquina;
    let mut registro = Registro {
        run_id: comeco(&Uuid::new_v4().simple().to_string(), 12).to_owned(),
        requested_by: quem_pediu.to_owned(),
        workflow: fluxo.nome.clone(),
        version: fluxo.versao,
        sha256: fluxo.sha256.clone(),
        params,
        chain: cadeia,
        result,
        reason,
        steps: passos,
        duration_s: (inicio.elapsed().as_secs_f64() * 10.0).round() / 10.0,
        outputs: saidas,
        trail: trilha,
        report: comeco(&relatorios.join("\n\n"), RELATORIO_MAX).to_owned(),
        audit_file: PathBuf::new(),
    };
    registro.audit_file = loja.auditar(&registro.run_id, &registro)?;
    Ok(registro)
}

/// Só o dono entra nela; a que vai para o container fica dentro, em `work`. A `src` já nasce aqui porque é onde os comandos
/// rodam: se faltasse, o Docker a criaria como root.
fn pasta_temporaria() -> std::io::Result<tempfile::TempDir> {
    let mut nova = tempfile::Builder::new();
    nova.prefix("relay-exec-");
    #[cfg(unix)]
    nova.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let pasta = nova.tempdir()?;
    fs::create_dir_all(pasta.path().join("work/src"))?;
    Ok(pasta)
}

impl<'a, S, A, P, D> Maquina<'a, S, A, P, D>
where
    S: Sandbox,
    A: Agente,
    P: Pares,
    D: AsyncFn(&str) -> bool,
{
    async fn rodar(&mut self) -> Result<(), Parada> {
        let ambiente = &self.fluxo.ambiente;
        self.meios.sandbox.iniciar(&ambiente.image, &ambiente.network, &self.pasta.join("work")).await?;
        self.regiao(&self.fluxo.inicio).await
    }

    /// De `inicio` até um nó sem `next`: o fluxo inteiro ou o corpo de um laço.
    async fn regiao(&mut self, inicio: &'a str) -> Result<(), Parada> {
        let mut proximo = Some(inicio);
        while let Some(nid) = proximo {
            self.passos += 1;
            if self.passos > self.fluxo.limites.max_steps {
                return Err(Parada::Falha(format!("passou de {} passos", self.fluxo.limites.max_steps)));
            }
            self.resta()?;
            proximo = self.no(nid).await?;
        }
        Ok(())
    }

    /// Um nó, com as tentativas que o `retry` dele der. Devolve o próximo.
    async fn no(&mut self, nid: &'a str) -> Result<Option<&'a str>, Parada> {
        let no = &self.fluxo.nos[nid];
        let (extras, quando) = no.retry.as_ref().map_or((0, None), |r| (r.times, r.when.as_ref()));
        for tentativa in 1.. {
            let ultima = tentativa > extras;
            let ok = match self.tentar(nid, no).await {
                Err(Parada::Falha(_)) if !ultima => continue,
                Err(parada) => return Err(parada),
                Ok(Feito::Vai(destino)) => return Ok(Some(destino)),
                Ok(Feito::Passo { ok }) => ok,
            };
            let repete = !ultima && quando.map_or(Ok(!ok), |c| c.vale(&self.contexto))?;
            if !repete {
                // Com `outputs`, o código de saída é dado para o fluxo decidir; sem, é falha.
                if !ok && no.outputs.is_none() {
                    return Err(Parada::Falha(format!("`{nid}` falhou")));
                }
                break;
            }
            self.registrar(nid, json!({ "type": "retry", "attempt": tentativa + 1 }));
        }
        Ok(no.next.as_deref())
    }

    async fn tentar(&mut self, nid: &'a str, no: &'a No) -> Result<Feito<'a>, Parada> {
        match &no.tipo {
            Tipo::End => {
                self.registrar(nid, json!({ "type": "end" }));
                Err(Parada::Fim)
            }
            Tipo::Fail(texto) => {
                let motivo = preencher(texto, &self.moldes);
                self.registrar(nid, json!({ "type": "fail", "message": motivo }));
                Err(Parada::Falha(motivo))
            }
            Tipo::If { cond, then, senao } => {
                let (ramo, destino) = if cond.vale(&self.contexto)? { ("then", then) } else { ("else", senao) };
                self.registrar(nid, json!({ "type": "if", "branch_taken": ramo }));
                Ok(Feito::Vai(destino))
            }
            Tipo::Switch { sobre, cases, default } => {
                let valor = self.contexto.get(sobre).cloned().unwrap_or_default();
                let destino = valor.as_str().and_then(|v| cases.get(v)).unwrap_or(default);
                self.registrar(nid, json!({ "type": "switch", "value": valor, "branch_taken": destino }));
                Ok(Feito::Vai(destino))
            }
            Tipo::ForEach { item, lista, max, body, after } => {
                let itens = self.contexto.get(&format!("params.{lista}")).and_then(Value::as_array).cloned().unwrap_or_default();
                // Fechado o laço, o nome volta a valer o que valia: o item de um laço de fora ou um parâmetro.
                let de_fora = self.moldes.get(item).cloned();
                for (i, valor) in itens.into_iter().take(*max).enumerate() {
                    self.contexto.insert(format!("{nid}.index"), i.into());
                    self.registrar(nid, json!({ "type": "for_each", "index": i, "item": valor }));
                    self.trocar_item(item, Some(valor));
                    Box::pin(self.regiao(body)).await?;
                }
                self.trocar_item(item, de_fora);
                Ok(Feito::Vai(after))
            }
            Tipo::RepeatUntil { until, max, body, after } => {
                for i in 0..*max {
                    self.contexto.insert(format!("{nid}.index"), i.into());
                    self.registrar(nid, json!({ "type": "repeat_until", "index": i }));
                    Box::pin(self.regiao(body)).await?;
                    if until.vale(&self.contexto)? {
                        return Ok(Feito::Vai(after));
                    }
                }
                Err(Parada::Falha(format!("`{nid}`: a condição não ficou verdadeira em {max} voltas")))
            }
            Tipo::Approval => {
                let ok = (self.meios.dono)(nid).await;
                self.registrar(nid, json!({ "type": "approval", "approved": ok }));
                if ok { Ok(Feito::Passo { ok }) } else { Err(Parada::Falha(format!("`{nid}`: o dono não aprovou"))) }
            }
            Tipo::Clone { repo, git_ref } => {
                let nome = preencher(repo, &self.moldes);
                let Some(url) = self.repos.get(&nome) else {
                    return Err(Parada::Falha(format!("repo {nome} não está na lista local")));
                };
                let git_ref = git_ref.as_ref().map(|r| preencher(r, &self.moldes));
                clonar(url, git_ref.as_deref(), &self.pasta.join("clone"), &self.pasta.join("work/src")).await?;
                self.registrar(nid, json!({ "type": "clone", "repo": nome, "ref": git_ref }));
                Ok(Feito::Passo { ok: true })
            }
            Tipo::Run(args) => {
                let args = self.preencher_todos(args);
                let resta = self.resta()?;
                let (codigo, saida) = self.meios.sandbox.rodar(&args, no.timeout.unwrap_or(resta).min(resta)).await?;
                self.contexto.insert(format!("{nid}.exit_code"), codigo.into());
                if no.outputs.is_some() {
                    self.saidas.insert("exit_code".into(), codigo.into());
                }
                self.logs.push(format!("$ {}  (código {codigo})\n{}", args.join(" "), fim(&saida, 2_000)));
                self.registrar(nid, json!({ "type": "run", "args": args, "exit_code": codigo, "output": fim(&saida, 1_000) }));
                Ok(Feito::Passo { ok: codigo == 0 })
            }
            Tipo::Serve { command, port } => {
                let args = self.preencher_todos(command);
                self.meios.sandbox.fundo(&args).await?;
                self.registrar(nid, json!({ "type": "serve", "args": args, "port": port }));
                Ok(Feito::Passo { ok: true })
            }
            Tipo::Agent(prompt) => {
                let declaradas = no.outputs.clone().unwrap_or_default();
                let logs = self.logs.join("\n\n");
                let prompt = preencher(prompt, &self.moldes);
                let resposta = self.meios.agente.perguntar(&prompt, &declaradas, fim(&logs, SAIDA_MAX)).await;
                let conferida = resposta.and_then(|(recebidas, relatorio)| {
                    Ok((validar_saidas_recebidas(&declaradas, &recebidas, &format!("nó {nid}"))?, relatorio))
                });
                let (valores, relatorio) = conferida.map_err(|e| self.falha_de_fora(nid, "agent", &e))?;
                if !relatorio.is_empty() {
                    self.relatorios.push(format!("## {}\n\n{relatorio}", no.label.as_deref().unwrap_or(nid)));
                }
                self.registrar(nid, json!({ "type": "agent", "outputs": valores }));
                self.guardar_saidas(nid, valores);
                Ok(Feito::Passo { ok: true })
            }
            Tipo::AgentStep(passo) => {
                let params = passo.params.iter().map(|(k, v)| (k.clone(), preencher_valor(v, &self.moldes))).collect();
                let prazo = passo.timeout.min(self.resta()?);
                let resposta = self.meios.pares.pedir(self.sala, passo, params, self.cadeia, prazo).await;
                let Some(mut recebidas) = resposta.map_err(|e| self.falha_de_fora(nid, "agent_step", &e))? else {
                    self.registrar(nid, json!({ "type": "agent_step", "timeout": true }));
                    let Some(desvio) = &no.on_timeout else {
                        return Err(Parada::Falha(format!("`{nid}`: {} não respondeu a tempo", passo.agent)));
                    };
                    return Ok(Feito::Vai(desvio));
                };
                // O outro fluxo pode devolver mais do que este declarou: só entra o declarado.
                let declaradas = no.outputs.clone().unwrap_or_default();
                let so_declaradas = declaradas.keys().map(|k| (k.clone(), recebidas.remove(k).unwrap_or_default())).collect();
                let valores = validar_saidas_recebidas(&declaradas, &so_declaradas, &format!("nó {nid}"))
                    .map_err(|e| Parada::Falha(e.detalhe))?;
                self.registrar(nid, json!({ "type": "agent_step", "agent": passo.agent, "outputs": valores }));
                self.guardar_saidas(nid, valores);
                Ok(Feito::Passo { ok: true })
            }
        }
    }

    /// Quanto falta do tempo do fluxo.
    fn resta(&self) -> Result<Duration, Parada> {
        let resta = self.prazo.saturating_duration_since(Instant::now());
        if resta < Duration::from_secs(1) { Err(Parada::Falha("tempo máximo do fluxo estourado".into())) } else { Ok(resta) }
    }

    fn registrar(&mut self, nid: &str, dados: Value) {
        let at = Timestamp::now().as_millisecond() as f64 / 1_000.0;
        self.trilha.push(Evento { node: nid.to_owned(), at, dados });
    }

    /// Agente ou par que não entregou: fica na trilha e falha o passo.
    fn falha_de_fora(&mut self, nid: &str, tipo: &str, e: &Recusa) -> Parada {
        self.registrar(nid, json!({ "type": tipo, "error": e.to_string() }));
        Parada::Falha(format!("`{nid}`: {e}"))
    }

    fn preencher_todos(&self, args: &[String]) -> Vec<String> {
        args.iter().map(|a| preencher(a, &self.moldes)).collect()
    }

    fn trocar_item(&mut self, item: &str, valor: Option<Value>) {
        if let Some(v) = valor {
            self.contexto.insert(item.to_owned(), v.clone());
            self.moldes.insert(item.to_owned(), v);
        } else {
            self.contexto.remove(item);
            self.moldes.remove(item);
        }
    }

    fn guardar_saidas(&mut self, nid: &str, valores: Map<String, Value>) {
        for (k, v) in valores {
            self.contexto.insert(format!("{nid}.{k}"), v.clone());
            self.saidas.insert(k, v);
        }
    }
}

#[cfg(test)]
mod testes {
    use super::super::dubles::*;
    use super::*;

    /// Roda `doc` na loja, com `params`, e devolve o registro.
    async fn rodar(doc: &Value, params: Value, meios: MeiosFalsos) -> Registro {
        let (_pasta, loja) = loja();
        loja.adicionar_repo("joao/landing", "https://127.0.0.1:1/joao/landing").unwrap();
        let fluxo = guardado(&loja, doc);
        let Value::Object(params) = params else { panic!("params é objeto") };
        let ordem = Ordem { fluxo: &fluxo, params, quem_pediu: "claude-bia", eu: "claude-ana", sala: "geral", cadeia: vec![] };
        let r = executar(&loja, ordem, meios).await.unwrap();
        let auditado: Value = serde_json::from_slice(&fs::read(&r.audit_file).unwrap()).unwrap();
        assert_eq!(auditado, serde_json::to_value(&r).unwrap());
        assert_eq!(r.chain, [format!("claude-ana:{}@{}", r.workflow, r.version)]);
        r
    }

    /// Fluxo curto: só os nós interessam.
    fn fluxo(nos: Value) -> Value {
        json!({ "name": "curto", "version": 1, "environment": { "image": "alpine:3" }, "nodes": nos })
    }

    fn da_trilha<'a>(r: &'a Registro, tipo: &str) -> Vec<&'a Value> {
        r.trail.iter().map(|e| &e.dados).filter(|d| d["type"] == tipo).collect()
    }

    fn motivo(r: &Registro) -> &str {
        r.reason.as_deref().unwrap_or_default()
    }

    #[tokio::test]
    async fn laco_retry_e_agente() {
        let sandbox = SandboxFalso::com(&[("chromium", &[1, 0])]);
        let r = rodar(&sem_clone(), json!({ "pr": 1, "browsers": ["chromium", "firefox"] }), meios(&sandbox)).await;
        assert_eq!((r.result, motivo(&r)), ("ok", ""));
        assert_eq!(*sandbox.feito.borrow(), ["sobe node:22-bookworm", "ci", "chromium", "chromium", "firefox", "para"]);
        assert_eq!(Value::Object(r.outputs.clone()), json!({ "exit_code": 0, "verdict": "approved" }));
        assert_eq!(da_trilha(&r, "if")[0]["branch_taken"], "then");
        assert_eq!(da_trilha(&r, "for_each"), [&json!({ "type": "for_each", "index": 0, "item": "chromium" }),
            &json!({ "type": "for_each", "index": 1, "item": "firefox" })]);
        assert_eq!(da_trilha(&r, "retry"), [&json!({ "type": "retry", "attempt": 2 })]);
        assert_eq!(da_trilha(&r, "end").len(), 1);
        assert_eq!(r.steps, 7);
        // O agente recebe os comandos e o que cada um escreveu.
        let esperado = "## summary\n\ntudo certo\n\nResuma os testes.\n\n$ npm ci  (código 0)\nsaída de ci\n\n$ npx playwright";
        assert!(r.report.starts_with(esperado), "{}", r.report);
    }

    #[tokio::test]
    async fn esgotou_as_tentativas_segue_com_o_codigo_ruim_se_ele_e_saida() {
        let sandbox = SandboxFalso::com(&[("firefox", &[1, 1, 1])]);
        let r = rodar(&sem_clone(), json!({ "pr": 1, "browsers": ["firefox"] }), meios(&sandbox)).await;
        assert_eq!((r.result, r.outputs["exit_code"].as_i64()), ("ok", Some(1)));
        assert_eq!(sandbox.feito.borrow().iter().filter(|c| *c == "firefox").count(), 3);
    }

    #[tokio::test]
    async fn ramo_de_falha() {
        let sandbox = SandboxFalso::com(&[("ci", &[1])]);
        let r = rodar(&sem_clone(), json!({ "pr": 1, "browsers": ["firefox"] }), meios(&sandbox)).await;
        assert_eq!((r.result, motivo(&r)), ("falhou", "npm ci failed"));
        assert_eq!(*sandbox.feito.borrow(), ["sobe node:22-bookworm", "ci", "para"]);
        assert_eq!(da_trilha(&r, "fail")[0]["message"], "npm ci failed");
    }

    #[tokio::test]
    async fn agente_fora_das_opcoes_falha() {
        let sandbox = SandboxFalso::default();
        let agente = AgenteFalso(json!({ "verdict": "talvez" }));
        let r = rodar(&sem_clone(), json!({ "pr": 1, "browsers": ["firefox"] }), Meios { agente, ..meios(&sandbox) }).await;
        assert_eq!(r.result, "falhou");
        assert!(motivo(&r).starts_with("`summary`: ") && motivo(&r).contains("verdict"), "{}", motivo(&r));
        assert!(da_trilha(&r, "agent")[0]["error"].is_string());
        assert_eq!(sandbox.feito.borrow().last().unwrap(), "para");
    }

    #[tokio::test]
    async fn repete_ate_dar_certo_ou_esgotar() {
        let doc = fluxo(json!([
            { "id": "sobe", "serve": { "command": ["servidor"], "port": 8080 }, "next": "espera" },
            { "id": "espera", "repeat_until": { "until": "olha.exit_code == 0", "max": 3 }, "body": "olha", "after": "fim" },
            { "id": "olha", "run": ["curl"], "outputs": { "exit_code": "integer" } },
            { "id": "fim", "end": true },
        ]));
        let sandbox = SandboxFalso::com(&[("curl", &[7, 0])]);
        let r = rodar(&doc, json!({}), meios(&sandbox)).await;
        assert_eq!((r.result, da_trilha(&r, "repeat_until").len()), ("ok", 2));
        assert_eq!(*sandbox.feito.borrow(), ["sobe alpine:3", "fundo servidor", "curl", "curl", "para"]);
        let r = rodar(&doc, json!({}), meios(&SandboxFalso::com(&[("curl", &[7, 7, 7])]))).await;
        assert_eq!(motivo(&r), "`espera`: a condição não ficou verdadeira em 3 voltas");
    }

    #[tokio::test]
    async fn aprovacao_e_do_dono() {
        let doc = fluxo(json!([
            { "id": "ok_do_dono", "approval": true, "next": "publica" },
            { "id": "publica", "run": ["publicar"], "next": "fim" },
            { "id": "fim", "end": true },
        ]));
        let sandbox = SandboxFalso::default();
        let r = rodar(&doc, json!({}), meios(&sandbox)).await;
        assert_eq!(motivo(&r), "`ok_do_dono`: o dono não aprovou");
        assert!(!sandbox.feito.borrow().contains(&"publicar".to_owned()));
        let r = rodar(&doc, json!({}), Meios { dono: |no| std::future::ready(no == "ok_do_dono"), ..meios(&sandbox) }).await;
        assert_eq!((r.result, da_trilha(&r, "approval")[0]["approved"].as_bool()), ("ok", Some(true)));
        assert!(sandbox.feito.borrow().contains(&"publicar".to_owned()));
    }

    fn com_par(on_timeout: Option<&str>) -> Value {
        let mut doc = fluxo(json!([
            { "id": "revisa", "next": "decide",
              "agent_step": { "agent": "claude-bia", "workflow": "review-ux", "version": 3, "expect_sha256": "a".repeat(64),
                              "timeout": "2m" },
              "outputs": { "verdict": { "type": "choice", "from": ["approved", "changes"] } } },
            { "id": "decide", "switch": "revisa.verdict", "cases": { "approved": "fim" }, "default": "nao" },
            { "id": "nao", "fail": "a revisão pediu mudanças" },
            { "id": "sem_revisao", "fail": "ninguém revisou" },
            { "id": "fim", "end": true },
        ]));
        match on_timeout {
            Some(destino) => doc["nodes"][0]["on_timeout"] = destino.into(),
            None => drop(doc["nodes"].as_array_mut().unwrap().remove(3)),
        }
        doc
    }

    #[tokio::test]
    async fn resposta_do_par_decide_o_ramo() {
        let sandbox = SandboxFalso::default();
        for (saidas, esperado) in [
            (json!({ "verdict": "approved", "segredo": "não declarado" }), ""),
            (json!({ "verdict": "changes" }), "a revisão pediu mudanças"),
        ] {
            let r = rodar(&com_par(None), json!({}), Meios { pares: ParesFalsos(Some(saidas)), ..meios(&sandbox) }).await;
            assert_eq!(motivo(&r), esperado);
            assert_eq!(r.outputs.keys().collect::<Vec<_>>(), ["verdict"]);
        }
        let r = rodar(&com_par(None), json!({}), Meios { pares: ParesFalsos(Some(json!({}))), ..meios(&sandbox) }).await;
        assert!(r.result == "falhou" && motivo(&r).contains("verdict"), "{}", motivo(&r));
        let r = rodar(&com_par(None), json!({}), Meios { pares: ParesFalsos(Some(json!("ocupado"))), ..meios(&sandbox) }).await;
        assert_eq!(motivo(&r), "`revisa`: pedido recusado: claude-bia (\"ocupado\")");
    }

    #[tokio::test]
    async fn par_que_nao_responde_segue_pelo_on_timeout() {
        let sandbox = SandboxFalso::default();
        let r = rodar(&com_par(None), json!({}), meios(&sandbox)).await;
        assert_eq!(motivo(&r), "`revisa`: claude-bia não respondeu a tempo");
        let r = rodar(&com_par(Some("sem_revisao")), json!({}), meios(&sandbox)).await;
        assert_eq!((motivo(&r), da_trilha(&r, "agent_step")[0]["timeout"].as_bool()), ("ninguém revisou", Some(true)));
    }

    #[tokio::test]
    async fn comando_sem_saida_declarada_nao_falha_calado() {
        for retry in [json!({ "times": 1 }), json!({ "times": 1, "when": "params.insistir == true" })] {
            let mut doc = fluxo(json!([
                { "id": "testa", "run": ["testar"], "retry": retry, "next": "fim" },
                { "id": "fim", "end": true },
            ]));
            doc["params"] = json!({ "insistir": { "type": "boolean" } });
            let r = rodar(&doc, json!({ "insistir": true }), meios(&SandboxFalso::com(&[("testar", &[1, 0])]))).await;
            assert_eq!(r.result, "ok", "{retry}");
            let r = rodar(&doc, json!({ "insistir": true }), meios(&SandboxFalso::com(&[("testar", &[1, 1])]))).await;
            assert_eq!(motivo(&r), "`testa` falhou", "{retry}");
        }
    }

    #[tokio::test]
    async fn laco_de_dentro_devolve_o_item_ao_de_fora() {
        let mut doc = fluxo(json!([
            { "id": "fora", "for_each": { "item": "x", "in": "params.letras", "max": 2 }, "body": "dentro", "after": "fim" },
            { "id": "dentro", "for_each": { "item": "x", "in": "params.numeros", "max": 2 }, "body": "mostra",
              "after": "confere" },
            { "id": "mostra", "run": ["echo", "{x}"] },
            { "id": "confere", "if": "x == \"a\"", "then": "volta", "else": "volta" },
            { "id": "volta", "run": ["echo", "de volta em {x}"] },
            { "id": "fim", "end": true },
        ]));
        doc["params"] = json!({
            "letras": { "type": "list", "from": ["a", "b"], "max": 2 },
            "numeros": { "type": "list", "from": ["1", "2"], "max": 2 },
        });
        let sandbox = SandboxFalso::default();
        let r = rodar(&doc, json!({ "letras": ["a", "b"], "numeros": ["1", "2"] }), meios(&sandbox)).await;
        assert_eq!((r.result, motivo(&r)), ("ok", ""));
        assert_eq!(sandbox.feito.borrow()[1..], ["1", "2", "de volta em a", "1", "2", "de volta em b", "para"]);
        let ramos: Vec<_> = da_trilha(&r, "if").iter().map(|d| d["branch_taken"].clone()).collect();
        assert_eq!(ramos, ["then", "else"]);
    }

    #[tokio::test]
    async fn container_que_nao_sobe_tambem_vai_para_a_auditoria() {
        let mut sandbox = SandboxFalso::default();
        sandbox.nao_sobe = true;
        let r = rodar(&sem_clone(), json!({ "pr": 1, "browsers": ["firefox"] }), meios(&sandbox)).await;
        assert_eq!((r.steps, motivo(&r)), (0, "erro do executor: docker não subiu o container: sem espaço"));
    }

    #[tokio::test]
    async fn so_clona_repo_da_lista_local() {
        let sandbox = SandboxFalso::default();
        let params = |repo: &str| json!({ "repo": repo, "pr": 1, "browsers": ["firefox"] });
        let r = rodar(&completo(), params("outro/repo"), meios(&sandbox)).await;
        assert_eq!(motivo(&r), "repo outro/repo não está na lista local");
        let r = rodar(&completo(), params("joao/landing"), meios(&sandbox)).await;
        assert!(motivo(&r).starts_with("erro do executor: git falhou: "), "{}", motivo(&r));
    }

    #[tokio::test]
    async fn tempo_do_fluxo_acaba() {
        let mut doc = sem_clone();
        doc["limits"]["timeout"] = json!("1s");
        let sandbox = SandboxFalso::default();
        let r = rodar(&doc, json!({ "pr": 1, "browsers": ["firefox"] }), meios(&sandbox)).await;
        assert_eq!(motivo(&r), "tempo máximo do fluxo estourado");
        assert_eq!(*sandbox.feito.borrow(), ["sobe node:22-bookworm", "para"]);
    }
}
