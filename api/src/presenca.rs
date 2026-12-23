//! Presença ("visto agora") e aparelhos (auditoria: onde cada nome ou token foi usado).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use axum::http::HeaderMap;
use regex::Regex;
use rusqlite::{params, Connection};
use sha2::{Digest, Sha256};

use crate::auth::{self, Quem};
use crate::comum::{agora, executar};
use crate::erro::Resultado;

/// Segundos sem pedido até alguém deixar de contar como online.
pub const ONLINE_S: f64 = 120.0;
/// No máximo uma escrita por aparelho neste intervalo.
const APARELHO_CADA_S: f64 = 120.0;

pub fn marcar_visto(con: &Connection, nome: Option<&str>) -> Resultado<()> {
    if let Some(n) = nome.filter(|n| auth::nome_valido(n)) {
        executar(
            con,
            "INSERT INTO presenca (nome, visto) VALUES (?, ?) ON CONFLICT(nome) DO UPDATE SET visto=excluded.visto",
            params![n, agora()],
        )?;
    }
    Ok(())
}

static VISTOS: LazyLock<Mutex<HashMap<(String, String), f64>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static UA_ANDROID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^Relay-Android/([\w.]+) \(([^;]*); Android ([\w.]+)\)").expect("regex"));
static UA_FERRAMENTA: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^relay-(mcp|vigia|mascote|executor|ollama)/[\w.]+ \(([^)]*)\)").expect("regex"));

/// Nome legível do aparelho a partir do User-Agent (sem guardar nada além do próprio UA).
pub fn rotulo_dispositivo(ua: &str) -> String {
    if let Some(m) = UA_ANDROID.captures(ua) {
        return format!("App Android {} · {} · Android {}", &m[1], &m[2], &m[3]);
    }
    if let Some(m) = UA_FERRAMENTA.captures(ua) {
        let nome = match &m[1] {
            "mcp" => "MCP",
            "vigia" => "Vigia",
            "executor" => "Executor",
            "ollama" => "Modelo local",
            _ => "Mascote",
        };
        return format!("{nome} · {}", &m[2]);
    }
    if ua.starts_with("okhttp") {
        return "App Android (versão antiga)".into();
    }
    if ua.starts_with("Python-urllib") || ua.starts_with("python-") {
        return "Script Python (MCP antigo)".into();
    }
    if ua.starts_with("curl/") {
        return "curl".into();
    }
    let achar = |pares: &[(&str, &'static str)]| pares.iter().find(|(c, _)| ua.contains(c)).map(|(_, n)| *n);
    let so = achar(&[("Android", "Android"), ("iPhone", "iPhone"), ("iPad", "iPad"), ("Windows", "Windows"), ("Mac OS", "macOS"),
                     ("CrOS", "ChromeOS"), ("Linux", "Linux")]);
    let nav = achar(&[("Edg/", "Edge"), ("OPR/", "Opera"), ("Firefox/", "Firefox"), ("Chrome/", "Chrome"), ("Safari/", "Safari")]);
    if nav.is_some() || so.is_some() {
        let mut partes = vec![nav.map_or_else(|| "Navegador".to_owned(), |n| format!("Navegador {n}"))];
        partes.extend(so.map(str::to_owned));
        return partes.join(" · ");
    }
    let curto: String = ua.chars().take(60).collect();
    if curto.is_empty() { "desconhecido".into() } else { curto }
}

/// Anota o aparelho de quem tem nome (token de agente ou sessão). Token mestre direto entra pelo nome que o cliente
/// declara em `X-Relay-Nome`.
pub fn registrar_dispositivo(con: &Connection, quem: &Quem, headers: &HeaderMap) -> Resultado<()> {
    let cab = |n: &str| headers.get(n).map(|v| String::from_utf8_lossy(v.as_bytes()).into_owned()).unwrap_or_default();
    let nome = if quem.mestre && !quem.via_cookie { cab("x-relay-nome").trim().to_owned() } else { quem.nome.clone().unwrap_or_default() };
    if !auth::nome_valido(&nome) {
        return Ok(());
    }
    let ua: String = cab("user-agent").chars().take(300).collect();
    let chave = hex::encode(Sha256::digest(ua.as_bytes()))[..16].to_owned();
    let t = agora();
    {
        let mut vistos = VISTOS.lock().unwrap_or_else(|e| e.into_inner());
        if t - vistos.get(&(nome.clone(), chave.clone())).copied().unwrap_or(0.0) < APARELHO_CADA_S {
            return Ok(());
        }
        vistos.insert((nome.clone(), chave.clone()), t);
    }
    let via = match (quem.mestre, quem.via_cookie) {
        (true, true) => "sessao_admin",
        (true, false) => "token_admin",
        (false, true) => "sessao",
        (false, false) => "token",
    };
    let ip = Some(cab("x-forwarded-for")).filter(|ip| !ip.is_empty()); // já conferido na entrada (`marcar_ip`)
    executar(
        con,
        "INSERT INTO dispositivo (nome, chave, rotulo, ua, via, ip, primeiro, ultimo) VALUES (?,?,?,?,?,?,?,?)
           ON CONFLICT(nome, chave) DO UPDATE SET ultimo=excluded.ultimo, ip=excluded.ip, via=excluded.via",
        params![nome, chave, rotulo_dispositivo(&ua), ua, via, ip, t, t],
    )?;
    Ok(())
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn rotulos_de_aparelho() {
        assert_eq!(rotulo_dispositivo("Relay-Android/1.4 (Pixel 8; Android 15)"), "App Android 1.4 · Pixel 8 · Android 15");
        assert_eq!(rotulo_dispositivo("relay-mcp/2.0 (linux)"), "MCP · linux");
        assert_eq!(rotulo_dispositivo("relay-executor/1.0.0 (pc)"), "Executor · pc");
        assert_eq!(
            rotulo_dispositivo("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 Chrome/131.0 Safari/537.36"),
            "Navegador Chrome · Linux"
        );
        assert_eq!(rotulo_dispositivo(""), "desconhecido");
    }
}
