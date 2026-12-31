//! OAuth 2.1 para clientes MCP (Claude.ai, ChatGPT, Cursor…): docs/PLANO-SIGILO.md, seção 6.
//!
//! - Descoberta: RFC 9728 (`/.well-known/oauth-protected-resource`) e RFC 8414 (`/.well-known/oauth-authorization-server`).
//! - Registro dinâmico (RFC 7591), aberto e com limite por IP; só clientes públicos, com PKCE S256 obrigatório.
//! - `GET /oauth/autorizar` confere o pedido e manda para a tela de consentimento do web (`/conectar`), que responde em
//!   `POST /oauth/autorizar` com a escolha da pessoa: espaços, escopos e nível máximo.
//! - Cada autorização vira (ou reaproveita) um agente com dono, `<app>-<pessoa>`: o que o app escreve aparece com esse
//!   nome, nas execuções e no desfazer. O token corta o que esse agente pode (acesso::Perfil::carregar).
//! - Acesso de 1 h (`rlo_…`), renovação de 30 dias (`rlr_…`) rotativa: renovação usada duas vezes derruba a família.
//! - Revogação (RFC 7009) e "Apps conectados" no perfil.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

use axum::extract::{Path, Query, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{delete, get, post};
use axum::{Form, Json, Router};
use base64::Engine;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::acesso::{Escopo, NIVEL_MAX};
use crate::auth::{hash_token, Quem};
use crate::comum::{self, agora, executar, linhas, uma};
use crate::erro::{ErroHttp, Resultado};
use crate::sessao;
use crate::Estado;

const ACESSO_S: f64 = 3600.0;
const RENOVACAO_S: f64 = 30.0 * 86400.0;
const CODIGO_S: f64 = 600.0;

/// O que a tela de consentimento já deixa marcado: conversar, tarefas, memória, artefatos e arquivos. Gerir canais,
/// espaços e agentes, Jira e pedir fluxos ficam desmarcados.
pub const ESCOPOS_PADRAO: [&str; 13] = [
    "canal:ler", "canal:escrever", "tarefa:ler", "tarefa:escrever", "memoria:ler", "memoria:escrever", "artefato:ler",
    "artefato:escrever", "arquivo:ler", "arquivo:escrever", "fluxo:ler", "perfil", "reuniao",
];

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new()
        .route("/.well-known/oauth-protected-resource", get(recurso))
        .route("/.well-known/oauth-protected-resource/mcp", get(recurso))
        .route("/.well-known/oauth-authorization-server", get(servidor))
        .route("/oauth/registrar", post(registrar))
        .route("/oauth/autorizar", get(autorizar_ver).post(autorizar))
        .route("/oauth/cliente", get(cliente_ver))
        .route("/oauth/token", post(token))
        .route("/oauth/revogar", post(revogar))
        .route("/oauth/apps", get(apps))
        .route("/oauth/apps/{cliente}", delete(app_desconectar))
}

/// `WWW-Authenticate` do 401 do `/mcp`: é por ele que o cliente descobre onde autorizar.
pub fn desafio(e: &Estado) -> String {
    format!(r#"Bearer resource_metadata="{}/.well-known/oauth-protected-resource""#, e.url_publica)
}

fn todos_escopos() -> Vec<&'static str> {
    Escopo::todos().iter().map(|e| e.nome()).collect()
}

async fn recurso(State(e): State<Arc<Estado>>) -> Json<Value> {
    Json(json!({
        "resource": format!("{}/mcp", e.url_publica),
        "authorization_servers": [e.url_publica],
        "scopes_supported": todos_escopos(),
        "bearer_methods_supported": ["header"],
        "resource_name": "Relay",
    }))
}

async fn servidor(State(e): State<Arc<Estado>>) -> Json<Value> {
    let u = &e.url_publica;
    Json(json!({
        "issuer": u,
        "authorization_endpoint": format!("{u}/oauth/autorizar"),
        "token_endpoint": format!("{u}/oauth/token"),
        "registration_endpoint": format!("{u}/oauth/registrar"),
        "revocation_endpoint": format!("{u}/oauth/revogar"),
        "scopes_supported": todos_escopos(),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "token_endpoint_auth_methods_supported": ["none"],
        "revocation_endpoint_auth_methods_supported": ["none"],
    }))
}

// ---------- erros no formato do OAuth (RFC 6749, 5.2) ----------

fn erro_oauth(status: StatusCode, codigo: &str, descricao: &str) -> Response {
    let mut r = (status, Json(json!({ "error": codigo, "error_description": descricao }))).into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

fn invalido(descricao: &str) -> Response {
    erro_oauth(StatusCode::BAD_REQUEST, "invalid_request", descricao)
}

// ---------- registro dinâmico ----------

/// Só HTTPS ou loopback (apps de computador): nada de `http://` aberto nem esquema próprio.
fn redirecionamento_valido(u: &str) -> bool {
    if u.len() > 512 || u.contains('#') || u.chars().any(char::is_whitespace) {
        return false;
    }
    let loopback = ["http://127.0.0.1", "http://localhost", "http://[::1]"]
        .iter()
        .any(|p| u.strip_prefix(p).is_some_and(|resto| resto.is_empty() || resto.starts_with([':', '/', '?'])));
    loopback || u.strip_prefix("https://").is_some_and(|resto| !resto.is_empty() && !resto.starts_with('/'))
}

#[derive(Deserialize)]
struct PedidoRegistro {
    #[serde(default)]
    redirect_uris: Vec<String>,
    client_name: Option<String>,
}

async fn registrar(State(e): State<Arc<Estado>>, h: HeaderMap, Json(p): Json<PedidoRegistro>) -> Response {
    let ip = sessao::ip_cliente(&h);
    if let Some(s) = e.registros_oauth.bloqueado(ip, Instant::now()) {
        let mut r = erro_oauth(StatusCode::TOO_MANY_REQUESTS, "temporarily_unavailable", "Muitos registros deste IP.");
        r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(s));
        return r;
    }
    if p.redirect_uris.is_empty() || p.redirect_uris.len() > 10 || !p.redirect_uris.iter().all(|u| redirecionamento_valido(u)) {
        return erro_oauth(StatusCode::BAD_REQUEST, "invalid_redirect_uri", "redirect_uris: HTTPS ou loopback, de 1 a 10.");
    }
    let nome: String = p.client_name.as_deref().map(str::trim).filter(|n| !n.is_empty()).unwrap_or("App MCP").chars().take(60).collect();
    e.registros_oauth.falhou(ip, Instant::now()); // conta o registro: o limitador bloqueia depois de N no período
    let Ok(id) = sessao::novo_id().map(|i| format!("rlc_{}", &i[..24])) else {
        return erro_oauth(StatusCode::INTERNAL_SERVER_ERROR, "server_error", "Sem aleatoriedade.");
    };
    let (cid, n, uris, ipt) = (id.clone(), nome.clone(), serde_json::to_string(&p.redirect_uris).unwrap_or_default(), ip.to_string());
    let gravou = comum::no_banco(&e, move |con| {
        executar(con, "INSERT INTO oauth_cliente (id, nome, redirecionamentos, criado, ip) VALUES (?,?,?,?,?)", params![cid, n, uris, agora(), ipt])
    })
    .await;
    if let Err(err) = gravou {
        return err.into_response();
    }
    tracing::info!("cliente OAuth {id} ({nome}) registrado de {ip}");
    (StatusCode::CREATED, Json(json!({
        "client_id": id,
        "client_id_issued_at": agora() as i64,
        "client_name": nome,
        "redirect_uris": p.redirect_uris,
        "token_endpoint_auth_method": "none",
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
    })))
        .into_response()
}

struct Cliente {
    nome: String,
    redirecionamentos: Vec<String>,
}

fn cliente(con: &Connection, id: &str) -> Resultado<Option<Cliente>> {
    uma(con, "SELECT nome, redirecionamentos FROM oauth_cliente WHERE id=?", [id], |r| {
        let uris: String = r.get(1)?;
        Ok(Cliente { nome: r.get(0)?, redirecionamentos: serde_json::from_str(&uris).unwrap_or_default() })
    })
}

// ---------- autorização ----------

#[derive(Deserialize, Clone)]
struct PedidoAutorizacao {
    #[serde(default)]
    response_type: String,
    #[serde(default)]
    client_id: String,
    #[serde(default)]
    redirect_uri: String,
    #[serde(default)]
    code_challenge: String,
    #[serde(default)]
    code_challenge_method: String,
    state: Option<String>,
}

fn com_query(base: &str, pares: &[(&str, &str)]) -> String {
    let mut q = form_urlencoded::Serializer::new(String::new());
    for (k, v) in pares {
        q.append_pair(k, v);
    }
    format!("{base}{}{}", if base.contains('?') { '&' } else { '?' }, q.finish())
}

/// Erro que volta para o app (só depois de conferir cliente e redirecionamento: antes disso não há para onde voltar).
fn voltar_com_erro(p: &PedidoAutorizacao, codigo: &str, e: &Estado) -> String {
    let mut pares = vec![("error", codigo), ("iss", e.url_publica.as_str())];
    if let Some(s) = &p.state {
        pares.push(("state", s));
    }
    com_query(&p.redirect_uri, &pares)
}

/// O que dá para conferir antes de a pessoa escolher. `Err` com 400 quando não há para onde voltar.
fn conferir(con: &Connection, p: &PedidoAutorizacao, e: &Estado) -> Resultado<Result<Cliente, String>> {
    let Some(c) = cliente(con, &p.client_id)? else {
        return Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "cliente_desconhecido", "App não registrado (client_id)."));
    };
    if !c.redirecionamentos.contains(&p.redirect_uri) {
        return Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "redirecionamento_invalido", "redirect_uri não registrado para este app."));
    }
    let desafio_ok = p.code_challenge_method == "S256" && (43..=128).contains(&p.code_challenge.len())
        && p.code_challenge.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
    if p.response_type != "code" {
        return Ok(Err(voltar_com_erro(p, "unsupported_response_type", e)));
    }
    if !desafio_ok {
        return Ok(Err(voltar_com_erro(p, "invalid_request", e)));
    }
    Ok(Ok(c))
}

/// Navegador vindo do app: confere e manda para a tela de consentimento, com a mesma query.
async fn autorizar_ver(State(e): State<Arc<Estado>>, uri: axum::http::Uri, Query(p): Query<PedidoAutorizacao>) -> Response {
    let est = e.clone();
    let pedido = p.clone();
    match comum::no_banco(&e, move |con| conferir(con, &pedido, &est)).await {
        Err(err) => err.into_response(),
        Ok(Err(volta)) => Redirect::to(&volta).into_response(),
        Ok(Ok(_)) => Redirect::to(&format!("/conectar?{}", uri.query().unwrap_or_default())).into_response(),
    }
}

/// Pessoa de verdade, logada no navegador: nem agente, nem token mestre sem nome.
fn pessoa(con: &Connection, quem: &Quem) -> Resultado<String> {
    let nome = quem.nome.clone().filter(|_| quem.via_cookie);
    let tipo: Option<String> = match &nome {
        Some(n) => uma(con, "SELECT tipo FROM agente WHERE nome=?", [n], |r| r.get(0))?,
        None => None,
    };
    match (nome, tipo.as_deref()) {
        (Some(n), Some("humano") | None) if quem.via_cookie => Ok(n),
        _ => Err(ErroHttp::novo(StatusCode::FORBIDDEN, "so_pessoa", "Só uma pessoa, entrando pelo navegador, conecta apps.")),
    }
}

/// Para a tela de consentimento: o nome do app e para onde ele volta.
async fn cliente_ver(State(e): State<Arc<Estado>>, h: HeaderMap, Query(p): Query<PedidoAutorizacao>) -> Resultado<Json<Value>> {
    let est = e.clone();
    comum::com_quem(&e, h, Method::GET, move |con, quem, _| {
        let eu = pessoa(con, &quem)?;
        let c = match conferir(con, &p, &est)? {
            Ok(c) => c,
            Err(_) => return Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "pedido_invalido", "Pedido de autorização inválido.")),
        };
        let destino = p.redirect_uri.split('/').nth(2).unwrap_or_default().to_owned();
        Ok(Json(json!({
            "nome": c.nome, "destino": destino, "agente": escolher_agente(con, &c.nome, &eu)?.0,
            "escopos": todos_escopos(), "padrao": ESCOPOS_PADRAO, "nivel_max": NIVEL_MAX,
        })))
    })
    .await
}

/// `claude-ai-jose`: o app (só letras e números) e a pessoa, até 32.
fn nome_do_agente(app: &str, pessoa: &str) -> String {
    let mut slug = String::new();
    for c in app.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    let slug = if slug.is_empty() { "app" } else { slug };
    let max = 32usize.saturating_sub(pessoa.chars().count() + 1).max(3);
    let slug: String = slug.chars().take(max).collect::<String>().trim_end_matches('-').to_owned();
    format!("{slug}-{pessoa}").chars().take(32).collect()
}

/// O agente que assina o que o app fizer: `<app>-<pessoa>`, reaproveitado só se foi o OAuth que o criou para esta
/// pessoa. Nome ocupado por outro participante (o agente que a pessoa já usa com token, outra pessoa, um humano): tenta
/// `<app>-app-<pessoa>` e depois `<app>-2-<pessoa>`… `true` quando o agente já existe.
fn escolher_agente(con: &Connection, app: &str, pessoa: &str) -> Resultado<(String, bool)> {
    let candidatos = std::iter::once(app.to_owned()).chain(std::iter::once(format!("{app} app"))).chain((2..=9).map(|n| format!("{app} {n}")));
    for candidato in candidatos {
        let nome = nome_do_agente(&candidato, pessoa);
        let existente: Option<(String, Option<String>, Option<i64>)> =
            uma(con, "SELECT tipo, dono, via_oauth FROM agente WHERE nome=?", [&nome], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        match existente {
            None => return Ok((nome, false)),
            Some((tipo, dono, Some(1))) if tipo == "ia" && dono.as_deref() == Some(pessoa) => return Ok((nome, true)),
            Some(_) => {}
        }
    }
    Err(ErroHttp::novo(StatusCode::CONFLICT, "nome_ocupado", "Não achei um nome livre para o agente deste app."))
}

#[derive(Deserialize)]
struct Escolha {
    #[serde(flatten)]
    pedido: PedidoAutorizacao,
    #[serde(default)]
    negar: bool,
    #[serde(default)]
    escopos: Vec<String>,
    #[serde(default)]
    espacos: Vec<String>,
    #[serde(default = "nivel_padrao")]
    nivel_max: i64,
}

fn nivel_padrao() -> i64 {
    1
}

/// A resposta da tela de consentimento. Devolve para onde o navegador vai (o app, com o código ou com o "não").
async fn autorizar(State(e): State<Arc<Estado>>, h: HeaderMap, Json(x): Json<Escolha>) -> Resultado<Json<Value>> {
    let est = e.clone();
    comum::com_quem(&e, h, Method::POST, move |con, quem, _| {
        let eu = pessoa(con, &quem)?;
        let p = &x.pedido;
        let c = match conferir(con, p, &est)? {
            Ok(c) => c,
            Err(volta) => return Ok(Json(json!({ "redirect": volta }))),
        };
        if x.negar {
            return Ok(Json(json!({ "redirect": voltar_com_erro(p, "access_denied", &est) })));
        }
        let escopos: Vec<String> = x.escopos.iter().filter(|s| Escopo::do_nome(s).is_some()).cloned().collect::<HashSet<_>>().into_iter().collect();
        if escopos.is_empty() {
            return Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "sem_escopo", "Escolha ao menos uma permissão."));
        }
        let meus: HashSet<String> = linhas(con, "SELECT espaco FROM espaco_membro WHERE nome=?", [&eu], |r| r.get(0))?.into_iter().collect();
        let espacos: Vec<String> = x.espacos.iter().filter(|s| meus.contains(*s)).cloned().collect::<HashSet<_>>().into_iter().collect();
        if espacos.is_empty() {
            return Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "sem_espaco", "Escolha ao menos um espaço seu."));
        }
        if !(0..=NIVEL_MAX).contains(&x.nivel_max) {
            return Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "nivel_invalido", "Nível máximo de 0 a 3."));
        }
        let tx = con.transaction().map_err(|e| ErroHttp::interno("sqlite", e))?;
        let (agente, existe) = escolher_agente(&tx, &c.nome, &eu)?;
        let t = agora();
        if existe {
            executar(&tx, "UPDATE agente SET revogado=NULL WHERE nome=?", [&agente])?;
        } else {
            // Sem token próprio: só entra pelo OAuth.
            executar(
                &tx,
                "INSERT INTO agente (nome, tipo, token_hash, criado, dono, via_oauth) VALUES (?, 'ia', NULL, ?, ?, 1)",
                params![agente, t, eu],
            )?;
            tracing::info!("agente {agente} criado pelo OAuth de {eu} ({})", c.nome);
        }
        for espaco in &espacos {
            crate::esquema::entrar_no_espaco(&tx, espaco, &agente, "membro", t).map_err(|e| ErroHttp::interno("sqlite", e))?;
        }
        let codigo = sessao::novo_id()?;
        executar(
            &tx,
            "INSERT INTO oauth_codigo (hash, cliente, pessoa, agente, redirecionamento, desafio, escopos, espacos, nivel_max, expira)
             VALUES (?,?,?,?,?,?,?,?,?,?)",
            params![
                hash_token(&codigo), p.client_id, eu, agente, p.redirect_uri, p.code_challenge,
                serde_json::to_string(&escopos).unwrap_or_default(), serde_json::to_string(&espacos).unwrap_or_default(),
                x.nivel_max, t + CODIGO_S
            ],
        )?;
        tx.commit().map_err(|e| ErroHttp::interno("sqlite", e))?;
        let mut pares = vec![("code", codigo.as_str()), ("iss", est.url_publica.as_str())];
        if let Some(s) = &p.state {
            pares.push(("state", s));
        }
        Ok(Json(json!({ "redirect": com_query(&p.redirect_uri, &pares), "agente": agente })))
    })
    .await
}

// ---------- token ----------

struct Concessao {
    cliente: String,
    agente: String,
    escopos: String,
    espacos: String,
    nivel_max: i64,
}

fn emitir(con: &Connection, familia: &str, c: &Concessao) -> Resultado<Value> {
    let (acesso, renovacao) = (format!("rlo_{}", sessao::novo_id()?), format!("rlr_{}", sessao::novo_id()?));
    let t = agora();
    for (tok, tipo, dura) in [(&acesso, "acesso", ACESSO_S), (&renovacao, "renovacao", RENOVACAO_S)] {
        executar(
            con,
            "INSERT INTO oauth_token (hash, tipo, familia, cliente, agente, escopos, espacos, nivel_max, criado, expira)
             VALUES (?,?,?,?,?,?,?,?,?,?)",
            params![hash_token(tok), tipo, familia, c.cliente, c.agente, c.escopos, c.espacos, c.nivel_max, t, t + dura],
        )?;
    }
    let escopos: Vec<String> = serde_json::from_str(&c.escopos).unwrap_or_default();
    Ok(json!({
        "access_token": acesso, "token_type": "Bearer", "expires_in": ACESSO_S as i64,
        "refresh_token": renovacao, "scope": escopos.join(" "),
    }))
}

fn pkce_ok(verificador: &str, desafio: &str) -> bool {
    (43..=128).contains(&verificador.len())
        && base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(verificador.as_bytes())) == desafio
}

enum Saida {
    Ok(Value),
    Erro(&'static str, &'static str),
}

fn trocar(con: &mut Connection, f: &HashMap<String, String>) -> Resultado<Saida> {
    let campo = |k: &str| f.get(k).map(String::as_str).unwrap_or_default();
    let cliente_id = campo("client_id");
    let tx = con.transaction().map_err(|e| ErroHttp::interno("sqlite", e))?;
    let saida = match campo("grant_type") {
        "authorization_code" => {
            let h = hash_token(campo("code"));
            let linha = tx
                .query_row(
                    "DELETE FROM oauth_codigo WHERE hash=? RETURNING cliente, agente, redirecionamento, desafio, escopos, espacos, nivel_max, expira",
                    [&h],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?,
                            r.get::<_, String>(4)?, r.get::<_, String>(5)?, r.get::<_, i64>(6)?, r.get::<_, f64>(7)?)),
                )
                .optional()
                .map_err(|e| ErroHttp::interno("sqlite", e))?;
            match linha {
                None => Saida::Erro("invalid_grant", "Código inválido ou já usado."),
                Some((cliente, _, _, _, _, _, _, expira)) if cliente != cliente_id || expira < agora() => {
                    Saida::Erro("invalid_grant", "Código vencido ou de outro app.")
                }
                Some((_, _, redir, _, _, _, _, _)) if redir != campo("redirect_uri") => Saida::Erro("invalid_grant", "redirect_uri diferente."),
                Some((_, _, _, desafio, _, _, _, _)) if !pkce_ok(campo("code_verifier"), &desafio) => {
                    Saida::Erro("invalid_grant", "code_verifier não confere (PKCE).")
                }
                Some((cliente, agente, _, _, escopos, espacos, nivel_max, _)) => {
                    let familia = sessao::novo_id()?;
                    Saida::Ok(emitir(&tx, &familia, &Concessao { cliente, agente, escopos, espacos, nivel_max })?)
                }
            }
        }
        "refresh_token" => {
            let h = hash_token(campo("refresh_token"));
            let linha: Option<(String, String, String, String, String, i64, f64, Option<f64>, Option<f64>)> = uma(
                &tx,
                "SELECT familia, cliente, agente, escopos, espacos, nivel_max, expira, usado, revogado FROM oauth_token
                  WHERE hash=? AND tipo='renovacao'",
                [&h],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
            )?;
            match linha {
                None => Saida::Erro("invalid_grant", "Renovação inválida."),
                Some((familia, _, agente, ..)) if linha_reusada(&tx, &h)? => {
                    // Renovação usada de novo: alguém copiou. Derruba a família inteira (RFC 9700, 4.14.2).
                    executar(&tx, "UPDATE oauth_token SET revogado=? WHERE familia=? AND revogado IS NULL", params![agora(), familia])?;
                    tracing::warn!("renovação OAuth reusada (agente {agente}): família revogada");
                    Saida::Erro("invalid_grant", "Renovação já usada: o acesso foi revogado. Conecte de novo.")
                }
                Some((_, cliente, ..)) if cliente != cliente_id => Saida::Erro("invalid_grant", "Renovação de outro app."),
                Some((_, _, _, _, _, _, expira, _, revogado)) if revogado.is_some() || expira < agora() => {
                    Saida::Erro("invalid_grant", "Renovação vencida ou revogada.")
                }
                Some((familia, cliente, agente, escopos, espacos, nivel_max, ..)) => {
                    let vivo: Option<i64> = uma(&tx, "SELECT 1 FROM agente WHERE nome=? AND revogado IS NULL", [&agente], |r| r.get(0))?;
                    if vivo.is_none() {
                        Saida::Erro("invalid_grant", "O agente deste app foi revogado.")
                    } else {
                        executar(&tx, "UPDATE oauth_token SET usado=? WHERE hash=?", params![agora(), h])?;
                        Saida::Ok(emitir(&tx, &familia, &Concessao { cliente, agente, escopos, espacos, nivel_max })?)
                    }
                }
            }
        }
        _ => Saida::Erro("unsupported_grant_type", "grant_type: authorization_code ou refresh_token."),
    };
    // Erro também grava: a revogação da família precisa ficar.
    tx.commit().map_err(|e| ErroHttp::interno("sqlite", e))?;
    Ok(saida)
}

fn linha_reusada(con: &Connection, hash: &str) -> Resultado<bool> {
    Ok(uma(con, "SELECT usado FROM oauth_token WHERE hash=?", [hash], |r| r.get::<_, Option<f64>>(0))?.flatten().is_some())
}

async fn token(State(e): State<Arc<Estado>>, Form(f): Form<HashMap<String, String>>) -> Response {
    match comum::no_banco(&e, move |con| trocar(con, &f)).await {
        Ok(Saida::Ok(v)) => {
            let mut r = Json(v).into_response();
            r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
            r
        }
        Ok(Saida::Erro(codigo, descricao)) => erro_oauth(StatusCode::BAD_REQUEST, codigo, descricao),
        Err(_) => invalido("Não deu para emitir o token agora."),
    }
}

/// RFC 7009: qualquer token da família derruba a família. Sempre 200, exista ou não.
async fn revogar(State(e): State<Arc<Estado>>, Form(f): Form<HashMap<String, String>>) -> StatusCode {
    let h = hash_token(f.get("token").map(String::as_str).unwrap_or_default());
    let _ = comum::no_banco(&e, move |con| {
        executar(
            con,
            "UPDATE oauth_token SET revogado=? WHERE revogado IS NULL AND familia=(SELECT familia FROM oauth_token WHERE hash=?)",
            params![agora(), h],
        )
    })
    .await;
    StatusCode::OK
}

// ---------- apps conectados (perfil) ----------

async fn apps(State(e): State<Arc<Estado>>, h: HeaderMap) -> Resultado<Json<Value>> {
    comum::com_quem(&e, h, Method::GET, |con, quem, _| {
        let eu = pessoa(con, &quem)?;
        let itens = linhas(
            con,
            "SELECT t.cliente, COALESCE(c.nome, t.cliente), t.agente, MIN(t.criado), MAX(t.criado), t.escopos, t.espacos, t.nivel_max
               FROM oauth_token t JOIN agente a ON a.nome=t.agente AND a.dono=?
               LEFT JOIN oauth_cliente c ON c.id=t.cliente
              WHERE t.revogado IS NULL AND t.expira>? AND t.tipo='renovacao'
              GROUP BY t.cliente, t.agente ORDER BY MAX(t.criado) DESC",
            params![eu, agora()],
            |r| {
                let lista = |i: usize| -> rusqlite::Result<Value> {
                    Ok(serde_json::from_str::<Value>(&r.get::<_, String>(i)?).unwrap_or(Value::Null))
                };
                Ok(json!({
                    "cliente": r.get::<_, String>(0)?, "nome": r.get::<_, String>(1)?, "agente": r.get::<_, String>(2)?,
                    "desde": r.get::<_, f64>(3)?, "renovado": r.get::<_, f64>(4)?,
                    "escopos": lista(5)?, "espacos": lista(6)?, "nivel_max": r.get::<_, i64>(7)?,
                }))
            },
        )?;
        Ok(Json(Value::Array(itens)))
    })
    .await
}

async fn app_desconectar(State(e): State<Arc<Estado>>, h: HeaderMap, Path(cliente): Path<String>) -> Resultado<Json<Value>> {
    comum::com_quem(&e, h, Method::DELETE, move |con, quem, _| {
        let eu = pessoa(con, &quem)?;
        let n = executar(
            con,
            "UPDATE oauth_token SET revogado=? WHERE revogado IS NULL AND cliente=?
                AND agente IN (SELECT nome FROM agente WHERE dono=?)",
            params![agora(), cliente, eu],
        )?;
        tracing::info!("{eu} desconectou o app {cliente} ({n} tokens)");
        Ok(Json(json!({ "revogados": n })))
    })
    .await
}

/// Retenção: códigos vencidos e tokens vencidos há mais de 7 dias.
pub fn faxina(con: &Connection) -> Resultado<()> {
    let t = agora();
    executar(con, "DELETE FROM oauth_codigo WHERE expira<?", [t])?;
    executar(con, "DELETE FROM oauth_token WHERE expira<?", [t - 7.0 * 86400.0])?;
    Ok(())
}
