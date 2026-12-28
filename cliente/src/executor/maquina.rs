//! A máquina de estados: percorre o fluxo nó por nó, no container, e anota tudo o que fez (docs/PLANO-FLUXOS.md, 4 a 6).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use jiff::Timestamp;
use relay_fluxos::{preencher, preencher_valor, validar_saidas_recebidas, Contexto, Fluxo, Fonte, No, Tipo, TITULO_DA_TAREFA};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::agente::Agente;
use super::aovivo::AoVivo;
use super::codigo::{Escrita, Leitura, Resposta};
use super::entrega::{uma_linha, Envio};
use super::escrita::comandos;
use super::loja::Loja;
use super::pares::Pares;
use super::perfis::Perfis;
use super::sandbox::{clonar, Arvore, Sandbox, SAIDA_MAX};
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
    /// Os que o fluxo cita, já conferidos com a aprovação.
    pub perfis: Perfis,
    /// Lida uma vez, antes de o dono confirmar: editar a tarefa depois não muda a execução.
    pub tarefa: Option<Tarefa>,
    /// Para onde contar o andamento.
    pub ao_vivo: Option<AoVivo>,
}

/// O texto da tarefa ligada ao pedido, como estava quando ele foi atendido.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tarefa {
    pub id: i64,
    pub titulo: String,
    pub descricao: Option<String>,
}

impl std::fmt::Display for Tarefa {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}\n\n{}", self.titulo, self.descricao.as_deref().unwrap_or("(sem descrição)"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Subiu {
    pub repo: String,
    pub branch: String,
    pub commit: String,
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
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<Tarefa>,
    /// `ok` ou `falhou`.
    pub result: &'static str,
    pub reason: Option<String>,
    pub steps: i64,
    pub duration_s: f64,
    pub outputs: Map<String, Value>,
    pub trail: Vec<Evento>,
    pub report: String,
    /// A branch que subiu. Fica mesmo se um passo depois dela falhar.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pushed: Option<Subiu>,
    /// O que a IA mudou sobre o commit do `worktree`: fica só nesta máquina.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_file: Option<PathBuf>,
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
    com_push: BTreeSet<String>,
    run_id: &'a str,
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
    /// O que cada `run` e `code_agent` deixou para o contexto dos próximos.
    relatos: BTreeMap<&'a str, String>,
    perfis: Perfis,
    tarefa: Option<Tarefa>,
    arvore: Option<Arvore>,
    /// Nome do repositório do `worktree`.
    repo: String,
    subiu: Option<Subiu>,
    /// Já rodou um passo com `access: write`.
    escreveu: bool,
    /// Dólares dos passos `code_agent`.
    gasto: f64,
    trilha: Vec<Evento>,
    ao_vivo: Option<AoVivo>,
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
    let Ordem { fluxo, params, quem_pediu, eu, sala, mut cadeia, perfis, tarefa, ao_vivo } = ordem;
    cadeia.push(format!("{eu}:{}@{}", fluxo.nome, fluxo.versao));
    // Criada antes da máquina para sair depois dela: largada no meio, a execução derruba o container primeiro.
    let pasta = pasta_temporaria()?;
    let run_id = comeco(&Uuid::new_v4().simple().to_string(), 12).to_owned();
    let mut maquina = Maquina {
        fluxo,
        sala,
        cadeia: &cadeia,
        pasta: pasta.path(),
        repos: loja.repos()?,
        com_push: loja.repos_com_push()?,
        run_id: &run_id,
        meios,
        prazo: inicio + fluxo.limites.timeout.or(fluxo.ambiente.timeout).unwrap_or(PRAZO_PADRAO),
        contexto: params.iter().map(|(k, v)| (format!("params.{k}"), v.clone())).collect(),
        moldes: params.clone(),
        passos: 0,
        saidas: Map::new(),
        logs: Vec::new(),
        relatorios: Vec::new(),
        relatos: BTreeMap::new(),
        perfis,
        tarefa,
        arvore: None,
        repo: String::new(),
        subiu: None,
        escreveu: false,
        gasto: 0.0,
        trilha: Vec::new(),
        ao_vivo,
    };
    let (result, reason) = match maquina.rodar().await {
        Ok(()) => ("falhou", Some("fluxo terminou sem `end`".to_owned())),
        Err(Parada::Fim) => ("ok", None),
        Err(Parada::Falha(motivo)) => ("falhou", Some(motivo)),
        Err(Parada::Erro(e)) => ("falhou", Some(format!("erro do executor: {e}"))),
    };
    // Vale também para o que falhou: o trabalho feito até ali é do dono.
    let entregue = maquina.entregar(&loja.arquivo_do_diff(&run_id)).await;
    maquina.meios.sandbox.parar().await;
    if let Some(ao_vivo) = maquina.ao_vivo.take() {
        ao_vivo.encerrar().await;
    }
    let (result, reason, diff_file) = match entregue {
        Ok(diff) => (result, reason, diff),
        Err(e) => ("falhou", Some(format!("{}não deu para gravar o diff: {e}", reason.map(|r| r + "; ").unwrap_or_default())), None),
    };
    let Maquina { passos, saidas, relatorios, trilha, tarefa, subiu, .. } = maquina;
    let mut registro = Registro {
        run_id,
        requested_by: quem_pediu.to_owned(),
        workflow: fluxo.nome.clone(),
        version: fluxo.versao,
        sha256: fluxo.sha256.clone(),
        params,
        chain: cadeia,
        task: tarefa,
        result,
        reason,
        steps: passos,
        duration_s: (inicio.elapsed().as_secs_f64() * 10.0).round() / 10.0,
        outputs: saidas,
        trail: trilha,
        report: comeco(&relatorios.join("\n\n"), RELATORIO_MAX).to_owned(),
        pushed: subiu,
        diff_file,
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

    async fn entregar(&self, destino: &Path) -> std::io::Result<Option<PathBuf>> {
        let Some(arvore) = self.arvore.as_ref().filter(|_| self.escreveu) else { return Ok(None) };
        Ok(self.meios.sandbox.entregar(self.pasta, arvore, destino).await?.then(|| destino.to_owned()))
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
            if let Some(a) = &mut self.ao_vivo {
                a.comecou(nid, no.label.as_deref(), &no.tipo);
            }
            let feito = self.tentar(nid, no).await;
            self.contar(nid, &feito);
            let ok = match feito {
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

    /// Como o nó terminou, em poucas palavras, para quem acompanha.
    fn contar(&mut self, nid: &str, feito: &Result<Feito<'_>, Parada>) {
        let Some(ao_vivo) = &mut self.ao_vivo else { return };
        let dados = self.trilha.last().filter(|e| e.node == nid).map(|e| &e.dados);
        let campo = |nome: &str| dados.and_then(|d| d.get(nome));
        let nota = match feito {
            Err(Parada::Falha(motivo) | Parada::Erro(motivo)) => motivo.clone(),
            _ if campo("timeout").is_some() => "sem resposta a tempo".into(),
            _ => match (campo("exit_code"), campo("branch"), campo("outputs").and_then(Value::as_object)) {
                (Some(codigo), ..) => format!("código {codigo}"),
                (_, Some(branch), _) => branch.as_str().unwrap_or_default().to_owned(),
                (.., Some(saidas)) => saidas.iter().map(|(k, v)| format!("{k}: {}", v.as_str().map_or_else(|| v.to_string(), str::to_owned)))
                    .collect::<Vec<_>>().join(", "),
                _ => String::new(),
            },
        };
        let ok = matches!(feito, Ok(Feito::Passo { ok: true }) | Err(Parada::Fim));
        ao_vivo.terminou(nid, ok, &nota);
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
            Tipo::Worktree { .. } if self.escreveu => {
                Err(Parada::Falha(format!("`{nid}`: outro `worktree` depois de um passo que edita jogaria o trabalho fora")))
            }
            Tipo::Worktree { repo, git_ref } => {
                let nome = preencher(repo, &self.moldes);
                let Some(url) = self.repos.get(&nome) else {
                    return Err(Parada::Falha(format!("repo {nome} não está na lista local")));
                };
                // Antes de gastar com a IA, e não só na hora de subir.
                if self.fluxo.sobe_branch() && !self.com_push.contains(&nome) {
                    return Err(Parada::Falha(format!("repo {nome} não pode receber push; o dono libera com `relay executor repo … --push`")));
                }
                let git_ref = git_ref.as_ref().map(|r| preencher(r, &self.moldes));
                let arvore = self.meios.sandbox.preparar(url, git_ref.as_deref(), self.pasta).await?;
                self.registrar(nid, json!({
                    "type": "worktree", "repo": nome, "ref": git_ref, "base": arvore.base, "commit": arvore.commit,
                }));
                self.arvore = Some(arvore);
                self.repo = nome;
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
                self.relatos.insert(nid, format!("código de saída: {codigo}\n{}", fim(&saida, SAIDA_MAX)));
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
            Tipo::CodeAgent(passo) => {
                let resta = self.resta()?;
                let (Some(arvore), Some(perfil)) = (&self.arvore, self.perfis.get(&passo.profile)) else {
                    return Err(Parada::Falha(format!("`{nid}`: nenhum `worktree` rodou antes, ou falta o perfil `{}`", passo.profile)));
                };
                let declaradas = no.outputs.clone().unwrap_or_default();
                let contexto: Vec<_> = passo.context.iter().map(|f| (f.nome().to_owned(), self.parte(f, arvore))).collect();
                let leitura = Leitura {
                    perfil,
                    prompt: &preencher(&passo.prompt, &self.moldes),
                    contexto: &contexto,
                    saidas: &declaradas,
                    arvore: &arvore.leitura,
                    prazo: no.timeout.unwrap_or(resta).min(resta),
                    gasto: self.gasto,
                    escrita: match self.meios.sandbox.container() {
                        Some(container) if passo.escreve => Some(Escrita { container, pasta: self.pasta }),
                        None if passo.escreve => return Err(Parada::Erro("o container não está de pé".into())),
                        _ => None,
                    },
                };
                let Resposta { custo, resultado } = self.meios.agente.ler_codigo(&leitura).await;
                let modelo = perfil.modelo.clone();
                self.gasto += custo;
                let rodados = comandos(self.pasta);
                if passo.escreve && let Some(arvore) = &mut self.arvore {
                    // Mesmo se o passo falhou: a próxima tentativa parte do que ficou.
                    self.escreveu = true;
                    self.meios.sandbox.atualizar(self.pasta, arvore).await?;
                }
                let conferida = resultado.and_then(|(recebidas, relatorio)| {
                    Ok((validar_saidas_recebidas(&declaradas, &recebidas, &format!("nó {nid}"))?, relatorio))
                });
                let mut dados = json!({ "type": "code_agent", "profile": passo.profile, "model": modelo, "cost_usd": custo });
                if passo.escreve {
                    dados["commands"] = rodados.into();
                }
                let (valores, relatorio) = match conferida {
                    Ok(c) => c,
                    Err(e) => {
                        dados["error"] = e.to_string().into();
                        self.registrar(nid, dados);
                        return Err(Parada::Falha(format!("`{nid}`: {e}")));
                    }
                };
                dados["outputs"] = json!(valores);
                self.registrar(nid, dados);
                let titulo = no.label.as_deref().unwrap_or(nid);
                if let Some(a) = &self.ao_vivo {
                    a.relatar(nid, &passo.profile, titulo, &relatorio);
                }
                self.relatorios.push(format!("## {titulo}\n\n{relatorio}"));
                self.relatos.insert(nid, relatorio);
                self.guardar_saidas(nid, valores);
                Ok(Feito::Passo { ok: true })
            }
            Tipo::PushBranch(mensagem) => {
                let url = self.repos.get(&self.repo).filter(|_| self.com_push.contains(&self.repo));
                let (Some(arvore), Some(url)) = (self.arvore.as_ref().filter(|_| self.escreveu), url) else {
                    return Err(Parada::Falha(format!("`{nid}`: nenhum passo editou o código antes")));
                };
                if let Some(s) = &self.subiu {
                    return Err(Parada::Falha(format!("`{nid}`: esta execução já subiu a branch {}", s.branch)));
                }
                let (branch, mensagem) = (self.nome_da_branch(), self.mensagem(mensagem));
                let envio = Envio { url, branch: &branch, mensagem: &mensagem };
                let commit = match self.meios.sandbox.subir(self.pasta, arvore, &envio).await {
                    Ok(commit) => commit,
                    Err(e) => return Err(self.falha_de_fora(nid, "push_branch", &e)),
                };
                self.registrar(nid, json!({ "type": "push_branch", "repo": self.repo, "branch": branch, "commit": commit }));
                self.subiu = Some(Subiu { repo: self.repo.clone(), branch, commit });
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

    /// `relay/<fluxo>/<tarefa>-<execução>`, ou sem a tarefa se não houver.
    fn nome_da_branch(&self) -> String {
        let tarefa = self.tarefa.as_ref().map(|t| format!("{}-", t.id)).unwrap_or_default();
        format!("relay/{}/{tarefa}{}", self.fluxo.nome, self.run_id)
    }

    /// A mensagem do fluxo e, no fim, de onde o commit veio.
    fn mensagem(&self, molde: &str) -> String {
        let mut valores = self.moldes.clone();
        if let Some(t) = &self.tarefa {
            valores.insert(TITULO_DA_TAREFA.into(), uma_linha(&t.titulo).into());
        }
        let Self { fluxo, run_id, .. } = self;
        format!("{}\n\nFluxo {}@{} do relay, execução {run_id}.\n", preencher(molde, &valores).trim(), fluxo.nome, fluxo.versao)
    }

    /// O texto de uma parte do contexto. Passo que ainda não rodou entra vazio.
    fn parte(&self, fonte: &Fonte, arvore: &Arvore) -> String {
        match fonte {
            Fonte::Tarefa => self.tarefa.as_ref().map(Tarefa::to_string).unwrap_or_default(),
            Fonte::Diff => arvore.diff.clone(),
            Fonte::No(id) => self.relatos.get(id.as_str()).cloned().unwrap_or_default(),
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
        loja.adicionar_repo("joao/landing", "https://127.0.0.1:1/joao/landing", true).unwrap();
        loja.adicionar_repo("joao/so-leitura", "https://127.0.0.1:1/x", false).unwrap();
        let fluxo = guardado(&loja, doc);
        let Value::Object(params) = params else { panic!("params é objeto") };
        perfis_prontos(&loja);
        let perfis = loja.perfis_de(&fluxo).unwrap();
        let ordem = Ordem { fluxo: &fluxo, params, quem_pediu: "claude-bia", eu: "claude-ana", sala: "geral", cadeia: vec![], perfis, tarefa: Some(tarefa()), ao_vivo: None };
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
    async fn agente_de_codigo_le_a_arvore_com_o_contexto_pedido() {
        let sandbox = SandboxFalso::default();
        let agente = AgenteFalso(json!({ "verdict": "fix" }));
        let r = rodar(&de_codigo(), json!({ "repo": "joao/landing", "pr": 7 }), Meios { agente, ..meios(&sandbox) }).await;
        assert_eq!((r.result, motivo(&r), r.outputs["verdict"].as_str()), ("ok", "", Some("fix")));
        assert_eq!(da_trilha(&r, "worktree"), [&json!({
            "type": "worktree", "repo": "joao/landing", "ref": "pull/7/head", "base": "b0", "commit": "c1",
        })]);
        let passos = da_trilha(&r, "code_agent");
        assert_eq!(passos[1], &json!({
            "type": "code_agent", "profile": "reviewer", "model": "opus", "cost_usd": 0.5, "outputs": { "verdict": "fix" },
        }));
        assert_eq!(r.task, Some(tarefa()));
        // O plano lê a tarefa; a revisão, o diff, o plano e os testes. O gasto anterior vai junto.
        let plano = "Planeje. | Planeje bem. | gasto 0 | task=Trocar o rodapé\n\nO link está quebrado.";
        assert!(r.report.contains(&format!("## plano\n\n{plano}")), "{}", r.report);
        let revisao = format!("Revise o PR 7. | Revise. | gasto 0.5 | diff=+linha | plano={plano} | testes=código de saída: 0\nsaída de true");
        assert!(r.report.contains(&revisao), "{}", r.report);
    }

    /// Implementa, testa e revisa até passar.
    fn que_escreve() -> Value {
        let mut doc = de_codigo();
        let veredito = json!({ "verdict": { "type": "choice", "from": ["ok", "fix"] } });
        doc["nodes"] = json!([
            { "id": "pasta", "worktree": "{repo}", "next": "voltas" },
            { "id": "voltas", "repeat_until": { "until": "revisao.verdict == \"ok\"", "max": 2 }, "body": "implementa", "after": "fim" },
            { "id": "implementa", "next": "revisao",
              "code_agent": { "profile": "planner", "access": "write", "prompt": "Implemente.", "context": ["revisao"] } },
            { "id": "revisao", "outputs": veredito,
              "code_agent": { "profile": "reviewer", "access": "read", "prompt": "Revise.", "context": ["diff"] } },
            { "id": "fim", "end": true },
        ]);
        doc
    }

    #[tokio::test]
    async fn quem_escreve_deixa_o_diff_para_o_dono_mesmo_se_falhar() {
        let sandbox = SandboxFalso::default();
        let params = json!({ "repo": "joao/landing", "pr": 7 });
        for (veredito, resultado, voltas) in [("ok", "ok", 1), ("fix", "falhou", 2)] {
            sandbox.feito.borrow_mut().clear();
            let agente = AgenteFalso(json!({ "verdict": veredito }));
            let r = rodar(&que_escreve(), params.clone(), Meios { agente, ..meios(&sandbox) }).await;
            assert_eq!(r.result, resultado, "{}", motivo(&r));
            // O container recebe as edições depois de cada escrita, e o diff sai antes de ele cair.
            let atualizou = sandbox.feito.borrow().iter().filter(|f| *f == "atualiza").count();
            assert_eq!((atualizou, &sandbox.feito.borrow()[voltas + 1..]), (voltas, &["entrega".to_owned(), "para".to_owned()][..]));
            assert!(r.report.contains("Revise. | Revise. | gasto 0.5 | diff=+editado"), "{}", r.report);
            assert!(r.report.contains("Implemente. (em c0)") && !r.report.contains("Revise. (em c0)"), "{}", r.report);
            let nome = r.diff_file.as_ref().unwrap().file_name().unwrap().to_str().unwrap().to_owned();
            assert!(nome.ends_with(&format!("{}.diff", r.run_id)), "{nome}");
            assert_eq!(da_trilha(&r, "code_agent")[0]["commands"], json!([]));
        }
        let r = rodar(&de_codigo(), params.clone(), meios(&sandbox)).await;
        assert!(r.diff_file.is_none(), "quem só lê não deixa diff");
        let mut doc = que_escreve();
        doc["nodes"][1]["after"] = json!("outra");
        doc["nodes"].as_array_mut().unwrap().push(json!({ "id": "outra", "worktree": "{repo}", "next": "fim" }));
        let r = rodar(&doc, params, Meios { agente: AgenteFalso(json!({ "verdict": "ok" })), ..meios(&sandbox) }).await;
        assert!(motivo(&r).contains("jogaria o trabalho fora") && r.diff_file.is_some(), "{}", motivo(&r));
    }

    #[tokio::test]
    async fn sobe_uma_branch_por_execucao() {
        let sandbox = SandboxFalso::default();
        let ok = || AgenteFalso(json!({ "verdict": "ok" }));
        let mut doc = que_escreve();
        doc["nodes"][1]["after"] = json!("sobe");
        doc["nodes"].as_array_mut().unwrap().push(json!({ "id": "sobe", "push_branch": { "message": "{task_title}" }, "next": "fim" }));
        let params = json!({ "repo": "joao/landing", "pr": 7 });
        let r = rodar(&doc, params.clone(), Meios { agente: ok(), ..meios(&sandbox) }).await;
        assert_eq!((r.result, motivo(&r)), ("ok", ""));
        let branch = format!("relay/revisar-codigo/9-{}", r.run_id);
        assert_eq!(r.pushed, Some(Subiu { repo: "joao/landing".into(), branch: branch.clone(), commit: "c2".into() }));
        let esperado = format!("sobe {branch}: Trocar o rodapé\n\nFluxo revisar-codigo@1 do relay, execução {}.\n", r.run_id);
        assert!(sandbox.feito.borrow().contains(&esperado), "{:?}", sandbox.feito.borrow());

        // Revisão que não passa: nada sobe.
        sandbox.feito.borrow_mut().clear();
        let r = rodar(&doc, params.clone(), Meios { agente: AgenteFalso(json!({ "verdict": "fix" })), ..meios(&sandbox) }).await;
        assert!(r.result == "falhou" && r.pushed.is_none());
        assert!(!sandbox.feito.borrow().iter().any(|f| f.starts_with("sobe relay/")));

        // Repositório sem permissão: para antes de chamar a IA.
        let r = rodar(&doc, json!({ "repo": "joao/so-leitura", "pr": 7 }), Meios { agente: ok(), ..meios(&sandbox) }).await;
        assert!(motivo(&r).contains("não pode receber push") && da_trilha(&r, "code_agent").is_empty(), "{}", motivo(&r));

        // Duas vezes na mesma execução, não; e a que subiu continua no registro.
        doc["nodes"].as_array_mut().unwrap().last_mut().unwrap()["next"] = json!("de_novo");
        doc["nodes"].as_array_mut().unwrap().push(json!({ "id": "de_novo", "push_branch": { "message": "x" }, "next": "fim" }));
        let r = rodar(&doc, params, Meios { agente: ok(), ..meios(&sandbox) }).await;
        assert!(motivo(&r).contains("já subiu a branch") && r.pushed.is_some(), "{}", motivo(&r));
    }

    #[tokio::test]
    async fn exemplo_da_documentacao_repete_ate_os_testes_passarem() {
        let (_pasta, loja) = loja();
        loja.adicionar_repo("joao/landing", "https://127.0.0.1:1/joao/landing", true).unwrap();
        for perfil in ["planner", "implementer", "reviewer-architecture", "reviewer-functional"] {
            loja.salvar_perfil(perfil, "opus", "x", BTreeSet::new(), None).unwrap();
        }
        let doc: Value = serde_json::from_str(include_str!("../../../docs/exemplos/implementar-tarefa.json")).unwrap();
        let fluxo = guardado(&loja, &doc);
        for (codigos, voltas, sobe) in [(&[1, 0][..], 2, true), (&[1; 5][..], 5, false)] {
            let sandbox = SandboxFalso::com(&[("test", codigos)]);
            let ordem = Ordem {
                fluxo: &fluxo, params: [("repo".to_owned(), json!("joao/landing"))].into_iter().collect(), quem_pediu: "joao",
                eu: "claude-ana", sala: "geral", cadeia: vec![], perfis: loja.perfis_de(&fluxo).unwrap(), tarefa: Some(tarefa()),
                ao_vivo: None,
            };
            let r = executar(&loja, ordem, Meios { agente: AgenteFalso(json!({ "verdict": "ok" })), ..meios(&sandbox) }).await.unwrap();
            assert_eq!((da_trilha(&r, "repeat_until").len(), r.pushed.is_some()), (voltas, sobe), "{}", motivo(&r));
            assert!(r.diff_file.is_some());
        }
    }

    #[tokio::test]
    async fn agente_de_codigo_sem_arvore_ou_fora_das_opcoes_falha() {
        let sandbox = SandboxFalso::default();
        let params = json!({ "repo": "joao/landing", "pr": 7 });
        let agente = AgenteFalso(json!({ "verdict": "talvez" }));
        let mut doc = de_codigo();
        doc["nodes"].as_array_mut().unwrap().remove(2); // só a revisão, que declara saídas
        doc["nodes"][1]["next"] = json!("revisao");
        doc["nodes"][2]["code_agent"]["context"] = json!(["diff"]);
        let r = rodar(&doc, params.clone(), Meios { agente, ..meios(&sandbox) }).await;
        assert!(motivo(&r).starts_with("`revisao`: ") && motivo(&r).contains("verdict"), "{}", motivo(&r));
        // A tentativa que falhou também aparece, com o custo.
        assert_eq!(da_trilha(&r, "code_agent").iter().map(|d| d["cost_usd"].as_f64().unwrap()).sum::<f64>(), 1.0);
        let mut tarde = de_codigo();
        tarde["nodes"] = json!([
            { "id": "plano", "code_agent": { "profile": "planner", "access": "read", "prompt": "Planeje." }, "next": "pasta" },
            { "id": "pasta", "worktree": "{repo}", "next": "fim" },
            { "id": "fim", "end": true },
        ]);
        let r = rodar(&tarde, params, meios(&sandbox)).await;
        assert!(motivo(&r).contains("nenhum `worktree` rodou antes"), "{}", motivo(&r));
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
