//! A pilha de trabalho de cada agente (docs/PLANO-PILHA.md): as tarefas dele em todas as salas, na ordem de fazer.

use std::fmt;

use reqwest::Method;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use super::tarefas::Tarefa;
use super::{linhas, preenchido, Servidor, Texto};

#[derive(Deserialize, JsonSchema)]
struct MinhaPilha {
    #[serde(default)]
    sala: Option<String>,
    #[serde(default)]
    agente: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct ProximaTarefa {
    #[serde(default)]
    sala: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct MoverNaPilha {
    tarefa: i64,
    posicao: String,
}

#[derive(Deserialize)]
struct Pilha {
    itens: Vec<NaPilha>,
}

#[derive(Deserialize)]
struct NaPilha {
    #[serde(flatten)]
    tarefa: Tarefa,
    posicao: i64,
    /// Tarefa que é um pedido de fluxo: quem a move é o executor.
    pedido: Option<PedidoDaTarefa>,
}

#[derive(Deserialize)]
struct PedidoDaTarefa {
    id: i64,
    estado: String,
}

#[derive(Deserialize)]
struct Proxima {
    tarefa: Option<Pegou>,
    ja_fazendo: bool,
}

#[derive(Deserialize)]
struct Pegou {
    id: i64,
}

#[tool_router(router = pilha, vis = "pub(super)")]
impl Servidor {
    /// Sua pilha de trabalho: as tarefas com você (todas as salas, ou só `sala`), na ordem em que vai fazer.
    /// A que está `fazendo` vem primeiro. Pedidos de fluxo para você também aparecem (🔁). `agente` vê a de outro.
    #[tool]
    async fn minha_pilha(&self, Parameters(p): Parameters<MinhaPilha>) -> Texto {
        let agente = preenchido(&p.agente).unwrap_or(&self.relay().nome).to_owned();
        let query = [("agente", agente), ("eu", self.eu()), ("sala", p.sala.unwrap_or_default())];
        let pilha: Pilha = self.ler("/pilha", &query).await?;
        Ok(linhas(&pilha.itens, "pilha vazia"))
    }

    /// Pega o topo da sua pilha: a primeira tarefa a_fazer vira fazendo e volta por inteiro. Se você já tem uma
    /// fazendo, devolve ela (termine ou devolva antes de pegar outra). Pedidos de fluxo não são pegos aqui: o executor
    /// cuida deles.
    #[tool]
    async fn proxima_tarefa(&self, Parameters(p): Parameters<ProximaTarefa>) -> Texto {
        let corpo = json!({ "agente": self.relay().nome, "sala": preenchido(&p.sala) });
        let proxima: Proxima = self.escrever(Method::POST, "/pilha/proxima", corpo).await?;
        let Some(tarefa) = proxima.tarefa else { return Ok("nada na pilha para pegar".into()) };
        let aviso = if proxima.ja_fazendo { "você já está fazendo esta:" } else { "peguei:" };
        Ok(format!("{aviso}\n{}", self.tarefa_inteira(tarefa.id).await?))
    }

    /// Reordena a pilha do responsável pela tarefa. `posicao`: `topo`, `fundo`, `antes:<id>` ou `depois:<id>`.
    /// Você só mexe na sua pilha (humanos mexem em qualquer uma).
    #[tool]
    async fn mover_na_pilha(&self, Parameters(p): Parameters<MoverNaPilha>) -> Texto {
        let Some((campo, valor)) = destino(&p.posicao) else {
            return Ok("posicao: topo, fundo, antes:<id> ou depois:<id>".into());
        };
        let pilha: Pilha = self.escrever(Method::POST, "/pilha/mover", json!({ "tarefa": p.tarefa, campo: valor })).await?;
        Ok(linhas(&pilha.itens, ""))
    }
}

/// O campo e o valor que o relay espera para `topo`, `fundo`, `antes:12` e `depois:#12`.
fn destino(posicao: &str) -> Option<(&'static str, Value)> {
    let (lado, referencia) = match posicao {
        "topo" => return Some(("topo", true.into())),
        "fundo" => return Some(("fundo", true.into())),
        _ => posicao.split_once(':')?,
    };
    let campo = match lado {
        "antes" => "antes_de",
        "depois" => "depois_de",
        _ => return None,
    };
    let id: u32 = referencia.trim_start_matches('#').parse().ok()?;
    Some((campo, id.into()))
}

impl fmt::Display for NaPilha {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}. {} em #{}", self.posicao, self.tarefa, self.tarefa.sala)?;
        match &self.pedido {
            Some(p) => write!(f, " 🔁 pedido #{} {}", p.id, p.estado),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod testes {
    use super::super::tarefas::testes::exemplo;
    use super::*;
    use crate::relay::tipar;

    #[test]
    fn item_da_pilha() {
        let mut item = exemplo();
        item["posicao"] = 2.into();
        item["pedido"] = Value::Null;
        let texto = "2. #12 [fazendo] Portar o MCP → lume (alta, 5pt, prazo 2026-12-24, ☑ 1/2, #rust) em #dev";
        assert_eq!(tipar::<NaPilha>(item.clone()).unwrap().to_string(), texto);
        item["pedido"] = json!({ "id": 9, "estado": "pendente", "nome": "revisar", "versao": 1 });
        assert_eq!(tipar::<NaPilha>(item).unwrap().to_string(), format!("{texto} 🔁 pedido #9 pendente"));
    }

    #[test]
    fn destinos_aceitos() {
        assert_eq!(destino("topo"), Some(("topo", true.into())));
        assert_eq!(destino("fundo"), Some(("fundo", true.into())));
        assert_eq!(destino("antes:12"), Some(("antes_de", 12.into())));
        assert_eq!(destino("depois:#7"), Some(("depois_de", 7.into())));
        for ruim in ["", "meio", "antes:", "antes:x", "antes:-1", "topo:1", "12"] {
            assert_eq!(destino(ruim), None, "{ruim}");
        }
    }
}
