//! Nível de sigilo de um item (docs/PLANO-SIGILO.md, seção 4).
//!
//! - `PUT /nivel/{area}/{id}` → `{nivel: 0..3 | null}`; `area` = `tarefa`, `fato` ou `artefato`. `null` volta a herdar do canal.
//!
//! O nível efetivo é `max(nível do canal, nível do item)`: o item só sobe. Só humano muda, e nunca acima da própria
//! habilitação. O nível do canal muda em `PATCH /canais/{nome}`; a habilitação, em `PATCH /espacos/{id}/membros/{nome}`.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, Method};
use axum::routing::put;
use axum::{Json, Router};
use rusqlite::params;
use serde_json::{json, Value};

use crate::acesso::{self, Escopo};
use crate::comum::{executar, invalido, proibido, registrar_evento, Area, Corpo, Rota};
use crate::erro::Resultado;
use crate::Estado;

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new().route("/nivel/{area}/{id}", put(mudar))
}

/// Tabela e escopo de cada área com nível próprio. O nome da tabela vem daqui, nunca do pedido.
fn area(nome: &str) -> Option<(&'static str, &'static str, Escopo)> {
    Some(match nome {
        "tarefa" => ("tarefa", "SELECT sala, nivel FROM tarefa WHERE id=?", Escopo::TarefaEscrever),
        "fato" => ("fato", "SELECT sala, nivel FROM fato WHERE id=?", Escopo::MemoriaEscrever),
        "artefato" => ("artefato", "SELECT sala, nivel FROM artefato WHERE id=?", Escopo::ArtefatoEscrever),
        _ => return None,
    })
}

async fn mudar(State(e): State<Arc<Estado>>, Rota((nome, id)): Rota<(String, i64)>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<Json<Value>> {
    let (tabela, sala_sql, escopo) = area(&nome).ok_or_else(|| invalido("area_invalida", "Área: tarefa, fato ou artefato."))?;
    let nivel = match c.get("nivel") {
        None => return Err(invalido("nivel_obrigatorio", "Mande `nivel` (0 a 3, ou null para herdar do canal).")),
        Some(Value::Null) => None,
        Some(v) => Some(v.as_i64().filter(|n| acesso::nivel_valido(*n)).ok_or_else(|| {
            invalido("nivel_invalido", "Nível vai de 0 (público) a 3 (sigiloso).")
        })?),
    };
    Area::escrever(Method::PUT, h)
        .escopo(escopo)
        .de(sala_sql, id)
        .rodar(&e, move |con, _, p| {
            if p.dono().is_some() {
                return Err(proibido("Agente não muda nível de sigilo."));
            }
            let sala: Option<String> = con
                .query_row(&format!("SELECT sala FROM {tabela} WHERE id=?"), [id], |r| r.get(0))
                .map_err(|_| crate::comum::nao_encontrado("inexistente", "Não encontrado."))?;
            let sala = sala.unwrap_or_default();
            if let Some(n) = nivel {
                acesso::conferir_nivel_novo(con, p, &sala, n)?;
            }
            executar(con, &format!("UPDATE {tabela} SET nivel=? WHERE id=?"), params![nivel, id])?;
            registrar_evento(con, &format!("nivel_{tabela}"), &sala, id)?;
            Ok(Json(json!({ "area": tabela, "id": id, "nivel": nivel })))
        })
        .await
}
