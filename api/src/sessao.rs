//! Login e logout do web (sessão em cookie).
//!
//! - `POST   /sessao` `{token, nome?}` → cookie `relay_sessao` (30 dias). Token mestre exige `nome`.
//!   `{usuario, senha}` (nome ou e-mail) entra com conta de senha (`contas.rs`).
//! - `DELETE /sessao`                  → apaga a sessão e o cookie.
//!
//! No banco fica só o sha256 do id da sessão (`sessao.id_hash`). Proteção pensada para o relay exposto na internet:
//! - tentativas erradas limitadas por IP (`Limitador`), com 429 + `Retry-After`;
//! - id de sessão de 256 bits do gerador do sistema; token comparado em tempo constante;
//! - cookie `Secure` quando o pedido chegou por HTTPS (o Caddy manda `X-Forwarded-Proto`);
//! - no máximo `SESSOES_POR_NOME` sessões abertas por pessoa (as mais velhas caem);
//! - respostas `no-store`.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use rusqlite::OptionalExtension;
use serde_json::{json, Value};
use subtle::ConstantTimeEq;

use crate::auth::{self, hash_token, nome_valido};
use crate::erro::{ErroHttp, Resultado};
use crate::Estado;

pub const COOKIE: &str = "relay_sessao";
pub const SESSAO_DIAS: u64 = 30;
const SESSOES_POR_NOME: i64 = 20;
const TOKEN_MAX: usize = 512;

/// Limite de tentativas erradas por IP (IPv6 agrupado por /64): `MAX_FALHAS` numa janela de `JANELA`;
/// passou disso, bloqueia por `BLOQUEIO`. Acerto não zera (quem acerta não precisa de mais tentativas).
pub struct Limitador {
    mapa: Mutex<HashMap<IpAddr, Falhas>>,
    max_falhas: u32,
    janela: Duration,
    bloqueio: Duration,
}

#[derive(Clone, Copy)]
struct Falhas {
    inicio: Instant,
    contagem: u32,
    bloqueado_ate: Option<Instant>,
}

const MAX_IPS: usize = 50_000;

impl Limitador {
    pub fn novo(max_falhas: u32, janela: Duration, bloqueio: Duration) -> Self {
        Self { mapa: Mutex::new(HashMap::new()), max_falhas, janela, bloqueio }
    }

    pub fn padrao() -> Self {
        Self::novo(5, Duration::from_secs(15 * 60), Duration::from_secs(15 * 60))
    }

    fn chave(ip: IpAddr) -> IpAddr {
        match ip {
            IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
                Some(v4) => IpAddr::V4(v4),
                None => {
                    let s = v6.segments();
                    IpAddr::V6(std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
                }
            },
            v4 => v4,
        }
    }

    /// `Some(segundos)` se o IP está bloqueado agora.
    pub fn bloqueado(&self, ip: IpAddr, agora: Instant) -> Option<u64> {
        let mapa = self.mapa.lock().unwrap_or_else(|e| e.into_inner());
        let ate = mapa.get(&Self::chave(ip))?.bloqueado_ate?;
        (ate > agora).then(|| (ate - agora).as_secs().max(1))
    }

    pub fn falhou(&self, ip: IpAddr, agora: Instant) {
        let mut mapa = self.mapa.lock().unwrap_or_else(|e| e.into_inner());
        if mapa.len() >= MAX_IPS {
            // Sob ataque espalhado: esquece quem não está bloqueado, sem deixar a memória crescer.
            mapa.retain(|_, f| f.bloqueado_ate.is_some_and(|a| a > agora));
        }
        let f = mapa.entry(Self::chave(ip)).or_insert(Falhas { inicio: agora, contagem: 0, bloqueado_ate: None });
        if agora.duration_since(f.inicio) > self.janela || f.bloqueado_ate.is_some_and(|a| a <= agora) {
            *f = Falhas { inicio: agora, contagem: 0, bloqueado_ate: None };
        }
        f.contagem += 1;
        if f.contagem >= self.max_falhas {
            f.bloqueado_ate = Some(agora + self.bloqueio);
        }
    }
}

/// IP de quem pediu. Atrás do Caddy vale o último `X-Forwarded-For`, que o próprio Caddy escreve; de qualquer outra
/// origem, o endereço da conexão (o cabeçalho do cliente não é confiável). O Caddy chega por loopback ou por um dos
/// endereços desta máquina (`proprios`), que ninguém de fora consegue usar como origem.
pub fn ip_da_conexao(direto: IpAddr, headers: &HeaderMap, proprios: &[IpAddr]) -> IpAddr {
    // No Docker o proxy chega por um IP da rede interna. Sem isto, todos os clientes contariam como um só, e quem
    // errasse a senha de propósito trancaria o login de todo mundo.
    static PROXY_NA_REDE_PRIVADA: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::var("RELAY_PROXY_PRIVADO").is_ok_and(|v| v == "1"));
    let privado = matches!(direto, IpAddr::V4(v4) if v4.is_private());
    if !(direto.is_loopback() || proprios.contains(&direto) || (*PROXY_NA_REDE_PRIVADA && privado)) {
        return direto;
    }
    headers
        .get_all(IP_CONFERIDO)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .filter_map(|s| s.trim().parse::<IpAddr>().ok())
        .next_back()
        .unwrap_or(direto)
}

/// O cabeçalho em que a entrada (`marcar_ip`) deixa o IP já conferido, no lugar do que o cliente escreveu.
pub const IP_CONFERIDO: &str = "x-forwarded-for";

pub fn ip_cliente(headers: &HeaderMap) -> IpAddr {
    headers.get(IP_CONFERIDO).and_then(|v| v.to_str().ok()?.parse().ok()).unwrap_or(IpAddr::from([127, 0, 0, 1]))
}

pub fn novo_id() -> Resultado<String> {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).map_err(|e| ErroHttp::interno("getrandom", e))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b))
}

pub fn agora_unix() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

pub fn via_https(headers: &HeaderMap) -> bool {
    headers.get("x-forwarded-proto").is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"https"))
}

fn cookie(valor: &str, max_age: u64, seguro: bool) -> HeaderValue {
    let s = format!("{COOKIE}={valor}; HttpOnly; SameSite=Strict; Path=/; Max-Age={max_age}{}", if seguro { "; Secure" } else { "" });
    HeaderValue::from_str(&s).unwrap_or_else(|_| HeaderValue::from_static("relay_sessao=; Max-Age=0"))
}

pub fn sem_cache(mut r: Response) -> Response {
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn erro_token() -> ErroHttp {
    ErroHttp::novo(StatusCode::UNAUTHORIZED, "token_invalido", "Token inválido ou revogado.")
}

enum Login {
    Ok { nome: String, admin: bool },
    TokenInvalido,
}

/// Bloqueante (SQLite).
fn autenticar(db: &std::path::Path, mestre: &str, token: &str, nome_pedido: &str, sid: &str) -> Resultado<Login> {
    let con = auth::abrir(db).map_err(|e| ErroHttp::interno("sqlite abrir", e))?;
    let erro_db = |e: rusqlite::Error| ErroHttp::interno("sqlite sessao", e);
    let (nome, admin) = if !mestre.is_empty() && bool::from(token.as_bytes().ct_eq(mestre.as_bytes())) {
        let nome = nome_pedido.trim();
        if !nome_valido(nome) {
            return Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "nome_invalido", "Nome deve ter 1–32 caracteres: letras, números, . - _"));
        }
        (nome.to_owned(), true)
    } else {
        // Busca pelo hash: o token em si nunca é comparado byte a byte.
        let linha: Option<String> = con
            .query_row("SELECT nome FROM agente WHERE token_hash=? AND revogado IS NULL", [hash_token(token)], |r| r.get(0))
            .optional()
            .map_err(erro_db)?;
        match linha {
            Some(nome) => (nome, false),
            None => return Ok(Login::TokenInvalido),
        }
    };
    gravar_sessao(&con, &nome, admin, sid)?;
    Ok(Login::Ok { nome, admin })
}

/// Abre a sessão `sid` para `nome`. `admin` marca sessão de token mestre (admin pela sessão); as demais tiram o
/// papel da tabela `agente`. Bloqueante (SQLite).
pub fn gravar_sessao(con: &rusqlite::Connection, nome: &str, admin: bool, sid: &str) -> Resultado<()> {
    let erro_db = |e: rusqlite::Error| ErroHttp::interno("sqlite sessao", e);
    let agora = agora_unix();
    let tx = con.unchecked_transaction().map_err(erro_db)?;
    tx.execute("DELETE FROM sessao WHERE expira<?", [agora]).map_err(erro_db)?;
    tx.execute(
        "INSERT INTO sessao (id_hash, nome, admin, expira) VALUES (?,?,?,?)",
        rusqlite::params![hash_token(sid), nome, admin as i64, agora + (SESSAO_DIAS * 86400) as f64],
    )
    .map_err(erro_db)?;
    // Mantém só as mais novas de cada pessoa: um token vazado não abre sessões sem fim.
    tx.execute(
        "DELETE FROM sessao WHERE nome=?1 AND id_hash NOT IN (SELECT id_hash FROM sessao WHERE nome=?1 ORDER BY expira DESC LIMIT ?2)",
        rusqlite::params![nome, SESSOES_POR_NOME],
    )
    .map_err(erro_db)?;
    tx.execute(
        "INSERT INTO presenca (nome, visto) VALUES (?, ?) ON CONFLICT(nome) DO UPDATE SET visto=excluded.visto",
        rusqlite::params![nome, agora],
    )
    .map_err(erro_db)?;
    tx.commit().map_err(erro_db)?;
    Ok(())
}

/// Resposta de login: `{nome, admin}` e o cookie da sessão.
pub fn resposta_login(nome: &str, admin: bool, sid: &str, headers: &HeaderMap) -> Response {
    let mut r = axum::Json(json!({ "nome": nome, "admin": admin })).into_response();
    r.headers_mut().insert(header::SET_COOKIE, cookie(sid, SESSAO_DIAS * 86400, via_https(headers)));
    sem_cache(r)
}

/// 429 com `Retry-After` se o IP passou do limite de `limitador`.
pub fn barrar(limitador: &Limitador, ip: IpAddr) -> Option<Response> {
    let espera = limitador.bloqueado(ip, Instant::now())?;
    let mut r = ErroHttp::novo(StatusCode::TOO_MANY_REQUESTS, "muitas_tentativas",
        format!("Muitas tentativas. Tente de novo em {} min.", espera.div_ceil(60))).into_response();
    r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(espera));
    Some(sem_cache(r))
}

pub async fn entrar(
    State(estado): State<Arc<Estado>>,
    headers: HeaderMap,
    corpo: Bytes,
) -> Response {
    match entrar_(&estado, &headers, &corpo).await {
        Ok(r) => r,
        Err(e) => sem_cache(e.into_response()),
    }
}

async fn entrar_(estado: &Estado, headers: &HeaderMap, corpo: &[u8]) -> Resultado<Response> {
    let ip = ip_cliente(headers);
    if let Some(r) = barrar(&estado.limitador, ip) {
        return Ok(r);
    }
    let c: Value = serde_json::from_slice(corpo)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| ErroHttp::novo(StatusCode::BAD_REQUEST, "json_invalido", "Corpo deve ser um objeto JSON."))?;
    let texto = |k: &str| match c.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(v) => v.to_string(),
    };
    if c.get("senha").is_some() {
        return crate::contas::entrar_com_senha(estado, ip, headers, texto("usuario"), texto("senha")).await;
    }
    let (token, nome) = (texto("token"), texto("nome"));
    if token.is_empty() || token.len() > TOKEN_MAX {
        estado.limitador.falhou(ip, Instant::now());
        return Err(erro_token());
    }
    let sid = novo_id()?;
    let (db, mestre, sid2) = (estado.db.clone(), estado.token_mestre.clone(), sid.clone());
    let res = tokio::task::spawn_blocking(move || autenticar(&db, &mestre, &token, &nome, &sid2))
        .await
        .map_err(|e| ErroHttp::interno("spawn_blocking", e))??;
    let Login::Ok { nome, admin } = res else {
        estado.limitador.falhou(ip, Instant::now());
        tracing::info!("login recusado de {ip}");
        return Err(erro_token());
    };
    Ok(resposta_login(&nome, admin, &sid, headers))
}

pub async fn sair(State(estado): State<Arc<Estado>>, headers: HeaderMap) -> Resultado<Response> {
    if let Some(sid) = auth::cookie_sessao(&headers) {
        let db = estado.db.clone();
        tokio::task::spawn_blocking(move || -> Resultado<()> {
            let con = auth::abrir(&db).map_err(|e| ErroHttp::interno("sqlite abrir", e))?;
            con.execute("DELETE FROM sessao WHERE id_hash=?", [hash_token(&sid)]).map_err(|e| ErroHttp::interno("sqlite sair", e))?;
            Ok(())
        })
        .await
        .map_err(|e| ErroHttp::interno("spawn_blocking", e))??;
    }
    let mut r = StatusCode::NO_CONTENT.into_response();
    r.headers_mut().insert(header::SET_COOKIE, cookie("", 0, via_https(&headers)));
    Ok(sem_cache(r))
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn bloqueia_depois_de_cinco_erros_e_libera_depois() {
        let l = Limitador::novo(5, Duration::from_secs(900), Duration::from_secs(900));
        let ip: IpAddr = "203.0.113.7".parse().unwrap();
        let t0 = Instant::now();
        for _ in 0..4 {
            l.falhou(ip, t0);
        }
        assert_eq!(l.bloqueado(ip, t0), None);
        l.falhou(ip, t0);
        assert_eq!(l.bloqueado(ip, t0), Some(900));
        assert!(l.bloqueado("203.0.113.8".parse().unwrap(), t0).is_none(), "outro IP segue livre");
        assert_eq!(l.bloqueado(ip, t0 + Duration::from_secs(901)), None);
    }

    #[test]
    fn janela_vencida_recomeca_a_contagem() {
        let l = Limitador::novo(3, Duration::from_secs(60), Duration::from_secs(600));
        let ip: IpAddr = "198.51.100.1".parse().unwrap();
        let t0 = Instant::now();
        l.falhou(ip, t0);
        l.falhou(ip, t0);
        l.falhou(ip, t0 + Duration::from_secs(61));
        assert_eq!(l.bloqueado(ip, t0 + Duration::from_secs(61)), None);
    }

    #[test]
    fn ipv6_agrupa_por_64() {
        let l = Limitador::novo(2, Duration::from_secs(60), Duration::from_secs(60));
        let t0 = Instant::now();
        l.falhou("2001:db8:1:2::1".parse().unwrap(), t0);
        l.falhou("2001:db8:1:2:ffff::9".parse().unwrap(), t0);
        assert!(l.bloqueado("2001:db8:1:2::abcd".parse().unwrap(), t0).is_some());
        assert!(l.bloqueado("2001:db8:1:3::1".parse().unwrap(), t0).is_none());
    }

    #[test]
    fn ip_do_caddy_so_vale_desta_maquina() {
        let mut h = HeaderMap::new();
        h.insert(IP_CONFERIDO, "1.2.3.4, 203.0.113.9".parse().unwrap());
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let proprios = [ip("127.0.0.1"), ip("100.64.0.7")];
        assert_eq!(ip_da_conexao(ip("127.0.0.1"), &h, &proprios), ip("203.0.113.9"));
        assert_eq!(ip_da_conexao(ip("100.64.0.7"), &h, &proprios), ip("203.0.113.9"));
        assert_eq!(ip_da_conexao(ip("198.51.100.3"), &h, &proprios), ip("198.51.100.3"));
    }

    #[test]
    fn id_de_sessao_tem_256_bits() {
        let a = novo_id().unwrap();
        assert_eq!(a.len(), 43);
        assert_ne!(a, novo_id().unwrap());
    }

    #[test]
    fn cookie_seguro_so_por_https() {
        let c = cookie("x", 10, true);
        let s = c.to_str().unwrap();
        for a in ["relay_sessao=x", "HttpOnly", "SameSite=Strict", "Path=/", "Max-Age=10", "Secure"] {
            assert!(s.contains(a), "{s}");
        }
        assert!(!cookie("x", 10, false).to_str().unwrap().contains("Secure"));
    }
}
