//! Anexos vistos pela memória (só leitura; subir e baixar seguem no relay_server.py):
//!
//! - `GET /arquivos?sala=X[&q=][&limite=]` → anexos públicos da sala, do mais novo
//! - `GET /arquivos/{id}/info`             → metadados do anexo, sem o conteúdo

use std::sync::Arc;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::Json;
use rusqlite::types::Value as Sql;
use rusqlite::{params_from_iter, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::acesso::{self, Perfil};
use crate::comum::{self, erro_db, iso};
use crate::erro::{ErroHttp, Resultado};
use crate::Estado;

fn inexistente() -> ErroHttp {
    ErroHttp::novo(StatusCode::NOT_FOUND, "arquivo_inexistente", "Arquivo não existe.")
}

/// Mesmo padrão do Python: `[\w-]{16,64}`.
fn id_valido(id: &str) -> bool {
    (16..=64).contains(&id.chars().count()) && id.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

pub async fn info(State(estado): State<Arc<Estado>>, Path(id): Path<String>, headers: HeaderMap) -> Resultado<Json<Value>> {
    if !id_valido(&id) {
        return Err(inexistente());
    }
    let corpo = comum::com_banco(&estado, headers, Method::GET, move |con, quem| {
        type Linha = (Option<String>, Option<String>, Option<i64>, Option<String>, Option<String>, Option<String>, f64, Option<i64>, Option<String>);
        let linha: Option<Linha> = con
            .query_row(
                "SELECT a.nome, a.tipo, a.tamanho, a.de, m.para, m.de, a.criado, a.msg_id, m.sala FROM arquivo a \
                 LEFT JOIN msg m ON m.id = a.msg_id WHERE a.id=?",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
            )
            .optional()
            .map_err(erro_db)?;
        let (nome, tipo, tamanho, dono, para, autor, criado, msg_id, sala) = linha.ok_or_else(inexistente)?;
        // Anexo de canal que a pessoa não lê: some (404), como a mensagem.
        if let Some(sala) = sala.as_deref() {
            let p = Perfil::carregar(con, &quem)?;
            acesso::conferir_sala(con, &p, sala, false).map_err(|_| inexistente())?;
        }
        // Anexo de mensagem privada segue a regra da mensagem: só quem mandou, quem recebeu e o admin.
        if let Some(para) = para.filter(|p| !p.is_empty()) {
            let nome_quem = quem.nome.as_deref();
            if !quem.admin && nome_quem != Some(para.as_str()) && nome_quem != autor.as_deref() {
                return Err(inexistente());
            }
        }
        Ok(json!({ "id": id, "nome": nome, "tipo": tipo, "tamanho": tamanho, "de": dono, "criado_em": iso(criado),
                   "msg_id": msg_id, "sala": sala, "url": format!("/arquivos/{id}") }))
    })
    .await?;
    Ok(Json(corpo))
}

#[derive(Deserialize)]
pub struct FiltroSala {
    sala: Option<String>,
    q: Option<String>,
    limite: Option<String>,
}

pub async fn da_sala(State(estado): State<Arc<Estado>>, headers: HeaderMap, Query(f): Query<FiltroSala>) -> Resultado<Json<Value>> {
    let sala = f.sala.unwrap_or_default();
    comum::validar_sala(&sala)?;
    let limite = match f.limite.as_deref().filter(|l| !l.is_empty()) {
        None => 50,
        Some(l) => l.trim().parse::<i64>()
            .map_err(|_| ErroHttp::novo(StatusCode::BAD_REQUEST, "limite_invalido", "`limite` deve ser um número."))?,
    }
    .clamp(1, 200);
    let termo: String = f.q.unwrap_or_default().trim().to_lowercase().chars().take(200).collect();
    let corpo = comum::com_banco(&estado, headers, Method::GET, move |con, quem| {
        acesso::conferir_sala(con, &Perfil::carregar(con, &quem)?, &sala, false)?;
        let mut filtro = vec!["m.sala=?", "m.para IS NULL"];
        let mut args: Vec<Sql> = vec![sala.into()];
        if !termo.is_empty() {
            filtro.push("instr(lower(a.nome), ?) > 0");
            args.push(termo.into());
        }
        args.push(limite.into());
        let mut st = con
            .prepare(&format!(
                "SELECT a.id, a.nome, a.tipo, a.tamanho, a.de, a.criado, a.msg_id FROM arquivo a JOIN msg m ON m.id = a.msg_id \
                 WHERE {} ORDER BY a.criado DESC LIMIT ?",
                filtro.join(" AND ")
            ))
            .map_err(erro_db)?;
        let itens: Vec<Value> = st
            .query_map(params_from_iter(args), |r| {
                let id: String = r.get(0)?;
                Ok(json!({ "nome": r.get::<_, Option<String>>(1)?, "tipo": r.get::<_, Option<String>>(2)?,
                           "tamanho": r.get::<_, Option<i64>>(3)?, "de": r.get::<_, Option<String>>(4)?,
                           "criado_em": iso(r.get(5)?), "msg_id": r.get::<_, Option<i64>>(6)?,
                           "url": format!("/arquivos/{id}"), "id": id }))
            })
            .map_err(erro_db)?
            .collect::<rusqlite::Result<_>>()
            .map_err(erro_db)?;
        Ok(Value::Array(itens))
    })
    .await?;
    Ok(Json(corpo))
}
