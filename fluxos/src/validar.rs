//! Validação estática (seções 3, 11.1–11.3 e 12): do JSON para o fluxo tipado, com o primeiro problema encontrado.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde_json::{Map, Value};

use crate::{
    erro, sem_layout, sha256_de, Condicao, Resultado, ANINHAMENTO_MAX, FOR_EACH_MAX, NOS_MAX, PASSOS_TETO, REPEAT_MAX, REPOS_APROVADOS,
    RETRY_MAX, TAM_MAX,
};

macro_rules! regex {
    ($nome:ident, $texto:expr) => {
        pub(crate) static $nome: LazyLock<Regex> = LazyLock::new(|| Regex::new($texto).expect("regex do esquema"));
    };
}
regex!(ID, r"^[a-z][a-z0-9_]{0,39}$");
regex!(NOME, r"^[a-z][a-z0-9-]{0,47}$");
// Valores de choice/list e chaves de `cases`.
regex!(VALOR, r"^[A-Za-z0-9][A-Za-z0-9._/@:+-]{0,99}$");
regex!(AGENTE, r"^[\w.-]{1,32}$");
regex!(SHA, r"^[0-9a-f]{64}$");
regex!(DURACAO, r"^([1-9][0-9]{0,4})(s|m|h)$");
regex!(MOLDE, r"\{([a-z][a-z0-9_]*)\}");
regex!(IMAGEM, r"^[\w.:/@-]{1,200}$");
regex!(HOST, r"^[a-z0-9.-]{1,253}$");
regex!(REF_DE_SAIDA, r"^[a-z][a-z0-9_]*\.[a-z][a-z0-9_]*$");

/// Chave de cada tipo de nó e o que mais ele aceita, além das comuns.
const TIPOS: [(&str, &[&str]); 15] = [
    ("clone", &["ref"]),
    ("worktree", &["ref"]),
    ("run", &[]),
    ("serve", &[]),
    ("agent", &[]),
    ("agent_step", &[]),
    ("code_agent", &[]),
    ("push_branch", &[]),
    ("if", &["then", "else"]),
    ("switch", &["cases", "default"]),
    ("for_each", &["body", "after"]),
    ("repeat_until", &["body", "after"]),
    ("approval", &[]),
    ("fail", &[]),
    ("end", &[]),
];
const CHAVES_TOPO: [&str; 9] = ["name", "version", "description", "params", "environment", "limits", "nodes", "steps", "layout"];
const CHAVES_COMUNS: [&str; 7] = ["id", "label", "next", "outputs", "retry", "timeout", "on_timeout"];
/// Chaves em português de versões antigas do plano: erro com a sugestão certa (seção 9).
const EM_PORTUGUES: [(&str, &str); 26] = [
    ("nome", "name"), ("versao", "version"), ("descricao", "description"), ("parametros", "params"), ("ambiente", "environment"),
    ("limites", "limits"), ("nos", "nodes"), ("passos", "steps"), ("rodar", "run"), ("clonar", "clone"), ("servir", "serve"),
    ("agente", "agent"), ("se", "if"), ("entao", "then"), ("senao", "else"), ("escolher", "switch"), ("para_cada", "for_each"),
    ("repetir_ate", "repeat_until"), ("aprovar", "approval"), ("falhar", "fail"), ("terminar", "end"), ("proximo", "next"),
    ("saidas", "outputs"), ("tentar_de_novo", "retry"), ("corpo", "body"), ("depois", "after"),
];
/// Molde que só a mensagem do `push_branch` tem: o título da tarefa ligada ao pedido.
pub const TITULO_DA_TAREFA: &str = "task_title";
const LIMITE_NUMERO: i64 = 1_000_000_000;

/// Fluxo validado, já em forma de grafo (o formato linear `steps` vira nós).
#[derive(Debug, Clone)]
pub struct Fluxo {
    /// Forma canônica, sem `layout`.
    pub doc: Value,
    pub sha256: String,
    pub nome: String,
    pub versao: i64,
    pub params: BTreeMap<String, Param>,
    pub ambiente: Ambiente,
    pub limites: Limites,
    pub nos: BTreeMap<String, No>,
    pub inicio: String,
    /// Passos no pior caso.
    pub pior_caso: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ambiente {
    pub image: String,
    pub network: Vec<String>,
    pub timeout: Option<Duration>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Limites {
    pub max_steps: i64,
    pub timeout: Option<Duration>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Param {
    Escolha(Opcoes),
    Lista { de: Vec<String>, max: usize },
    Inteiro { min: i64, max: i64 },
    Booleano,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opcoes {
    /// Os repos aprovados na máquina de quem executa.
    ReposAprovados,
    Valores(Vec<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Saida {
    Inteiro,
    Booleano,
    Escolha(Vec<String>),
}

#[derive(Debug, Clone)]
pub struct No {
    pub tipo: Tipo,
    pub label: Option<String>,
    pub next: Option<String>,
    /// `None` = não declara; `run` que não declara `exit_code` falha com código diferente de zero.
    pub outputs: Option<BTreeMap<String, Saida>>,
    pub retry: Option<Retry>,
    pub timeout: Option<Duration>,
    pub on_timeout: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Retry {
    pub times: i64,
    pub when: Option<Condicao>,
}

#[derive(Debug, Clone)]
pub enum Tipo {
    Clone { repo: String, git_ref: Option<String> },
    /// Como o `clone`, mais a base (de onde a `ref` saiu da branch padrão) e uma cópia para o `code_agent`.
    Worktree { repo: String, git_ref: Option<String> },
    Run(Vec<String>),
    Serve { command: Vec<String>, port: i64 },
    Agent(String),
    AgentStep(PassoRemoto),
    CodeAgent(PassoDeCodigo),
    /// Mensagem do commit. A branch é sempre nova, com nome dado pelo executor.
    PushBranch(String),
    If { cond: Condicao, then: String, senao: String },
    /// `sobre`: referência `no.saida` a uma saída choice.
    Switch { sobre: String, cases: BTreeMap<String, String>, default: String },
    /// `lista`: nome do parâmetro percorrido.
    ForEach { item: String, lista: String, max: usize, body: String, after: String },
    RepeatUntil { until: Condicao, max: i64, body: String, after: String },
    Approval,
    Fail(String),
    End,
}

/// Fluxo pedido ao executor de outro agente.
#[derive(Debug, Clone)]
pub struct PassoRemoto {
    pub agent: String,
    pub workflow: String,
    pub version: i64,
    pub expect_sha256: String,
    pub params: Map<String, Value>,
    pub timeout: Duration,
}

/// Agente que lê (e, com `escreve`, edita) o código com um perfil do dono da máquina (modelo e instruções não vêm do fluxo).
#[derive(Debug, Clone)]
pub struct PassoDeCodigo {
    pub profile: String,
    /// `access: write`: edita os arquivos e roda comandos no container.
    pub escreve: bool,
    pub prompt: String,
    pub context: Vec<Fonte>,
}

/// O que entra no contexto de um `code_agent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fonte {
    /// Título e descrição da tarefa ligada ao pedido.
    Tarefa,
    /// Da base do `worktree` até o código atual, com o que os passos já editaram.
    Diff,
    /// Relatório de um `code_agent`, ou código de saída e fim do log de um `run`.
    No(String),
}

impl Fonte {
    pub fn nome(&self) -> &str {
        match self {
            Self::Tarefa => "task",
            Self::Diff => "diff",
            Self::No(id) => id,
        }
    }
}

impl Fluxo {
    fn passos_de_codigo(&self) -> impl Iterator<Item = &PassoDeCodigo> {
        self.nos.values().filter_map(|n| if let Tipo::CodeAgent(p) = &n.tipo { Some(p) } else { None })
    }

    /// Perfis que a máquina de quem executa precisa ter.
    pub fn perfis(&self) -> BTreeSet<&str> {
        self.passos_de_codigo().map(|p| p.profile.as_str()).collect()
    }

    /// Se algum passo edita o código.
    pub fn escreve(&self) -> bool {
        self.passos_de_codigo().any(|p| p.escreve)
    }

    /// Se algum passo sobe uma branch.
    pub fn sobe_branch(&self) -> bool {
        self.nos.values().any(|n| matches!(n.tipo, Tipo::PushBranch(_)))
    }

    /// Se algum passo lê a tarefa ligada ao pedido.
    pub fn le_a_tarefa(&self) -> bool {
        self.passos_de_codigo().any(|p| p.context.contains(&Fonte::Tarefa))
            || self.nos.values().any(|n| matches!(n.tipo, Tipo::PushBranch(_)) && moldes(&n.tipo).contains(TITULO_DA_TAREFA))
    }
}

impl Tipo {
    pub fn nome(&self) -> &'static str {
        match self {
            Self::Clone { .. } => "clone",
            Self::Worktree { .. } => "worktree",
            Self::Run(_) => "run",
            Self::Serve { .. } => "serve",
            Self::Agent(_) => "agent",
            Self::AgentStep(_) => "agent_step",
            Self::CodeAgent(_) => "code_agent",
            Self::PushBranch(_) => "push_branch",
            Self::If { .. } => "if",
            Self::Switch { .. } => "switch",
            Self::ForEach { .. } => "for_each",
            Self::RepeatUntil { .. } => "repeat_until",
            Self::Approval => "approval",
            Self::Fail(_) => "fail",
            Self::End => "end",
        }
    }

    /// Primeiro nó do corpo, nos laços.
    pub fn corpo(&self) -> Option<&str> {
        match self {
            Self::ForEach { body, .. } | Self::RepeatUntil { body, .. } => Some(body),
            _ => None,
        }
    }
}

impl No {
    /// Setas explícitas, sem a ida do laço para o corpo.
    pub fn destinos(&self) -> Vec<&str> {
        let mut d: Vec<&str> = self.next.as_deref().into_iter().collect();
        match &self.tipo {
            Tipo::If { then, senao, .. } => d.extend([then.as_str(), senao.as_str()]),
            Tipo::Switch { cases, default, .. } => {
                d.push(default);
                d.extend(cases.values().map(String::as_str));
            }
            Tipo::ForEach { after, .. } | Tipo::RepeatUntil { after, .. } => d.push(after),
            _ => {}
        }
        d.extend(self.on_timeout.as_deref());
        d
    }
}

// ---------- pedaços do JSON ----------

type Objeto = Map<String, Value>;

/// Só objeto, lista, texto, inteiro e booleano: sem decimal (o hash canônico depende disso) e sem null.
fn tipos_json(v: &Value, caminho: &str) -> Resultado<()> {
    match v {
        Value::Object(o) => o.iter().try_for_each(|(k, x)| tipos_json(x, &format!("{caminho}.{k}"))),
        Value::Array(a) => a.iter().enumerate().try_for_each(|(i, x)| tipos_json(x, &format!("{caminho}[{i}]"))),
        Value::String(_) | Value::Bool(_) => Ok(()),
        Value::Number(n) if n.is_i64() || n.is_u64() => Ok(()),
        _ => Err(erro("tipo_invalido", format!("{caminho}: só texto, inteiro, booleano, lista e objeto (sem decimal nem null)."))),
    }
}

fn em_ingles(chave: &str) -> Option<&'static str> {
    EM_PORTUGUES.iter().find(|(pt, _)| *pt == chave).map(|(_, en)| *en)
}

/// Objeto só com chaves que o esquema conhece.
fn objeto<'a>(v: Option<&'a Value>, permitidas: &[&[&str]], onde: &str) -> Resultado<&'a Objeto> {
    let o = v.and_then(Value::as_object).ok_or_else(|| erro("formato_invalido", format!("{onde}: esperado um objeto.")))?;
    chaves(o, permitidas, onde)?;
    Ok(o)
}

fn chaves(o: &Objeto, permitidas: &[&[&str]], onde: &str) -> Resultado<()> {
    for k in o.keys() {
        if !permitidas.iter().any(|p| p.contains(&k.as_str())) {
            let dica = em_ingles(k).map(|en| format!(" Use `{en}` (o arquivo é em inglês).")).unwrap_or_default();
            return Err(erro("chave_desconhecida", format!("{onde}: chave `{k}` não existe no esquema.{dica}")));
        }
    }
    Ok(())
}

fn ident(v: Option<&Value>, onde: &str) -> Resultado<String> {
    v.and_then(Value::as_str).filter(|s| ID.is_match(s)).map(str::to_owned).ok_or_else(|| {
        erro("id_invalido", format!("{onde}: identificador deve ser minúsculo, começar com letra (a-z, 0-9, _; até 40)."))
    })
}

fn inteiro(v: Option<&Value>, onde: &str, min: i64, max: i64) -> Resultado<i64> {
    v.and_then(Value::as_i64)
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| erro("numero_invalido", format!("{onde}: inteiro de {min} a {max}.")))
}

fn opcoes(v: Option<&Value>, onde: &str) -> Resultado<Vec<String>> {
    const MAX: usize = 50;
    let lista = v.and_then(Value::as_array).filter(|l| {
        let unicos: BTreeSet<String> = l.iter().map(Value::to_string).collect();
        (1..=MAX).contains(&l.len()) && unicos.len() == l.len()
    });
    lista
        .ok_or_else(|| erro("opcoes_invalidas", format!("{onde}: lista de 1–{MAX} opções sem repetir.")))?
        .iter()
        .map(|x| {
            x.as_str().filter(|s| VALOR.is_match(s)).map(str::to_owned).ok_or_else(|| {
                erro("opcoes_invalidas", format!("{onde}: opção {x} inválida (letras, números e . _ / @ : + -)."))
            })
        })
        .collect()
}

pub(crate) fn duracao(v: &Value, campo: &str) -> Resultado<Duration> {
    let m = v
        .as_str()
        .and_then(|t| DURACAO.captures(t))
        .ok_or_else(|| erro("duracao_invalida", format!("{campo}: use 30s, 15m ou 2h.")))?;
    // Até 5 dígitos (o regex garante).
    let n: u64 = m[1].parse().unwrap_or_default();
    Ok(Duration::from_secs(n * match &m[2] {
        "s" => 1,
        "m" => 60,
        _ => 3600,
    }))
}

/// Texto que pode ter `{moldes}`.
fn molde(v: Option<&Value>, onde: &str) -> Resultado<String> {
    v.and_then(Value::as_str)
        .filter(|t| (1..=4000).contains(&t.chars().count()))
        .map(str::to_owned)
        .ok_or_else(|| erro("texto_invalido", format!("{onde}: texto de 1–4000 caracteres.")))
}

fn args(v: Option<&Value>, onde: &str) -> Resultado<Vec<String>> {
    v.and_then(Value::as_array)
        .filter(|l| (1..=64).contains(&l.len()))
        .ok_or_else(|| erro("args_invalidos", format!("{onde}: lista de 1–64 argumentos (sem shell).")))?
        .iter()
        .map(|a| {
            a.as_str()
                .filter(|s| (1..=500).contains(&s.chars().count()) && !s.contains('\0'))
                .map(str::to_owned)
                .ok_or_else(|| erro("args_invalidos", format!("{onde}: argumento inválido {a}.")))
        })
        .collect()
}

/// Id do nó para onde uma seta vai (se existe, `destino_inexistente` confere depois).
fn seta(no: &Objeto, chave: &str, onde: &str) -> Resultado<Option<String>> {
    match no.get(chave) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(erro("formato_invalido", format!("{onde}.{chave}: id de um nó."))),
    }
}

fn params(v: Option<&Value>) -> Resultado<BTreeMap<String, Param>> {
    let Some(v) = v else { return Ok(BTreeMap::new()) };
    let o = v
        .as_object()
        .filter(|o| o.len() <= 20)
        .ok_or_else(|| erro("params_invalidos", "params: objeto com até 20 parâmetros."))?;
    let mut saida = BTreeMap::new();
    for (nome, p) in o {
        let onde = format!("params.{nome}");
        ident(Some(&Value::from(nome.as_str())), &onde)?;
        let p = objeto(Some(p), &[&["type", "from", "min", "max", "label"]], &onde)?;
        let de = p.get("from");
        let param = match p.get("type").and_then(Value::as_str) {
            Some("choice") if de.and_then(Value::as_str) == Some(REPOS_APROVADOS) => Param::Escolha(Opcoes::ReposAprovados),
            Some("choice") => Param::Escolha(Opcoes::Valores(opcoes(de, &format!("{onde}.from"))?)),
            Some("list") => Param::Lista {
                de: opcoes(de, &format!("{onde}.from"))?,
                max: inteiro(p.get("max"), &format!("{onde}.max"), 1, 20)? as usize,
            },
            Some("integer") => {
                let limite = |chave: &str, padrao: i64| match p.get(chave) {
                    None => Ok(padrao),
                    v => inteiro(v, &format!("{onde}.{chave}"), -LIMITE_NUMERO, LIMITE_NUMERO),
                };
                let (min, max) = (limite("min", 0)?, limite("max", LIMITE_NUMERO)?);
                if min > max {
                    return Err(erro("params_invalidos", format!("{onde}: min maior que max.")));
                }
                Param::Inteiro { min, max }
            }
            Some("boolean") => Param::Booleano,
            _ => {
                let detalhe = format!("{onde}.type: choice, list, integer ou boolean (sem texto livre).");
                return Err(erro("params_invalidos", detalhe));
            }
        };
        saida.insert(nome.clone(), param);
    }
    Ok(saida)
}

fn saidas(no: &Objeto, tipo: &str, onde: &str) -> Resultado<Option<BTreeMap<String, Saida>>> {
    let Some(v) = no.get("outputs") else { return Ok(None) };
    let o = v
        .as_object()
        .filter(|o| o.len() <= 10)
        .ok_or_else(|| erro("saidas_invalidas", format!("{onde}.outputs: objeto com até 10 saídas.")))?;
    let mut saida = BTreeMap::new();
    for (nome, decl) in o {
        let onde_s = format!("{onde}.outputs.{nome}");
        ident(Some(&Value::from(nome.as_str())), &onde_s)?;
        // `"integer"` e `{"type": "integer"}` dão no mesmo.
        let (tipo_s, de) = match decl {
            Value::String(t) => (Some(t.as_str()), None),
            _ if tipo == "run" => (decl.get("type").and_then(Value::as_str).filter(|_| decl.as_object().is_some_and(|d| d.len() == 1)), None),
            _ => (None, None),
        };
        if tipo == "run" {
            if nome != "exit_code" || tipo_s != Some("integer") {
                return Err(erro("saidas_invalidas", format!("{onde}: `run` só declara `exit_code: integer`.")));
            }
            saida.insert(nome.clone(), Saida::Inteiro);
            continue;
        }
        if !["agent", "agent_step", "code_agent"].contains(&tipo) {
            return Err(erro("saidas_invalidas", format!("{onde}: nó `{tipo}` não declara saídas.")));
        }
        let (tipo_s, de) = if tipo_s.is_some() {
            (tipo_s, de)
        } else {
            let d = objeto(Some(decl), &[&["type", "from"]], &onde_s)?;
            (d.get("type").and_then(Value::as_str), d.get("from"))
        };
        let s = match tipo_s {
            Some("choice") => Saida::Escolha(opcoes(de, &format!("{onde_s}.from"))?),
            Some("integer" | "boolean") if de.is_some() => {
                return Err(erro("saidas_invalidas", format!("{onde_s}: `from` só vale para choice.")));
            }
            Some("integer") => Saida::Inteiro,
            Some("boolean") => Saida::Booleano,
            _ => {
                let detalhe = format!("{onde_s}: tipo integer, boolean ou choice (sem texto livre).");
                return Err(erro("saidas_invalidas", detalhe));
            }
        };
        saida.insert(nome.clone(), s);
    }
    Ok(Some(saida))
}

/// Formato linear da seção 3 (`steps`) → nós encadeados terminando em `end`.
fn de_steps(v: Option<&Value>) -> Resultado<Vec<Value>> {
    let steps = v
        .and_then(Value::as_array)
        .filter(|s| (1..NOS_MAX).contains(&s.len()))
        .ok_or_else(|| erro("formato_invalido", format!("steps: lista de 1–{} passos.", NOS_MAX - 1)))?;
    let mut nos = Vec::with_capacity(steps.len() + 1);
    for (i, s) in steps.iter().enumerate() {
        let mut no = s.as_object().cloned().ok_or_else(|| erro("formato_invalido", format!("steps[{i}]: esperado um objeto.")))?;
        if no.contains_key("id") || no.contains_key("next") {
            let detalhe = format!("steps[{i}]: em `steps` não há id/next; use `nodes` para desviar.");
            return Err(erro("formato_invalido", detalhe));
        }
        no.insert("id".into(), format!("step_{}", i + 1).into());
        no.insert("next".into(), if i + 1 < steps.len() { format!("step_{}", i + 2) } else { "end".into() }.into());
        nos.push(Value::Object(no));
    }
    nos.push(serde_json::json!({ "id": "end", "end": true }));
    Ok(nos)
}

// ---------- nós ----------

fn passo_remoto(v: &Value, onde: &str) -> Resultado<PassoRemoto> {
    let invalido = |campo: &str, detalhe: &str| erro("agent_step_invalido", format!("{onde}.agent_step{campo}{detalhe}"));
    let a = objeto(
        Some(v),
        &[&["agent", "workflow", "version", "expect_sha256", "params", "timeout"]],
        &format!("{onde}.agent_step"),
    )?;
    let texto = |chave: &str, padrao: &Regex| a.get(chave).and_then(Value::as_str).filter(|s| padrao.is_match(s)).map(str::to_owned);
    let agent = texto("agent", &AGENTE).ok_or_else(|| invalido(".agent", ": nome de agente da sala."))?;
    let workflow = texto("workflow", &NOME).ok_or_else(|| invalido(".workflow", ": nome do fluxo remoto."))?;
    let version = inteiro(a.get("version"), &format!("{onde}.agent_step.version"), 1, 1_000_000)?;
    let expect_sha256 =
        texto("expect_sha256", &SHA).ok_or_else(|| invalido(".expect_sha256", ": hash (64 hex) do fluxo remoto aprovado."))?;
    let timeout = a.get("timeout").ok_or_else(|| invalido(".timeout", " é obrigatório."))?;
    let timeout = duracao(timeout, &format!("{onde}.agent_step.timeout"))?;
    let params = match a.get("params") {
        None => Map::new(),
        Some(Value::Object(p)) if p.len() <= 20 => p.clone(),
        Some(_) => return Err(invalido(".params", ": objeto com até 20 campos.")),
    };
    for (k, v) in &params {
        ident(Some(&Value::from(k.as_str())), &format!("{onde}.agent_step.params.{k}"))?;
        if !(v.is_string() || v.is_i64() || v.is_u64() || v.is_boolean()) {
            return Err(invalido(&format!(".params.{k}"), ": texto, inteiro ou booleano."));
        }
    }
    Ok(PassoRemoto { agent, workflow, version, expect_sha256, params, timeout })
}

fn passo_de_codigo(v: &Value, onde: &str) -> Resultado<PassoDeCodigo> {
    const CONTEXTO_MAX: usize = 10;
    let onde = format!("{onde}.code_agent");
    let c = objeto(Some(v), &[&["profile", "access", "prompt", "context"]], &onde)?;
    let profile = c.get("profile").and_then(Value::as_str).filter(|p| NOME.is_match(p)).ok_or_else(|| {
        erro("perfil_invalido", format!("{onde}.profile: nome de um perfil da máquina de quem executa (minúsculas, números e hífen)."))
    })?;
    let escreve = match c.get("access").and_then(Value::as_str) {
        Some("read") => false,
        Some("write") => true,
        _ => return Err(erro("acesso_invalido", format!("{onde}.access: `read` ou `write`."))),
    };
    let mut context = Vec::new();
    let invalido = || erro("contexto_invalido", format!("{onde}.context: lista de até {CONTEXTO_MAX}, sem repetir, com `task`, `diff` ou ids de nós."));
    if let Some(lista) = c.get("context") {
        for item in lista.as_array().filter(|l| l.len() <= CONTEXTO_MAX).ok_or_else(invalido)? {
            let fonte = match item.as_str().ok_or_else(invalido)? {
                "task" => Fonte::Tarefa,
                "diff" => Fonte::Diff,
                id => Fonte::No(id.to_owned()),
            };
            if context.contains(&fonte) {
                return Err(invalido());
            }
            context.push(fonte);
        }
    }
    Ok(PassoDeCodigo { profile: profile.to_owned(), escreve, prompt: molde(c.get("prompt"), &format!("{onde}.prompt"))?, context })
}

fn tipo_do_no(nome: &str, no: &Objeto, params: &BTreeMap<String, Param>, onde: &str) -> Resultado<Tipo> {
    let valor = no.get(nome);
    let marcado = |t: Tipo| {
        if valor == Some(&Value::Bool(true)) {
            Ok(t)
        } else {
            Err(erro("formato_invalido", format!("{onde}: use `{nome}: true`.")))
        }
    };
    let laco = || match (seta(no, "body", onde)?, seta(no, "after", onde)?) {
        (Some(body), Some(after)) => Ok((body, after)),
        _ => Err(erro("laco_invalido", format!("{onde}: laço precisa de `body` e `after`."))),
    };
    let git_ref = || no.get("ref").map(|r| molde(Some(r), &format!("{onde}.ref"))).transpose();
    Ok(match nome {
        "clone" => Tipo::Clone { repo: molde(valor, &format!("{onde}.clone"))?, git_ref: git_ref()? },
        "worktree" => Tipo::Worktree { repo: molde(valor, &format!("{onde}.worktree"))?, git_ref: git_ref()? },
        "run" => Tipo::Run(args(valor, &format!("{onde}.run"))?),
        "serve" => {
            let s = objeto(valor, &[&["command", "port"]], &format!("{onde}.serve"))?;
            Tipo::Serve {
                command: args(s.get("command"), &format!("{onde}.serve.command"))?,
                port: inteiro(s.get("port"), &format!("{onde}.serve.port"), 1024, 65_535)?,
            }
        }
        "agent" => Tipo::Agent(molde(valor, &format!("{onde}.agent"))?),
        "agent_step" => Tipo::AgentStep(passo_remoto(valor.unwrap_or(&Value::Null), onde)?),
        "code_agent" => Tipo::CodeAgent(passo_de_codigo(valor.unwrap_or(&Value::Null), onde)?),
        "push_branch" => {
            let p = objeto(valor, &[&["message"]], &format!("{onde}.push_branch"))?;
            Tipo::PushBranch(molde(p.get("message"), &format!("{onde}.push_branch.message"))?)
        }
        "if" => {
            let cond = Condicao::analisar(valor.unwrap_or(&Value::Null))?;
            match (seta(no, "then", onde)?, seta(no, "else", onde)?) {
                (Some(then), Some(senao)) => Tipo::If { cond, then, senao },
                _ => return Err(erro("ramo_faltando", format!("{onde}: `if` precisa de `then` e `else`."))),
            }
        }
        "switch" => {
            let sobre = valor.and_then(Value::as_str).filter(|s| REF_DE_SAIDA.is_match(s)).ok_or_else(|| {
                erro("switch_invalido", format!("{onde}.switch: referência `no.saida` a uma saída choice."))
            })?;
            let casos = no.get("cases").and_then(Value::as_object).filter(|c| !c.is_empty());
            let (Some(casos), Some(default)) = (casos, seta(no, "default", onde)?) else {
                return Err(erro("switch_invalido", format!("{onde}: `switch` precisa de `cases` e `default`.")));
            };
            let mut cases = BTreeMap::new();
            for k in casos.keys() {
                if !VALOR.is_match(k) {
                    return Err(erro("switch_invalido", format!("{onde}.cases: opção {k:?} inválida.")));
                }
                if let Some(destino) = seta(casos, k, &format!("{onde}.cases"))? {
                    cases.insert(k.clone(), destino);
                }
            }
            Tipo::Switch { sobre: sobre.to_owned(), cases, default }
        }
        "for_each" => {
            let f = objeto(valor, &[&["item", "in", "max"]], &format!("{onde}.for_each"))?;
            let item = ident(f.get("item"), &format!("{onde}.for_each.item"))?;
            let max = inteiro(f.get("max"), &format!("{onde}.for_each.max"), 1, FOR_EACH_MAX)? as usize;
            let lista = f.get("in").and_then(Value::as_str).and_then(|r| r.strip_prefix("params."));
            let Some((lista, Param::Lista { max: tamanho, .. })) = lista.and_then(|l| Some((l, params.get(l)?))) else {
                let detalhe = format!("{onde}.for_each.in: `params.<lista>` declarado como list.");
                return Err(erro("for_each_invalido", detalhe));
            };
            if *tamanho > max {
                let detalhe = format!("{onde}: a lista pode ter {tamanho} itens, mais que o max do laço ({max}).");
                return Err(erro("for_each_invalido", detalhe));
            }
            let (body, after) = laco()?;
            Tipo::ForEach { item, lista: lista.to_owned(), max, body, after }
        }
        "repeat_until" => {
            let r = objeto(valor, &[&["until", "max"]], &format!("{onde}.repeat_until"))?;
            let max = inteiro(r.get("max"), &format!("{onde}.repeat_until.max"), 1, REPEAT_MAX)?;
            let until = Condicao::analisar(r.get("until").unwrap_or(&Value::Null))?;
            let (body, after) = laco()?;
            Tipo::RepeatUntil { until, max, body, after }
        }
        "approval" => marcado(Tipo::Approval)?,
        "fail" => Tipo::Fail(molde(valor, &format!("{onde}.fail"))?),
        _ => marcado(Tipo::End)?,
    })
}

/// O tipo do nó, que é a única chave de tipo dele, e só com as chaves que esse tipo aceita.
fn qual_tipo(nid: &str, o: &Objeto) -> Resultado<&'static str> {
    let tipos: Vec<_> = TIPOS.iter().filter(|(t, _)| o.contains_key(*t)).collect();
    let [(nome, proprias)] = tipos[..] else {
        let dica = o.keys().find_map(|k| em_ingles(k).map(|en| format!(" Chave em português: `{k}` → `{en}`."))).unwrap_or_default();
        let todos: Vec<&str> = TIPOS.iter().map(|(t, _)| *t).collect();
        let detalhe = format!("Nó `{nid}`: precisa de exatamente um tipo ({}).{dica}", todos.join(", "));
        return Err(erro("tipo_no_invalido", detalhe));
    };
    chaves(o, &[&[nome], &CHAVES_COMUNS, proprias], &format!("nó {nid}"))?;
    Ok(nome)
}

fn no(nid: &str, nome: &str, o: &Objeto, params: &BTreeMap<String, Param>) -> Resultado<No> {
    let onde = format!("nó {nid}");
    let outputs = saidas(o, nome, &onde)?;
    let timeout = o.get("timeout").map(|t| duracao(t, &format!("{onde}.timeout"))).transpose()?;
    let retry = match o.get("retry") {
        None => None,
        Some(_) if !["run", "agent", "agent_step", "code_agent"].contains(&nome) => {
            return Err(erro("retry_invalido", format!("{onde}: retry só em run, agent, agent_step e code_agent.")));
        }
        r => {
            let r = objeto(r, &[&["times", "when"]], &format!("{onde}.retry"))?;
            Some(Retry {
                times: inteiro(r.get("times"), &format!("{onde}.retry.times"), 1, RETRY_MAX)?,
                when: r.get("when").map(Condicao::analisar).transpose()?,
            })
        }
    };
    if o.contains_key("on_timeout") && nome != "agent_step" {
        return Err(erro("formato_invalido", format!("{onde}: on_timeout só existe em agent_step.")));
    }
    Ok(No {
        tipo: tipo_do_no(nome, o, params, &onde)?,
        label: o.get("label").and_then(Value::as_str).filter(|l| !l.is_empty()).map(str::to_owned),
        next: seta(o, "next", &onde)?,
        outputs,
        retry,
        timeout,
        on_timeout: seta(o, "on_timeout", &onde)?,
    })
}

// ---------- o fluxo ----------

/// Valida o fluxo inteiro.
pub fn validar(doc: &Value) -> Resultado<Fluxo> {
    let topo = doc.as_object().ok_or_else(|| erro("formato_invalido", "O fluxo deve ser um objeto JSON."))?;
    tipos_json(doc, "fluxo")?;
    if doc.to_string().len() > TAM_MAX {
        return Err(erro("fluxo_grande", format!("Fluxo grande demais (máx. {} KB).", TAM_MAX / 1024)));
    }
    objeto(Some(doc), &[&CHAVES_TOPO], "fluxo")?;
    let nome = topo
        .get("name")
        .and_then(Value::as_str)
        .filter(|n| NOME.is_match(n))
        .ok_or_else(|| erro("nome_invalido", "name: minúsculas, números e hífen (até 48), começando com letra."))?;
    let versao = inteiro(topo.get("version"), "version", 1, 1_000_000)?;
    if let Some(d) = topo.get("description") {
        molde(Some(d), "description")?;
    }
    let params = params(topo.get("params"))?;
    let ambiente = ambiente(topo.get("environment"))?;
    let limites = limites(topo.get("limits"))?;
    if topo.contains_key("nodes") && topo.contains_key("steps") {
        return Err(erro("formato_invalido", "Use `nodes` ou `steps`, não os dois."));
    }
    if topo.get("layout").is_some_and(|l| !l.is_object()) {
        return Err(erro("formato_invalido", "layout: objeto id -> [x, y]."));
    }
    let lista = match topo.get("nodes") {
        None => de_steps(topo.get("steps"))?,
        Some(Value::Array(n)) if (1..=NOS_MAX).contains(&n.len()) => n.clone(),
        Some(_) => return Err(erro("formato_invalido", format!("nodes: lista de 1–{NOS_MAX} nós."))),
    };

    let mut crus: Vec<(String, &str, &Objeto)> = Vec::with_capacity(lista.len());
    for (i, n) in lista.iter().enumerate() {
        let o = n.as_object().ok_or_else(|| erro("formato_invalido", format!("nodes[{i}]: esperado um objeto.")))?;
        let nid = ident(o.get("id"), &format!("nodes[{i}].id"))?;
        if crus.iter().any(|(outro, ..)| *outro == nid) {
            return Err(erro("id_repetido", format!("Nó `{nid}` aparece duas vezes.")));
        }
        if nid == "params" {
            return Err(erro("id_invalido", "`params` é reservado."));
        }
        let tipo = qual_tipo(&nid, o)?;
        crus.push((nid, tipo, o));
    }
    let nos = crus.iter().map(|(nid, tipo, o)| Ok((nid.clone(), no(nid, tipo, o, &params)?))).collect::<Resultado<BTreeMap<String, No>>>()?;
    let inicio = crus[0].0.clone();

    let grafo = Grafo { nos: &nos, params: &params };
    grafo.sem_ciclo()?; // antes das regiões: um ciclo dá o erro mais claro
    let regioes = grafo.regioes(&inicio)?;
    grafo.termina(&regioes)?;
    grafo.referencias(&regioes)?;
    let pior_caso = grafo.pior_caso(&inicio, &mut HashMap::new());
    if pior_caso > limites.max_steps {
        let detalhe = format!("No pior caso o fluxo roda {pior_caso} passos, acima do limite ({}).", limites.max_steps);
        return Err(erro("pior_caso_alto", detalhe));
    }
    Ok(Fluxo { doc: sem_layout(doc), sha256: sha256_de(doc), nome: nome.to_owned(), versao, params, ambiente, limites, nos, inicio, pior_caso })
}

fn ambiente(v: Option<&Value>) -> Resultado<Ambiente> {
    let a = objeto(v, &[&["image", "network", "timeout"]], "environment")?;
    let image = a
        .get("image")
        .and_then(Value::as_str)
        .filter(|i| IMAGEM.is_match(i))
        .ok_or_else(|| erro("ambiente_invalido", "environment.image é obrigatório (todo fluxo roda num container)."))?;
    let hosts = |l: &Vec<Value>| l.iter().map(|h| h.as_str().filter(|h| HOST.is_match(h)).map(str::to_owned)).collect::<Option<Vec<_>>>();
    let network = match a.get("network") {
        None => Vec::new(),
        Some(r) => r
            .as_array()
            .filter(|l| l.len() <= 20)
            .and_then(hosts)
            .ok_or_else(|| erro("ambiente_invalido", "environment.network: lista de até 20 hosts."))?,
    };
    let timeout = a.get("timeout").map(|t| duracao(t, "environment.timeout")).transpose()?;
    Ok(Ambiente { image: image.to_owned(), network, timeout })
}

fn limites(v: Option<&Value>) -> Resultado<Limites> {
    let Some(v) = v else { return Ok(Limites { max_steps: PASSOS_TETO, timeout: None }) };
    let l = objeto(Some(v), &[&["max_steps", "timeout"]], "limits")?;
    Ok(Limites {
        max_steps: l.get("max_steps").map_or(Ok(PASSOS_TETO), |m| inteiro(Some(m), "limits.max_steps", 1, PASSOS_TETO))?,
        timeout: l.get("timeout").map(|t| duracao(t, "limits.timeout")).transpose()?,
    })
}

/// Laço dono de cada nó (`None` = nível de cima).
type Regioes<'a> = HashMap<&'a str, Option<&'a str>>;

struct Grafo<'a> {
    nos: &'a BTreeMap<String, No>,
    params: &'a BTreeMap<String, Param>,
}

impl<'a> Grafo<'a> {
    /// Setas explícitas formam um DAG: repetir, só por nó de laço (que tem max).
    fn sem_ciclo(&self) -> Resultado<()> {
        let mut prontos = BTreeSet::new();
        self.nos.keys().try_for_each(|nid| self.visitar(nid, &mut Vec::new(), &mut prontos))
    }

    fn visitar(&self, nid: &'a str, caminho: &mut Vec<&'a str>, prontos: &mut BTreeSet<&'a str>) -> Resultado<()> {
        if prontos.contains(nid) {
            return Ok(());
        }
        caminho.push(nid);
        let no = &self.nos[nid];
        for d in no.destinos().into_iter().chain(no.tipo.corpo()) {
            if !self.nos.contains_key(d) {
                return Err(erro("destino_inexistente", format!("Seta de `{nid}` aponta para `{d}`, que não existe.")));
            }
            if caminho.contains(&d) {
                let volta = caminho.iter().chain([&d]).copied().collect::<Vec<_>>().join(" → ");
                return Err(erro("ciclo_sem_laco", format!("Ciclo sem nó de laço: {volta}. Use for_each/repeat_until.")));
            }
            self.visitar(d, caminho, prontos)?;
        }
        caminho.pop();
        prontos.insert(nid);
        Ok(())
    }

    /// Cada nó pertence a uma região: o nível de cima ou o corpo de um laço. Um nó em duas regiões é recusado.
    fn regioes(&self, inicio: &'a str) -> Resultado<Regioes<'a>> {
        let mut regioes: Regioes = HashMap::new();
        let mut fila: Vec<(&str, Option<&str>)> = vec![(inicio, None)];
        while let Some((nid, dono)) = fila.pop() {
            if let Some(outra) = regioes.get(nid) {
                if *outra != dono {
                    return Err(erro("no_compartilhado", format!("Nó `{nid}` está dentro e fora de um laço; duplique o nó.")));
                }
                continue;
            }
            regioes.insert(nid, dono);
            let no = &self.nos[nid];
            fila.extend(no.destinos().into_iter().map(|d| (d, dono)));
            fila.extend(no.tipo.corpo().map(|c| (c, Some(nid))));
        }
        let soltos: Vec<&str> = self.nos.keys().map(String::as_str).filter(|n| !regioes.contains_key(n)).collect();
        if !soltos.is_empty() {
            return Err(erro("no_inalcancavel", format!("Nó(s) que nenhum caminho alcança: {}.", soltos.join(", "))));
        }
        for (nid, no) in self.nos {
            if no.tipo.corpo().is_some_and(|c| regioes[c] != Some(nid.as_str())) {
                return Err(erro("no_compartilhado", format!("O corpo do laço `{nid}` também é usado fora dele.")));
            }
        }
        Ok(regioes)
    }

    /// No nível de cima, todo caminho acaba em `end` ou `fail`; laço dentro de laço tem limite.
    fn termina(&self, regioes: &Regioes) -> Resultado<()> {
        for (nid, no) in self.nos {
            let sozinho = matches!(
                no.tipo,
                Tipo::End | Tipo::Fail(_) | Tipo::If { .. } | Tipo::Switch { .. } | Tipo::ForEach { .. } | Tipo::RepeatUntil { .. }
            );
            if !sozinho && no.next.is_none() && regioes[nid.as_str()].is_none() {
                let detalhe = format!("Nó `{nid}` não tem `next`: todo caminho termina em `end` ou `fail`.");
                return Err(erro("caminho_sem_fim", detalhe));
            }
        }
        if self.nos.keys().any(|n| self.lacos_acima(n, regioes).len() > ANINHAMENTO_MAX) {
            return Err(erro("laco_aninhado", format!("No máximo {ANINHAMENTO_MAX} níveis de laço aninhado.")));
        }
        Ok(())
    }

    fn lacos_acima<'r>(&self, nid: &str, regioes: &'r Regioes<'a>) -> Vec<&'r str> {
        std::iter::successors(regioes[nid], |laco| regioes[laco]).collect()
    }

    /// Moldes `{x}` e refs de condição apontam para coisas declaradas e visíveis naquele ponto.
    fn referencias(&self, regioes: &Regioes) -> Resultado<()> {
        for (nid, no) in self.nos {
            let lacos = self.lacos_acima(nid, regioes);
            let itens: BTreeSet<&str> = lacos
                .iter()
                .filter_map(|l| if let Tipo::ForEach { item, .. } = &self.nos[*l].tipo { Some(item.as_str()) } else { None })
                .collect();
            let do_tipo = match &no.tipo {
                Tipo::If { cond, .. } => Some(cond),
                Tipo::RepeatUntil { until, .. } => Some(until),
                _ => None,
            };
            for cond in do_tipo.into_iter().chain(no.retry.as_ref().and_then(|r| r.when.as_ref())) {
                for r in cond.refs() {
                    self.referencia(nid, no, r, &itens, &lacos)?;
                }
            }
            if let Tipo::Switch { sobre, cases, .. } = &no.tipo {
                let Some(Saida::Escolha(opcoes)) = self.saida(sobre) else {
                    return Err(erro("switch_invalido", format!("Nó `{nid}`: `{sobre}` não é uma saída choice declarada.")));
                };
                let sobra: Vec<&str> = cases.keys().filter(|c| !opcoes.contains(c)).map(String::as_str).collect();
                if !sobra.is_empty() {
                    return Err(erro("switch_invalido", format!("Nó `{nid}`: caso(s) fora das opções: {}.", sobra.join(", "))));
                }
            }
            if let Tipo::CodeAgent(passo) = &no.tipo {
                self.contexto_de_codigo(nid, passo)?;
            }
            let sobe = matches!(no.tipo, Tipo::PushBranch(_));
            if sobe && !self.nos.values().any(|n| matches!(&n.tipo, Tipo::CodeAgent(p) if p.escreve)) {
                let detalhe = format!("Nó `{nid}`: `push_branch` precisa de um `code_agent` com `access: write` no fluxo.");
                return Err(erro("nada_para_subir", detalhe));
            }
            let declarado = |m: &str| self.params.contains_key(m) || itens.contains(m);
            if sobe && declarado(TITULO_DA_TAREFA) {
                return Err(erro("params_invalidos", format!("`{TITULO_DA_TAREFA}` é reservado em fluxo com `push_branch`.")));
            }
            let falta: Vec<&str> =
                moldes(&no.tipo).into_iter().filter(|m| !declarado(m) && !(sobe && *m == TITULO_DA_TAREFA)).collect();
            if !falta.is_empty() {
                let detalhe = format!("Nó `{nid}`: {{{}}} não é parâmetro nem item de laço.", falta.join(", "));
                return Err(erro("molde_inexistente", detalhe));
            }
        }
        Ok(())
    }

    /// Há um `worktree` para ler, e cada item do contexto é um só e produz texto.
    fn contexto_de_codigo(&self, nid: &str, passo: &PassoDeCodigo) -> Resultado<()> {
        if !self.nos.values().any(|n| matches!(n.tipo, Tipo::Worktree { .. })) {
            return Err(erro("worktree_faltando", format!("Nó `{nid}`: `code_agent` precisa de um nó `worktree` no fluxo.")));
        }
        for fonte in &passo.context {
            let nome = fonte.nome();
            let detalhe = match (fonte, self.nos.get(nome).map(|n| &n.tipo)) {
                (Fonte::No(_), Some(Tipo::CodeAgent(_) | Tipo::Run(_))) | (Fonte::Tarefa | Fonte::Diff, None) => continue,
                (Fonte::No(_), None) => format!("`{nome}` não existe."),
                (Fonte::No(_), Some(_)) => format!("`{nome}` não é um `code_agent` nem um `run`."),
                (_, Some(_)) => format!("`{nome}` é reservado no contexto; dê outro id ao nó `{nome}`."),
            };
            return Err(erro("contexto_invalido", format!("Nó `{nid}`, context: {detalhe}")));
        }
        Ok(())
    }

    fn saida(&self, referencia: &str) -> Option<&Saida> {
        let (no, saida) = referencia.split_once('.')?;
        self.nos.get(no)?.outputs.as_ref()?.get(saida)
    }

    fn referencia(&self, nid: &str, no: &No, r: &str, itens: &BTreeSet<&str>, lacos: &[&str]) -> Resultado<()> {
        let inexistente = |detalhe: String| Err(erro("referencia_inexistente", format!("Nó `{nid}`: {detalhe}")));
        let Some((base, campo)) = r.split_once('.') else {
            return if itens.contains(r) { Ok(()) } else { inexistente(format!("`{r}` não é item de laço visível aqui.")) };
        };
        if base == "params" {
            return if self.params.contains_key(campo) { Ok(()) } else { inexistente(format!("parâmetro `{campo}` não declarado.")) };
        }
        if campo == "index" && self.nos.get(base).is_some_and(|n| n.tipo.corpo().is_some()) {
            // O `until` de um laço enxerga o próprio índice.
            let proprio = base == nid && matches!(no.tipo, Tipo::RepeatUntil { .. });
            return if proprio || lacos.contains(&base) {
                Ok(())
            } else {
                inexistente(format!("`{r}` só vale dentro do laço `{base}`."))
            };
        }
        if self.saida(r).is_some() { Ok(()) } else { inexistente(format!("`{r}` não é uma saída declarada.")) }
    }

    /// Maior número de passos possível: caminho mais longo no DAG, com laço = max × corpo.
    fn pior_caso(&self, nid: &'a str, memo: &mut HashMap<&'a str, i64>) -> i64 {
        if let Some(n) = memo.get(nid) {
            return *n;
        }
        let no = &self.nos[nid];
        let (proprio, seguintes) = match &no.tipo {
            Tipo::ForEach { max, body, after, .. } => (1 + *max as i64 * self.pior_caso(body, memo), vec![after.as_str()]),
            Tipo::RepeatUntil { max, body, after, .. } => (1 + max * self.pior_caso(body, memo), vec![after.as_str()]),
            _ => (1 + no.retry.as_ref().map_or(0, |r| r.times), no.destinos()),
        };
        let total = proprio + seguintes.into_iter().map(|d| self.pior_caso(d, memo)).max().unwrap_or(0);
        memo.insert(nid, total);
        total
    }
}

/// Moldes `{x}` usados no nó, sem repetir e em ordem.
fn moldes(tipo: &Tipo) -> BTreeSet<&str> {
    let textos: Vec<&str> = match tipo {
        Tipo::Clone { repo, git_ref } | Tipo::Worktree { repo, git_ref } => [Some(repo), git_ref.as_ref()].into_iter().flatten().map(String::as_str).collect(),
        Tipo::Run(args) | Tipo::Serve { command: args, .. } => args.iter().map(String::as_str).collect(),
        Tipo::Agent(t) | Tipo::Fail(t) | Tipo::PushBranch(t) | Tipo::CodeAgent(PassoDeCodigo { prompt: t, .. }) => vec![t],
        Tipo::AgentStep(p) => p.params.values().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    textos.into_iter().flat_map(|t| MOLDE.captures_iter(t).filter_map(|m| m.get(1)).map(|m| m.as_str())).collect()
}
