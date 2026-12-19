//! Peças que as rotas migradas compartilham: relógio e datas no formato do Python, corpo JSON, acesso ao banco
//! (sempre fora do runtime async) e as escritas que o relay_server.py também faz (evento, atividade, mensagem do relay).

use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode};
use rusqlite::{params, Connection};
use serde_json::{Map, Value};

use crate::auth::{self, Quem};
use crate::erro::{ErroHttp, Resultado};
use crate::Estado;

/// Mesmo teto de página do Python (`LIMITE_PAGINA`).
pub const LIMITE_PAGINA: i64 = 100;

pub fn agora() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Igual ao `iso()` do Python: UTC, milissegundos truncados, sufixo `Z` (ex.: `2026-12-19T03:38:54.123Z`).
pub fn iso(ts: f64) -> String {
    let ms_total = (ts * 1000.0).floor() as i64;
    let (seg, ms) = (ms_total.div_euclid(1000), ms_total.rem_euclid(1000));
    let (dias, resto) = (seg.div_euclid(86_400), seg.rem_euclid(86_400));
    // Dias desde 1970-01-01 -> data civil (algoritmo de Howard Hinnant).
    let z = dias + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dia = doy - (153 * mp + 2) / 5 + 1;
    let mes = if mp < 10 { mp + 3 } else { mp - 9 };
    let ano = yoe + era * 400 + i64::from(mes <= 2);
    format!("{ano:04}-{mes:02}-{dia:02}T{:02}:{:02}:{:02}.{ms:03}Z", resto / 3600, resto % 3600 / 60, resto % 60)
}

pub fn erro_db(e: rusqlite::Error) -> ErroHttp {
    ErroHttp::interno("sqlite", e)
}

/// Corpo JSON como objeto, como o `_corpo()` do Python: vazio vale `{}`.
pub fn corpo_json(corpo: &Bytes) -> Resultado<Map<String, Value>> {
    if corpo.is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_slice::<Value>(corpo) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "json_invalido", "O corpo deve ser um objeto JSON.")),
        Err(_) => Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "json_invalido", "JSON inválido.")),
    }
}

/// Inteiro de verdade (o Python recusa `true` onde espera um id).
pub fn inteiro(v: Option<&Value>) -> Option<i64> {
    v.filter(|v| v.is_number()).and_then(Value::as_i64)
}

/// Verdade no sentido do Python (`if c.get("topo")`).
pub fn verdade(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

pub fn texto(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(outro) => outro.to_string(),
    }
}

pub fn validar_sala(sala: &str) -> Resultado<()> {
    if auth::sala_valida(sala) {
        Ok(())
    } else {
        Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "sala_invalida", "Sala deve ter 1–64 caracteres: letras, números, . - _"))
    }
}

/// Abre o banco, identifica quem pede e roda `f`, tudo numa thread de bloqueio (SQLite não é async).
pub async fn com_banco<T, F>(estado: &Arc<Estado>, headers: HeaderMap, metodo: Method, f: F) -> Resultado<T>
where
    T: Send + 'static,
    F: FnOnce(&mut Connection, Quem) -> Resultado<T> + Send + 'static,
{
    let db = estado.db.clone();
    let mestre = estado.token_mestre.clone();
    tokio::task::spawn_blocking(move || {
        let mut con = auth::abrir(&db).map_err(|e| ErroHttp::interno("sqlite abrir", e))?;
        con.execute_batch("PRAGMA foreign_keys=ON").map_err(erro_db)?;
        let quem = auth::identificar(&con, &headers, &metodo, &mestre)?;
        f(&mut con, quem)
    })
    .await
    .map_err(|e| ErroHttp::interno("spawn_blocking", e))?
}

/// Evento de tempo real (o SSE do Python repassa tipo e id). Igual ao `registrar_evento`.
pub fn registrar_evento(con: &Connection, tipo: &str, sala: &str, referencia: i64) -> Resultado<()> {
    con.execute("INSERT INTO evento (tipo, sala, msg_id, quando) VALUES (?,?,?,?)", params![tipo, sala, referencia, agora()])
        .map_err(erro_db)?;
    Ok(())
}

/// Histórico da tarefa. Igual ao `registrar_atividade`: texto como está, o resto em JSON.
pub fn registrar_atividade(con: &Connection, tarefa: i64, de: &str, campo: &str, antes: &Value, depois: &Value) -> Resultado<()> {
    let como_texto = |v: &Value| match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        outro => Some(outro.to_string()),
    };
    con.execute(
        "INSERT INTO atividade (tarefa_id, de, campo, antes, depois, quando) VALUES (?,?,?,?,?,?)",
        params![tarefa, de, campo, como_texto(antes), como_texto(depois), agora()],
    )
    .map_err(erro_db)?;
    Ok(())
}

/// Mensagem do próprio relay na sala, já indexada na busca. Igual ao `mensagem_sistema`.
pub fn mensagem_sistema(con: &Connection, sala: &str, texto: &str) -> Resultado<i64> {
    con.execute("INSERT INTO msg (sala, de, texto, criado) VALUES (?, 'relay', ?, ?)", params![sala, texto, agora()])
        .map_err(erro_db)?;
    let id = con.last_insert_rowid();
    con.execute("INSERT INTO msg_busca(rowid, texto) VALUES (?, ?)", params![id, texto]).map_err(erro_db)?;
    Ok(id)
}

/// Mesma regra do `humano_confirmado`: token (ou sessão) de agente do tipo humano. Token mestre nunca conta.
pub fn humano_confirmado(con: &Connection, quem: &Quem) -> Resultado<bool> {
    let Some(nome) = quem.nome.as_deref().filter(|_| !quem.mestre) else { return Ok(false) };
    con.query_row("SELECT 1 FROM agente WHERE nome=? AND tipo='humano' AND revogado IS NULL", [nome], |_| Ok(()))
        .map(|()| true)
        .or_else(|e| if e == rusqlite::Error::QueryReturnedNoRows { Ok(false) } else { Err(erro_db(e)) })
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn iso_igual_ao_python() {
        // datetime.fromtimestamp(t, timezone.utc).isoformat(timespec="milliseconds")
        assert_eq!(iso(0.0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(1_766_115_534.123_9), "2025-12-19T03:38:54.123Z");
        assert_eq!(iso(951_782_400.5), "2000-02-29T00:00:00.500Z");
    }

    #[test]
    fn verdade_como_python() {
        assert!(!verdade(None));
        assert!(!verdade(Some(&Value::from(0))));
        assert!(verdade(Some(&Value::from(true))));
        assert!(verdade(Some(&Value::from("x"))));
        assert_eq!(inteiro(Some(&Value::from(true))), None);
        assert_eq!(inteiro(Some(&Value::from(7))), Some(7));
    }
}
