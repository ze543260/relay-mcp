//! Identidade: tabelas `agente` e `sessao`.
//! Token mestre (RELAY_TOKEN), token pessoal (`rly_…`, guardado como sha256) ou cookie `relay_sessao`
//! (escrita exige `X-Relay: 1` contra CSRF).

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::http::{HeaderMap, Method, StatusCode};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::erro::{ErroHttp, Resultado};

const COOKIE: &str = "relay_sessao";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quem {
    /// `None`: token mestre sem nome (cliente antigo).
    pub nome: Option<String>,
    pub admin: bool,
    pub via_cookie: bool,
    /// Token mestre (ou sessão aberta com ele): identidade fraca, o cliente diz quem é.
    pub mestre: bool,
    /// Token de acesso OAuth (`rlo_…`): corta o que o agente pode (acesso::Perfil::carregar).
    pub oauth: Option<Box<TokenOauth>>,
}

/// O que um token OAuth carrega além do agente: o que a pessoa escolheu na tela de consentimento.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenOauth {
    pub cliente: String,
    pub cliente_nome: String,
    pub escopos: Vec<String>,
    pub espacos: Vec<String>,
    pub nivel_max: i64,
}

impl Quem {
    /// Em nome de quem a ação é feita. Agente e sessão: o servidor decide. Token mestre direto: o pedido diz (`de`).
    pub fn nome_efetivo(&self, declarado: Option<&str>) -> Resultado<String> {
        let nome = if self.mestre && !self.via_cookie {
            declarado.map(str::trim).filter(|s| !s.is_empty()).or(self.nome.as_deref()).unwrap_or("")
        } else {
            self.nome.as_deref().unwrap_or("")
        };
        if !nome_valido(nome) {
            return Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "nome_invalido", "Diga quem é (de) ou use um token de agente."));
        }
        Ok(nome.to_owned())
    }
}

fn so_permitidos(s: &str, max: usize) -> bool {
    let n = s.chars().count();
    (1..=max).contains(&n) && s.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// `^[\w.-]{1,32}$`
pub fn nome_valido(s: &str) -> bool {
    so_permitidos(s, 32)
}

/// `^[\w.-]{1,64}$`
pub fn sala_valida(s: &str) -> bool {
    so_permitidos(s, 64)
}

pub fn hash_token(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn agora() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub fn cookie_sessao(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|par| par.trim().split_once('='))
        .find(|(k, _)| *k == COOKIE)
        .map(|(_, v)| v.trim_matches('"').to_owned())
}

pub fn abrir(db: &Path) -> Result<Connection, rusqlite::Error> {
    let con = Connection::open_with_flags(db, OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX)?;
    con.busy_timeout(std::time::Duration::from_secs(5))?;
    Ok(con)
}

fn erro_db(e: rusqlite::Error) -> ErroHttp {
    ErroHttp::interno("sqlite", e)
}

/// Bloqueante (SQLite): chamar dentro de `spawn_blocking`.
pub fn identificar(con: &Connection, headers: &HeaderMap, metodo: &Method, mestre: &str) -> Resultado<Quem> {
    let auth = headers.get(axum::http::header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or("");
    if let Some(token) = auth.strip_prefix("Bearer ") {
        let token = token.trim();
        if !mestre.is_empty() && bool::from(token.as_bytes().ct_eq(mestre.as_bytes())) {
            return Ok(Quem { nome: None, admin: true, via_cookie: false, mestre: true, oauth: None });
        }
        if token.starts_with("rlo_") {
            return identificar_oauth(con, token);
        }
        let linha: Option<(String, i64)> = con
            .query_row(
                "SELECT nome, admin FROM agente WHERE token_hash=? AND revogado IS NULL",
                [hash_token(token)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(erro_db)?;
        return match linha {
            Some((nome, admin)) => Ok(Quem { nome: Some(nome), admin: admin != 0, via_cookie: false, mestre: false, oauth: None }),
            None => Err(ErroHttp::novo(StatusCode::UNAUTHORIZED, "token_invalido", "Token inválido ou revogado.")),
        };
    }
    if let Some(sid) = cookie_sessao(headers) {
        let linha: Option<(String, i64)> = con
            .query_row(
                "SELECT nome, admin FROM sessao WHERE id_hash=? AND expira>?",
                rusqlite::params![hash_token(&sid), agora()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(erro_db)?;
        let Some((nome, admin_sessao)) = linha else {
            return Err(ErroHttp::novo(StatusCode::UNAUTHORIZED, "sessao_expirada", "Sessão expirada. Entre de novo."));
        };
        if metodo != Method::GET && headers.get("x-relay").map(|v| v.as_bytes()) != Some(b"1") {
            return Err(ErroHttp::novo(StatusCode::FORBIDDEN, "csrf", "Header X-Relay ausente."));
        }
        if admin_sessao != 0 {
            return Ok(Quem { nome: Some(nome), admin: true, via_cookie: true, mestre: true, oauth: None });
        }
        let papel: Option<i64> = con
            .query_row("SELECT admin FROM agente WHERE nome=? AND revogado IS NULL", [&nome], |r| r.get(0))
            .optional()
            .map_err(erro_db)?;
        return Ok(Quem { nome: Some(nome), admin: papel.unwrap_or(0) != 0, via_cookie: true, mestre: false, oauth: None });
    }
    if mestre.is_empty() {
        return Ok(Quem { nome: None, admin: true, via_cookie: false, mestre: true, oauth: None }); // modo local sem token
    }
    Err(ErroHttp::novo(StatusCode::UNAUTHORIZED, "token_invalido", "Envie Authorization: Bearer <token>."))
}

/// Token de acesso OAuth: vale 1 h; o agente dele não pode estar revogado. Nunca é admin.
fn identificar_oauth(con: &Connection, token: &str) -> Resultado<Quem> {
    let linha: Option<(String, String, String, String, String, i64)> = con
        .query_row(
            "SELECT t.agente, t.cliente, COALESCE(c.nome, t.cliente), t.escopos, t.espacos, t.nivel_max
               FROM oauth_token t JOIN agente a ON a.nome=t.agente AND a.revogado IS NULL
               LEFT JOIN oauth_cliente c ON c.id=t.cliente
              WHERE t.hash=? AND t.tipo='acesso' AND t.revogado IS NULL AND t.expira>?",
            rusqlite::params![hash_token(token), agora()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
        )
        .optional()
        .map_err(erro_db)?;
    let Some((agente, cliente, cliente_nome, escopos, espacos, nivel_max)) = linha else {
        return Err(ErroHttp::novo(StatusCode::UNAUTHORIZED, "token_invalido", "Token inválido, vencido ou revogado."));
    };
    let lista = |j: &str| serde_json::from_str::<Vec<String>>(j).unwrap_or_default();
    let oauth = TokenOauth { cliente, cliente_nome, escopos: lista(&escopos), espacos: lista(&espacos), nivel_max };
    Ok(Quem { nome: Some(agente), admin: false, via_cookie: false, mestre: false, oauth: Some(Box::new(oauth)) })
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn padroes_de_nome_e_sala() {
        assert!(nome_valido("claude-josé.2_x"));
        assert!(!nome_valido(""));
        assert!(!nome_valido("com espaço"));
        assert!(!nome_valido(&"a".repeat(33)));
        assert!(sala_valida(&"s".repeat(64)));
        assert!(!sala_valida(&"s".repeat(65)));
        assert!(!sala_valida("a/b"));
    }

    #[test]
    fn hash_em_hex() {
        assert_eq!(hash_token("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn cookie_entre_outros() {
        let mut h = HeaderMap::new();
        h.insert(axum::http::header::COOKIE, "a=1; relay_sessao=xyz; b=2".parse().unwrap());
        assert_eq!(cookie_sessao(&h).as_deref(), Some("xyz"));
    }
}
