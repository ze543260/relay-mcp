//! Dublês e fluxos dos testes: sandbox sem Docker, agente sem modelo, pares sem relay.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io;
use std::path::Path;
use std::rc::Rc;
use std::time::Duration;

use relay_fluxos::{validar, Fluxo, PassoRemoto, Saida};
use serde_json::{json, Map, Value};

use super::agente::Agente;
use super::loja::Loja;
use super::maquina::Meios;
use super::pares::Pares;
use super::sandbox::Sandbox;
use super::{recusa, Recusa};

/// Anota o que fez, em ordem. Cada comando é a última palavra dele, e sai com zero se não houver outro código na fila.
#[derive(Clone, Default)]
pub struct SandboxFalso {
    pub feito: Rc<RefCell<Vec<String>>>,
    codigos: Rc<RefCell<HashMap<&'static str, VecDeque<i32>>>>,
    pub nao_sobe: bool,
}

impl SandboxFalso {
    pub fn com(codigos: &[(&'static str, &[i32])]) -> Self {
        let codigos = codigos.iter().map(|(palavra, fila)| (*palavra, fila.iter().copied().collect())).collect();
        Self { codigos: Rc::new(RefCell::new(codigos)), ..Self::default() }
    }

    fn anotar(&self, o_que: impl Into<String>) {
        self.feito.borrow_mut().push(o_que.into());
    }
}

impl Sandbox for SandboxFalso {
    async fn iniciar(&mut self, imagem: &str, _rede: &[String], pasta: &Path) -> io::Result<()> {
        assert!(pasta.is_dir());
        if self.nao_sobe {
            return Err(io::Error::other("docker não subiu o container: sem espaço"));
        }
        self.anotar(format!("sobe {imagem}"));
        Ok(())
    }

    async fn rodar(&mut self, args: &[String], _prazo: Duration) -> io::Result<(i32, String)> {
        let palavra = args.last().unwrap();
        self.anotar(palavra);
        let codigo = self.codigos.borrow_mut().get_mut(palavra.as_str()).and_then(VecDeque::pop_front).unwrap_or(0);
        Ok((codigo, format!("saída de {palavra}")))
    }

    async fn fundo(&mut self, args: &[String]) -> io::Result<()> {
        self.anotar(format!("fundo {}", args.last().unwrap()));
        Ok(())
    }

    async fn parar(&mut self) {
        self.anotar("para");
    }
}

/// Responde sempre as mesmas saídas, com o relatório "tudo certo".
pub struct AgenteFalso(pub Value);

impl Agente for AgenteFalso {
    async fn perguntar(&self, prompt: &str, _saidas: &BTreeMap<String, Saida>, contexto: &str)
        -> Result<(Map<String, Value>, String), Recusa> {
        Ok((self.0.as_object().unwrap().clone(), format!("tudo certo\n\n{prompt}\n\n{contexto}")))
    }
}

/// `None`: o par não respondeu no prazo.
pub struct ParesFalsos(pub Option<Value>);

impl Pares for ParesFalsos {
    async fn pedir(&self, _sala: &str, passo: &PassoRemoto, _params: Map<String, Value>, _cadeia: &[String], _prazo: Duration)
        -> Result<Option<Map<String, Value>>, Recusa> {
        match &self.0 {
            Some(Value::Object(saidas)) => Ok(Some(saidas.clone())),
            Some(motivo) => Err(recusa(format!("pedido recusado: {} ({motivo})", passo.agent))),
            None => Ok(None),
        }
    }
}

pub type MeiosFalsos = Meios<SandboxFalso, AgenteFalso, ParesFalsos, fn(&str) -> std::future::Ready<bool>>;

/// Agente que aprova, par que não responde e dono que diz não.
pub fn meios(sandbox: &SandboxFalso) -> MeiosFalsos {
    Meios {
        sandbox: sandbox.clone(),
        agente: AgenteFalso(json!({ "verdict": "approved" })),
        pares: ParesFalsos(None),
        dono: |_| std::future::ready(false),
    }
}

pub fn loja() -> (tempfile::TempDir, Loja) {
    let pasta = tempfile::tempdir().unwrap();
    let loja = Loja::em(pasta.path().join("loja")).unwrap();
    (pasta, loja)
}

/// Guarda na loja e abre de lá, como o `baixar`.
pub fn guardado(loja: &Loja, doc: &Value) -> Fluxo {
    let fluxo = validar(doc).unwrap();
    loja.abrir(&loja.guardar(&relay_fluxos::canonico(&fluxo.doc), doc.get("layout")).unwrap()).unwrap()
}

/// O fluxo com clone, laço, retry, passo de agente e ramo de falha.
pub fn completo() -> Value {
    json!({
        "name": "test-pr", "version": 4, "environment": { "image": "node:22-bookworm" },
        "params": {
            "repo": { "type": "choice", "from": "approved_repos" },
            "pr": { "type": "integer", "min": 1 },
            "browsers": { "type": "list", "from": ["chromium", "firefox"], "max": 2 },
        },
        "limits": { "max_steps": 40, "timeout": "20m" },
        "nodes": [
            { "id": "clone", "clone": "{repo}", "ref": "pull/{pr}/head", "next": "install" },
            { "id": "install", "run": ["npm", "ci"], "outputs": { "exit_code": "integer" }, "next": "install_ok" },
            { "id": "install_ok", "if": "install.exit_code == 0", "then": "per_browser", "else": "failed" },
            { "id": "per_browser", "for_each": { "item": "browser", "in": "params.browsers", "max": 2 }, "body": "e2e",
              "after": "summary" },
            { "id": "e2e", "run": ["npx", "playwright", "test", "--project", "{browser}"],
              "retry": { "times": 2, "when": "e2e.exit_code != 0" }, "outputs": { "exit_code": "integer" } },
            { "id": "summary", "agent": "Resuma os testes.",
              "outputs": { "verdict": { "type": "choice", "from": ["approved", "changes", "blocked"] } }, "next": "done" },
            { "id": "failed", "fail": "npm ci failed" },
            { "id": "done", "end": true },
        ],
        "layout": { "clone": [0, 0], "install": [0, 120] },
    })
}

pub fn sem_clone() -> Value {
    let mut doc = completo();
    doc["nodes"].as_array_mut().unwrap().remove(0);
    doc["params"].as_object_mut().unwrap().remove("repo");
    doc
}
