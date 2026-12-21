//! Contas de pessoa com usuário e senha, criadas só por convite.
//!
//! - `POST   /conta/convites` `{email, nome?, admin?, espaco?, papel?}` → manda o link do convite por e-mail (vale 7 dias).
//!   Admin do servidor convida para qualquer espaço; admin de um espaço, só para o dele e sem `nome` nem `admin`.
//!   Quem já tem conta entra no espaço na hora (`ja_tinha_conta`). Sem SMTP, a resposta traz o `link` para copiar.
//!   Com `nome`, o convite dá senha a um agente que já existe (ex.: quem hoje entra com token).
//! - `GET    /conta/convites` (admin) → convites pendentes. `DELETE /conta/convites/{id}` cancela.
//! - `GET    /conta/contas` (admin) → `{nome, email}` de quem tem senha (revogar é o `DELETE /agentes/{nome}` de sempre).
//! - `POST   /conta/convite` `{token}` → `{email, nome?}` do convite (a tela de aceitar mostra).
//! - `POST   /conta/convite/aceitar` `{token, nome, senha}` → cria a conta e já entra (cookie).
//! - `POST   /conta/esqueci` `{email}` → 202 sempre; se a conta existe, manda o link de nova senha (vale 1 h).
//! - `POST   /conta/redefinir` `{token, senha}` → troca a senha, derruba as sessões abertas e entra.
//! - `GET    /conta` → `{nome, email}` de quem está logado (`email` nulo sem conta de senha).
//! - `POST   /conta/senha` `{atual, nova}` → troca a senha (derruba as outras sessões).
//! - Login: `POST /sessao` `{usuario, senha}` (nome ou e-mail), em `sessao.rs`.
//!
//! A conta é presa ao `agente` de mesmo nome (tipo humano, sem token): sessão, papel de admin e revogação
//! continuam valendo igual no relay_server.py. Senha em argon2id; links com 256 bits, guardados só como sha256,
//! de uso único, no fragmento da URL (`#…`, não vai a log nem a `Referer`).

use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, LazyLock};
use std::time::Instant;

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use axum::body::Bytes;
use axum::extract::{ConnectInfo, Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

use crate::acesso::Perfil;
use crate::auth::{self, hash_token, nome_valido, Quem};
use crate::erro::{ErroHttp, Resultado};
use crate::sessao::{agora_unix, barrar, gravar_sessao, ip_cliente, novo_id, resposta_login, sem_cache};
use crate::Estado;

const CONVITE_DIAS: f64 = 7.0;
const REDEFINIR_SEGUNDOS: f64 = 3600.0;
/// Entre dois e-mails de senha esquecida para a mesma conta.
const REDEFINIR_INTERVALO: f64 = 120.0;
const SENHA_MIN: usize = 10;
const SENHA_MAX: usize = 128;
const EMAIL_MAX: usize = 254;
const TOKEN_MAX: usize = 128;

pub fn migrar(db: &std::path::Path) -> Result<(), rusqlite::Error> {
    let con = auth::abrir(db)?;
    con.execute_batch(
        "CREATE TABLE IF NOT EXISTS conta (
           nome TEXT PRIMARY KEY, email TEXT NOT NULL UNIQUE COLLATE NOCASE, senha_hash TEXT NOT NULL,
           criado REAL NOT NULL, senha_trocada REAL NOT NULL);
         CREATE TABLE IF NOT EXISTS convite (
           id INTEGER PRIMARY KEY AUTOINCREMENT, token_hash TEXT NOT NULL UNIQUE, email TEXT NOT NULL COLLATE NOCASE,
           nome TEXT, admin INTEGER NOT NULL DEFAULT 0, por TEXT NOT NULL, criado REAL NOT NULL, expira REAL NOT NULL,
           usado REAL);
         CREATE TABLE IF NOT EXISTS redefinicao (
           token_hash TEXT PRIMARY KEY, nome TEXT NOT NULL, criado REAL NOT NULL, expira REAL NOT NULL, usado REAL);",
    )?;
    // Convite para um espaço (nulo = o padrão).
    for coluna in ["espaco TEXT", "papel TEXT"] {
        match con.execute_batch(&format!("ALTER TABLE convite ADD COLUMN {coluna}")) {
            Err(e) if !e.to_string().contains("duplicate column") => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// Link de convite de admin do servidor, para `relay-api convite-admin` (primeira instalação).
pub fn convite_de_admin(estado: &Estado, email: &str) -> Result<String, String> {
    let email = normalizar_email(email).ok_or("E-mail inválido.")?;
    let token = novo_id().map_err(|_| "Não deu para gerar o link.")?;
    let con = auth::abrir(&estado.db).map_err(|e| e.to_string())?;
    let tem_conta: bool = con
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM conta c JOIN agente a ON a.nome=c.nome WHERE c.email=? AND a.revogado IS NULL)",
            [&email],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if tem_conta {
        return Err("Esse e-mail já tem conta.".into());
    }
    con.execute("DELETE FROM convite WHERE email=? AND usado IS NULL", [&email]).map_err(|e| e.to_string())?;
    let agora = agora_unix();
    con.execute(
        "INSERT INTO convite (token_hash, email, admin, por, criado, expira) VALUES (?,?,1,'instalacao',?,?)",
        params![hash_token(&token), email, agora, agora + CONVITE_DIAS * 86400.0],
    )
    .map_err(|e| e.to_string())?;
    Ok(format!("{}/convite#{token}", estado.url_publica))
}

// ---------- regras puras ----------

/// E-mail normalizado (minúsculas, sem espaços em volta) ou `None` se não parece e-mail.
pub fn normalizar_email(bruto: &str) -> Option<String> {
    let e = bruto.trim().to_lowercase();
    let (local, dominio) = e.split_once('@')?;
    let ok = e.len() <= EMAIL_MAX
        && !local.is_empty()
        && local.len() <= 64
        && dominio.contains('.')
        && !dominio.starts_with('.')
        && !dominio.ends_with('.')
        && !dominio.contains('@')
        && !dominio.contains("..")
        && e.chars().all(|c| c.is_ascii_graphic() && !matches!(c, '<' | '>' | '(' | ')' | ',' | ';' | ':' | '"' | '[' | ']' | '\\'));
    ok.then_some(e)
}

/// `Err(motivo)` se a senha não serve.
pub fn checar_senha(senha: &str, nome: &str, email: &str) -> Result<(), &'static str> {
    let n = senha.chars().count();
    if n < SENHA_MIN {
        return Err("A senha precisa de pelo menos 10 caracteres.");
    }
    if n > SENHA_MAX {
        return Err("A senha pode ter no máximo 128 caracteres.");
    }
    let baixa = senha.to_lowercase();
    if baixa == nome.to_lowercase() || baixa == email.to_lowercase() || baixa.chars().all(|c| c == baixa.chars().next().unwrap_or(' ')) {
        return Err("Essa senha é fácil demais de adivinhar.");
    }
    Ok(())
}

fn hash_senha(senha: &str) -> Resultado<String> {
    let mut b = [0u8; 16];
    getrandom::fill(&mut b).map_err(|e| ErroHttp::interno("getrandom", e))?;
    let sal = SaltString::encode_b64(&b).map_err(|e| ErroHttp::interno("sal", e))?;
    Argon2::default().hash_password(senha.as_bytes(), &sal).map(|h| h.to_string()).map_err(|e| ErroHttp::interno("argon2", e))
}

fn confere_senha(senha: &str, guardado: &str) -> bool {
    PasswordHash::new(guardado).is_ok_and(|h| Argon2::default().verify_password(senha.as_bytes(), &h).is_ok())
}

/// Hash de uma senha que ninguém sabe: usuário inexistente custa o mesmo tempo que senha errada.
static HASH_FALSO: LazyLock<String> = LazyLock::new(|| hash_senha(&novo_id().unwrap_or_default()).unwrap_or_default());

// ---------- utilidades ----------

fn corpo_json(corpo: &[u8]) -> Resultado<Value> {
    serde_json::from_slice(corpo)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| ErroHttp::novo(StatusCode::BAD_REQUEST, "json_invalido", "Corpo deve ser um objeto JSON."))
}

fn texto(c: &Value, k: &str) -> String {
    match c.get(k) {
        Some(Value::String(s)) => s.clone(),
        _ => String::new(),
    }
}

async fn bloqueante<T: Send + 'static>(f: impl FnOnce() -> Resultado<T> + Send + 'static) -> Resultado<T> {
    tokio::task::spawn_blocking(f).await.map_err(|e| ErroHttp::interno("spawn_blocking", e))?
}

fn erro_db(e: rusqlite::Error) -> ErroHttp {
    ErroHttp::interno("sqlite contas", e)
}

fn abrir(estado: &Estado) -> Resultado<Connection> {
    auth::abrir(&estado.db).map_err(|e| ErroHttp::interno("sqlite abrir", e))
}

fn senha_ruim(motivo: &'static str) -> ErroHttp {
    ErroHttp::novo(StatusCode::BAD_REQUEST, "senha_fraca", motivo)
}

fn link_invalido() -> ErroHttp {
    ErroHttp::novo(StatusCode::BAD_REQUEST, "link_invalido", "Esse link não vale mais. Peça um novo.")
}

fn token_do_link(c: &Value) -> Option<String> {
    let t = texto(c, "token");
    let t = t.trim().trim_start_matches('#');
    (!t.is_empty() && t.len() <= TOKEN_MAX).then(|| t.to_owned())
}

async fn quem(estado: &Arc<Estado>, headers: &HeaderMap, metodo: Method) -> Resultado<Quem> {
    let (e, h) = (estado.clone(), headers.clone());
    bloqueante(move || {
        let con = abrir(&e)?;
        auth::identificar(&con, &h, &metodo, &e.token_mestre)
    })
    .await
}

async fn admin(estado: &Arc<Estado>, headers: &HeaderMap, metodo: Method) -> Resultado<Quem> {
    let q = quem(estado, headers, metodo).await?;
    if !q.admin {
        return Err(ErroHttp::novo(StatusCode::FORBIDDEN, "proibido", "Só admin convida."));
    }
    Ok(q)
}

/// Convites pendentes por espaço: o admin de um espaço não usa o servidor para mandar e-mail em massa.
const CONVITES_MAX: i64 = 50;

/// Quem pode mexer em convites: admin do servidor (`None`: todos os espaços) ou, com `espaco`, o admin humano dele.
fn exigir_convidador(con: &Connection, quem: &Quem, espaco: Option<&str>) -> Resultado<()> {
    if let Some(e) = espaco {
        let p = Perfil::carregar(con, quem)?;
        if quem.admin && !quem.mestre {
            // Admin do servidor convida para qualquer espaço que existe, mesmo sem ser membro.
            let existe: bool = con.query_row("SELECT EXISTS (SELECT 1 FROM espaco WHERE id=?)", [e], |r| r.get(0)).map_err(erro_db)?;
            if existe {
                return Ok(());
            }
        }
        crate::canais::exigir_admin_espaco(con, &p, e)?;
        if quem.mestre || crate::comum::humano_confirmado(con, quem)? {
            return Ok(());
        }
    } else if quem.admin {
        return Ok(());
    }
    Err(ErroHttp::novo(StatusCode::FORBIDDEN, "proibido", "Só admin convida."))
}

fn ip_de(par: Option<Extension<ConnectInfo<SocketAddr>>>, headers: &HeaderMap) -> IpAddr {
    ip_cliente(par.map(|Extension(ConnectInfo(p))| p), headers)
}

fn embrulhar(r: Resultado<Response>) -> Response {
    sem_cache(r.unwrap_or_else(IntoResponse::into_response))
}

// ---------- login ----------

pub async fn entrar_com_senha(estado: &Estado, ip: IpAddr, headers: &HeaderMap, usuario: String, senha: String) -> Resultado<Response> {
    let recusa = || ErroHttp::novo(StatusCode::UNAUTHORIZED, "senha_invalida", "Usuário ou senha incorretos.");
    let usuario = usuario.trim().to_owned();
    if usuario.is_empty() || usuario.len() > EMAIL_MAX || senha.is_empty() || senha.chars().count() > SENHA_MAX {
        estado.limitador.falhou(ip, Instant::now());
        return Err(recusa());
    }
    let db = estado.db.clone();
    let sid = novo_id()?;
    let sid2 = sid.clone();
    let res = bloqueante(move || -> Resultado<Option<(String, bool)>> {
        let con = auth::abrir(&db).map_err(|e| ErroHttp::interno("sqlite abrir", e))?;
        let coluna = if usuario.contains('@') { "c.email" } else { "c.nome" };
        let linha: Option<(String, String, i64)> = con
            .query_row(
                &format!("SELECT c.nome, c.senha_hash, a.admin FROM conta c JOIN agente a ON a.nome=c.nome
                          WHERE {coluna}=? COLLATE NOCASE AND a.revogado IS NULL"),
                [&usuario],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(erro_db)?;
        let guardado = linha.as_ref().map_or(HASH_FALSO.as_str(), |l| l.1.as_str());
        let certa = confere_senha(&senha, guardado);
        let Some((nome, _, admin)) = linha.filter(|_| certa) else { return Ok(None) };
        gravar_sessao(&con, &nome, false, &sid2)?;
        Ok(Some((nome, admin != 0)))
    })
    .await?;
    let Some((nome, admin)) = res else {
        estado.limitador.falhou(ip, Instant::now());
        tracing::info!("login por senha recusado de {ip}");
        return Err(recusa());
    };
    Ok(resposta_login(&nome, admin, &sid, headers))
}

// ---------- convites ----------

pub async fn convidar(State(estado): State<Arc<Estado>>, headers: HeaderMap, corpo: Bytes) -> Response {
    embrulhar(convidar_(&estado, &headers, &corpo).await)
}

async fn convidar_(estado: &Arc<Estado>, headers: &HeaderMap, corpo: &[u8]) -> Resultado<Response> {
    let quem = quem(estado, headers, Method::POST).await?;
    let c = corpo_json(corpo)?;
    let espaco = Some(texto(&c, "espaco")).filter(|e| !e.is_empty());
    let papel = Some(texto(&c, "papel")).filter(|p| !p.is_empty()).unwrap_or_else(|| "membro".into());
    if !["admin", "membro", "convidado"].contains(&papel.as_str()) {
        return Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "papel_invalido", "Papel no espaço: admin, membro ou convidado."));
    }
    let email = normalizar_email(&texto(&c, "email"))
        .ok_or_else(|| ErroHttp::novo(StatusCode::BAD_REQUEST, "email_invalido", "E-mail inválido."))?;
    let nome = texto(&c, "nome").trim().to_owned();
    let nome = (!nome.is_empty()).then_some(nome);
    if nome.as_deref().is_some_and(|n| !nome_valido(n)) {
        return Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "nome_invalido", "Nome inválido."));
    }
    let virar_admin = c.get("admin").and_then(Value::as_bool).unwrap_or(false);
    if (virar_admin || nome.is_some()) && !quem.admin {
        return Err(ErroHttp::novo(StatusCode::FORBIDDEN, "proibido", "Só o admin do servidor dá esse acesso."));
    }
    let por = quem.nome.clone().unwrap_or_else(|| "admin".into());
    let token = novo_id()?;
    let (e, th, em, nm, por2) = (estado.clone(), hash_token(&token), email.clone(), nome.clone(), por.clone());
    let (esp, pap) = (espaco.clone(), papel.clone());
    let id = bloqueante(move || -> Resultado<Option<i64>> {
        let con = abrir(&e)?;
        exigir_convidador(&con, &quem, esp.as_deref())?;
        let tx = con.unchecked_transaction().map_err(erro_db)?;
        // Conta de quem foi revogado não prende o e-mail: dá para convidar de novo.
        tx.execute("DELETE FROM conta WHERE email=? AND nome IN (SELECT nome FROM agente WHERE revogado IS NOT NULL)", [&em])
            .map_err(erro_db)?;
        let em_uso: bool = tx.query_row("SELECT 1 FROM conta WHERE email=?", [&em], |_| Ok(())).optional().map_err(erro_db)?.is_some();
        if em_uso {
            // Conta que já existe só precisa entrar no espaço.
            if let Some(esp) = esp.as_deref().filter(|_| nm.is_none() && !virar_admin) {
                let entrou = tx
                    .execute(
                        "INSERT OR IGNORE INTO espaco_membro (espaco, nome, papel, entrou) SELECT ?, nome, ?, ? FROM conta WHERE email=?",
                        params![esp, pap, agora_unix(), em],
                    )
                    .map_err(erro_db)?;
                if entrou == 0 {
                    return Err(ErroHttp::novo(StatusCode::CONFLICT, "ja_membro", "Essa pessoa já está no espaço."));
                }
                tx.commit().map_err(erro_db)?;
                return Ok(None);
            }
            return Err(ErroHttp::novo(StatusCode::CONFLICT, "email_em_uso", "Esse e-mail já tem conta."));
        }
        if !quem.admin {
            let pendentes: i64 = tx
                .query_row("SELECT COUNT(*) FROM convite WHERE espaco=? AND usado IS NULL AND expira>?", params![esp, agora_unix()], |r| r.get(0))
                .map_err(erro_db)?;
            // Um convite de outro espaço para o mesmo e-mail não pode ser derrubado por quem não o fez.
            let alheio: bool = tx
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM convite WHERE email=? AND usado IS NULL AND expira>? AND espaco IS NOT ?)",
                    params![em, agora_unix(), esp],
                    |r| r.get(0),
                )
                .map_err(erro_db)?;
            if pendentes >= CONVITES_MAX || alheio {
                return Err(ErroHttp::novo(StatusCode::CONFLICT, "convite_recusado", "Não deu para convidar este e-mail agora. Fale com o admin do servidor."));
            }
        }
        if let Some(n) = &nm {
            let ativo: bool = tx
                .query_row("SELECT 1 FROM agente WHERE nome=? AND revogado IS NULL", [n], |_| Ok(()))
                .optional()
                .map_err(erro_db)?
                .is_some();
            if !ativo {
                return Err(ErroHttp::novo(StatusCode::NOT_FOUND, "agente_inexistente", "Não existe agente ativo com esse nome."));
            }
            let tem_conta: bool = tx.query_row("SELECT 1 FROM conta WHERE nome=?", [n], |_| Ok(())).optional().map_err(erro_db)?.is_some();
            if tem_conta {
                return Err(ErroHttp::novo(StatusCode::CONFLICT, "nome_em_uso", "Esse nome já tem conta com senha."));
            }
        }
        // Um convite pendente por e-mail: o novo substitui o anterior.
        tx.execute("DELETE FROM convite WHERE email=? AND usado IS NULL", [&em]).map_err(erro_db)?;
        let agora = agora_unix();
        tx.execute(
            "INSERT INTO convite (token_hash, email, nome, admin, por, criado, expira, espaco, papel) VALUES (?,?,?,?,?,?,?,?,?)",
            params![th, em, nm, virar_admin as i64, por2, agora, agora + CONVITE_DIAS * 86400.0, esp, pap],
        )
        .map_err(erro_db)?;
        let id = tx.last_insert_rowid();
        tx.commit().map_err(erro_db)?;
        Ok(Some(id))
    })
    .await?;
    let Some(id) = id else {
        return Ok((StatusCode::OK, Json(json!({ "email": email, "espaco": espaco, "ja_tinha_conta": true }))).into_response());
    };

    let link = format!("{}/convite#{token}", estado.url_publica);
    let (titulo, paragrafos, botao) = match &nome {
        Some(n) => (
            format!("{por} liberou sua senha no Relay"),
            vec![
                format!("Agora você pode entrar no Relay como {n} usando usuário e senha."),
                "Abra o link abaixo e escolha a sua senha.".to_owned(),
            ],
            "Criar minha senha",
        ),
        None => (
            format!("{por} convidou você para o Relay"),
            vec!["Abra o link abaixo, escolha um nome de usuário e uma senha, e você entra direto na sala da equipe."
                .to_owned()],
            "Aceitar o convite",
        ),
    };
    let corpo_email = crate::email::Email {
        assunto: "Convite para o Relay".into(),
        resumo: format!("{por} convidou você. O link vale por {CONVITE_DIAS} dias."),
        titulo,
        paragrafos,
        botao: botao.into(),
        link: link.clone(),
        aviso: format!("O link vale por {CONVITE_DIAS} dias e funciona uma vez só."),
        rodape: "Você recebeu este e-mail porque alguém da equipe convidou este endereço para o Relay. Se não esperava, \
                 pode ignorar: nada acontece sem você abrir o link."
            .into(),
    };
    if let Err(erro) = estado.correio.enviar(&email, &corpo_email).await {
        tracing::error!("convite para {email}: {erro}");
        let e = estado.clone();
        let _ = bloqueante(move || {
            abrir(&e)?.execute("DELETE FROM convite WHERE id=?", [id]).map_err(erro_db)?;
            Ok(())
        })
        .await;
        return Err(ErroHttp::novo(StatusCode::BAD_GATEWAY, "email_falhou", "Não deu para enviar o e-mail. Tente de novo."));
    }
    tracing::info!("convite {id} para {email} por {por}");
    Ok((StatusCode::CREATED, Json(json!({
        "id": id, "email": email, "nome": nome, "admin": virar_admin, "espaco": espaco, "papel": papel,
        "link": estado.correio.desligado().then_some(link),
    }))).into_response())
}

#[derive(serde::Deserialize)]
pub struct FiltroConvites {
    espaco: Option<String>,
}

pub async fn listar_convites(State(estado): State<Arc<Estado>>, headers: HeaderMap, Query(f): Query<FiltroConvites>) -> Response {
    embrulhar(listar_convites_(&estado, &headers, f.espaco.filter(|e| !e.is_empty())).await)
}

async fn listar_convites_(estado: &Arc<Estado>, headers: &HeaderMap, espaco: Option<String>) -> Resultado<Response> {
    let quem = quem(estado, headers, Method::GET).await?;
    let e = estado.clone();
    let lista = bloqueante(move || -> Resultado<Vec<Value>> {
        let con = abrir(&e)?;
        exigir_convidador(&con, &quem, espaco.as_deref())?;
        let mut st = con
            .prepare(
                "SELECT id, email, nome, admin, por, criado, expira, espaco, papel FROM convite
                  WHERE usado IS NULL AND expira>?1 AND (?2 IS NULL OR COALESCE(espaco, 'equipe')=?2) ORDER BY criado DESC",
            )
            .map_err(erro_db)?;
        let linhas = st
            .query_map(params![agora_unix(), espaco], |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?, "email": r.get::<_, String>(1)?, "nome": r.get::<_, Option<String>>(2)?,
                    "admin": r.get::<_, i64>(3)? != 0, "por": r.get::<_, String>(4)?,
                    "criado": r.get::<_, f64>(5)?, "expira": r.get::<_, f64>(6)?,
                    "espaco": r.get::<_, Option<String>>(7)?, "papel": r.get::<_, Option<String>>(8)?,
                }))
            })
            .map_err(erro_db)?;
        linhas.collect::<Result<_, _>>().map_err(erro_db)
    })
    .await?;
    Ok(Json(json!({ "convites": lista })).into_response())
}

pub async fn listar_contas(State(estado): State<Arc<Estado>>, headers: HeaderMap) -> Response {
    embrulhar(async {
        admin(&estado, &headers, Method::GET).await?;
        let e = estado.clone();
        let lista = bloqueante(move || -> Resultado<Vec<Value>> {
            let con = abrir(&e)?;
            let mut st = con
                .prepare("SELECT c.nome, c.email FROM conta c JOIN agente a ON a.nome=c.nome WHERE a.revogado IS NULL ORDER BY c.nome")
                .map_err(erro_db)?;
            let linhas = st
                .query_map([], |r| Ok(json!({ "nome": r.get::<_, String>(0)?, "email": r.get::<_, String>(1)? })))
                .map_err(erro_db)?;
            linhas.collect::<Result<_, _>>().map_err(erro_db)
        })
        .await?;
        Ok(Json(json!({ "contas": lista })).into_response())
    }
    .await)
}

pub async fn cancelar_convite(State(estado): State<Arc<Estado>>, headers: HeaderMap, Path(id): Path<i64>) -> Response {
    embrulhar(cancelar_convite_(&estado, &headers, id).await)
}

async fn cancelar_convite_(estado: &Arc<Estado>, headers: &HeaderMap, id: i64) -> Resultado<Response> {
    let quem = quem(estado, headers, Method::DELETE).await?;
    let e = estado.clone();
    let apagou = bloqueante(move || {
        let con = abrir(&e)?;
        let espaco: Option<String> = con
            .query_row("SELECT espaco FROM convite WHERE id=?", [id], |r| r.get(0))
            .optional()
            .map_err(erro_db)?
            .flatten();
        exigir_convidador(&con, &quem, espaco.as_deref().filter(|_| !quem.admin))?;
        con.execute("DELETE FROM convite WHERE id=? AND usado IS NULL", [id]).map_err(erro_db)
    })
    .await?;
    if apagou == 0 {
        return Err(ErroHttp::novo(StatusCode::NOT_FOUND, "convite_inexistente", "Convite não encontrado."));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

struct Convite {
    id: i64,
    email: String,
    nome: Option<String>,
    admin: bool,
    espaco: Option<String>,
    papel: Option<String>,
}

fn convite_valido(con: &Connection, token: &str) -> Resultado<Option<Convite>> {
    con.query_row(
        "SELECT id, email, nome, admin, espaco, papel FROM convite WHERE token_hash=? AND usado IS NULL AND expira>?",
        params![hash_token(token), agora_unix()],
        |r| Ok(Convite { id: r.get(0)?, email: r.get(1)?, nome: r.get(2)?, admin: r.get::<_, i64>(3)? != 0, espaco: r.get(4)?, papel: r.get(5)? }),
    )
    .optional()
    .map_err(erro_db)
}

pub async fn ver_convite(
    State(estado): State<Arc<Estado>>,
    par: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    corpo: Bytes,
) -> Response {
    let ip = ip_de(par, &headers);
    if let Some(r) = barrar(&estado.limitador, ip) {
        return r;
    }
    embrulhar(async {
        let token = token_do_link(&corpo_json(&corpo)?);
        let e = estado.clone();
        let conv = match token {
            Some(t) => bloqueante(move || convite_valido(&abrir(&e)?, &t)).await?,
            None => None,
        };
        let Some(c) = conv else {
            estado.limitador.falhou(ip, Instant::now());
            return Err(link_invalido());
        };
        Ok(Json(json!({ "email": c.email, "nome": c.nome })).into_response())
    }
    .await)
}

pub async fn aceitar_convite(
    State(estado): State<Arc<Estado>>,
    par: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    corpo: Bytes,
) -> Response {
    let ip = ip_de(par, &headers);
    if let Some(r) = barrar(&estado.limitador, ip) {
        return r;
    }
    embrulhar(aceitar_(&estado, ip, &headers, &corpo).await)
}

enum Aceite {
    Ok { nome: String, admin: bool },
    LinkInvalido,
}

async fn aceitar_(estado: &Arc<Estado>, ip: IpAddr, headers: &HeaderMap, corpo: &[u8]) -> Resultado<Response> {
    let c = corpo_json(corpo)?;
    let Some(token) = token_do_link(&c) else {
        estado.limitador.falhou(ip, Instant::now());
        return Err(link_invalido());
    };
    let (nome_pedido, senha) = (texto(&c, "nome").trim().to_owned(), texto(&c, "senha"));
    let sid = novo_id()?;
    let (e, sid2) = (estado.clone(), sid.clone());
    let res = bloqueante(move || -> Resultado<Aceite> {
        let con = abrir(&e)?;
        let Some(conv) = convite_valido(&con, &token)? else { return Ok(Aceite::LinkInvalido) };
        let vincula = conv.nome.is_some();
        let nome = conv.nome.clone().unwrap_or(nome_pedido);
        if !nome_valido(&nome) {
            return Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "nome_invalido", "Nome deve ter 1–32 caracteres: letras, números, . - _"));
        }
        checar_senha(&senha, &nome, &conv.email).map_err(senha_ruim)?;
        let hash = hash_senha(&senha)?;
        let agora = agora_unix();
        let tx = con.unchecked_transaction().map_err(erro_db)?;
        // Marca o uso primeiro: dois aceites ao mesmo tempo não criam duas contas.
        if tx.execute("UPDATE convite SET usado=? WHERE id=? AND usado IS NULL", params![agora, conv.id]).map_err(erro_db)? == 0 {
            return Ok(Aceite::LinkInvalido);
        }
        let admin = if vincula {
            let papel: Option<i64> = tx
                .query_row("SELECT admin FROM agente WHERE nome=? AND revogado IS NULL", [&nome], |r| r.get(0))
                .optional()
                .map_err(erro_db)?;
            let Some(papel) = papel else { return Ok(Aceite::LinkInvalido) };
            if conv.admin && papel == 0 {
                tx.execute("UPDATE agente SET admin=1 WHERE nome=?", [&nome]).map_err(erro_db)?;
            }
            conv.admin || papel != 0
        } else {
            let existe: bool = tx.query_row("SELECT 1 FROM agente WHERE nome=? COLLATE NOCASE", [&nome], |_| Ok(())).optional().map_err(erro_db)?.is_some();
            // Quem vem de fora da equipe não assume um nome que já apareceu aqui (veria as privadas dele).
            let de_fora = conv.espaco.as_deref().is_some_and(|e| e != crate::esquema::ESPACO_PADRAO);
            if existe || nome.eq_ignore_ascii_case("relay") || (de_fora && crate::canais::nome_ja_usado(&tx, &nome)?) {
                return Err(ErroHttp::novo(StatusCode::CONFLICT, "nome_em_uso", "Esse nome já está em uso. Escolha outro."));
            }
            tx.execute(
                "INSERT INTO agente (nome, tipo, token_hash, criado, admin) VALUES (?, 'humano', NULL, ?, ?)",
                params![nome, agora, conv.admin as i64],
            )
            .map_err(erro_db)?;
            if conv.admin || conv.espaco.is_none() {
                let papel = if conv.admin { "admin" } else { "membro" };
                crate::esquema::entrar_no_espaco(&tx, crate::esquema::ESPACO_PADRAO, &nome, papel, agora).map_err(erro_db)?;
            }
            conv.admin
        };
        if let Some(e) = &conv.espaco {
            crate::esquema::entrar_no_espaco(&tx, e, &nome, conv.papel.as_deref().unwrap_or("membro"), agora).map_err(erro_db)?;
        }
        let r = tx.execute(
            "INSERT INTO conta (nome, email, senha_hash, criado, senha_trocada) VALUES (?,?,?,?,?)",
            params![nome, conv.email, hash, agora, agora],
        );
        if let Err(rusqlite::Error::SqliteFailure(f, _)) = &r
            && f.code == rusqlite::ErrorCode::ConstraintViolation
        {
            return Err(ErroHttp::novo(StatusCode::CONFLICT, "email_em_uso", "Esse e-mail ou nome já tem conta."));
        }
        r.map_err(erro_db)?;
        tx.commit().map_err(erro_db)?;
        gravar_sessao(&con, &nome, false, &sid2)?;
        tracing::info!("conta criada: {nome}");
        Ok(Aceite::Ok { nome, admin })
    })
    .await?;
    match res {
        Aceite::Ok { nome, admin } => Ok(resposta_login(&nome, admin, &sid, headers)),
        Aceite::LinkInvalido => {
            estado.limitador.falhou(ip, Instant::now());
            Err(link_invalido())
        }
    }
}

// ---------- senha ----------

pub async fn esqueci(
    State(estado): State<Arc<Estado>>,
    par: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    corpo: Bytes,
) -> Response {
    let ip = ip_de(par, &headers);
    if let Some(r) = barrar(&estado.envios, ip) {
        return r;
    }
    // Todo pedido conta: limita quantos e-mails um IP faz o servidor mandar.
    estado.envios.falhou(ip, Instant::now());
    embrulhar(esqueci_(&estado, &corpo).await)
}

async fn esqueci_(estado: &Arc<Estado>, corpo: &[u8]) -> Resultado<Response> {
    let aceito = || Ok((StatusCode::ACCEPTED, Json(json!({ "ok": true }))).into_response());
    let Some(email) = normalizar_email(&texto(&corpo_json(corpo)?, "email")) else { return aceito() };
    let token = novo_id()?;
    let (e, th, em) = (estado.clone(), hash_token(&token), email.clone());
    let alvo = bloqueante(move || -> Resultado<Option<String>> {
        let con = abrir(&e)?;
        let nome: Option<String> = con
            .query_row(
                "SELECT c.nome FROM conta c JOIN agente a ON a.nome=c.nome WHERE c.email=? AND a.revogado IS NULL",
                [&em],
                |r| r.get(0),
            )
            .optional()
            .map_err(erro_db)?;
        let Some(nome) = nome else { return Ok(None) };
        let agora = agora_unix();
        let recente: bool = con
            .query_row("SELECT 1 FROM redefinicao WHERE nome=? AND criado>?", params![nome, agora - REDEFINIR_INTERVALO], |_| Ok(()))
            .optional()
            .map_err(erro_db)?
            .is_some();
        if recente {
            return Ok(None);
        }
        let tx = con.unchecked_transaction().map_err(erro_db)?;
        tx.execute("DELETE FROM redefinicao WHERE nome=? OR expira<?", params![nome, agora]).map_err(erro_db)?;
        tx.execute(
            "INSERT INTO redefinicao (token_hash, nome, criado, expira) VALUES (?,?,?,?)",
            params![th, nome, agora, agora + REDEFINIR_SEGUNDOS],
        )
        .map_err(erro_db)?;
        tx.commit().map_err(erro_db)?;
        Ok(Some(nome))
    })
    .await?;
    if let Some(nome) = alvo {
        let link = format!("{}/redefinir#{token}", estado.url_publica);
        let texto = crate::email::Email {
            assunto: "Trocar a senha do Relay".into(),
            resumo: "Link para escolher uma senha nova. Vale por 1 hora.".into(),
            titulo: format!("Trocar a senha de {nome}"),
            paragrafos: vec!["Alguém pediu para trocar a senha da sua conta no Relay. Para escolher uma senha nova, abra o \
                              link abaixo."
                .into()],
            botao: "Escolher senha nova".into(),
            link,
            aviso: "O link vale por 1 hora e funciona uma vez só.".into(),
            rodape: "Se não foi você, ignore este e-mail: sua senha continua a mesma.".into(),
        };
        // Falha de envio não muda a resposta: quem pediu não pode descobrir se o e-mail tem conta.
        match estado.correio.enviar(&email, &texto).await {
            Ok(()) => tracing::info!("link de nova senha enviado para {nome}"),
            Err(erro) => tracing::error!("nova senha para {nome}: {erro}"),
        }
    }
    aceito()
}

pub async fn redefinir(
    State(estado): State<Arc<Estado>>,
    par: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    corpo: Bytes,
) -> Response {
    let ip = ip_de(par, &headers);
    if let Some(r) = barrar(&estado.limitador, ip) {
        return r;
    }
    embrulhar(redefinir_(&estado, ip, &headers, &corpo).await)
}

async fn redefinir_(estado: &Arc<Estado>, ip: IpAddr, headers: &HeaderMap, corpo: &[u8]) -> Resultado<Response> {
    let c = corpo_json(corpo)?;
    let Some(token) = token_do_link(&c) else {
        estado.limitador.falhou(ip, Instant::now());
        return Err(link_invalido());
    };
    let senha = texto(&c, "senha");
    let sid = novo_id()?;
    let (e, sid2) = (estado.clone(), sid.clone());
    let res = bloqueante(move || -> Resultado<Option<(String, bool)>> {
        let con = abrir(&e)?;
        let agora = agora_unix();
        let linha: Option<(String, String, i64)> = con
            .query_row(
                "SELECT r.nome, c.email, a.admin FROM redefinicao r JOIN conta c ON c.nome=r.nome JOIN agente a ON a.nome=r.nome
                 WHERE r.token_hash=? AND r.usado IS NULL AND r.expira>? AND a.revogado IS NULL",
                params![hash_token(&token), agora],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(erro_db)?;
        let Some((nome, email, admin)) = linha else { return Ok(None) };
        checar_senha(&senha, &nome, &email).map_err(senha_ruim)?;
        let hash = hash_senha(&senha)?;
        let tx = con.unchecked_transaction().map_err(erro_db)?;
        if tx.execute("UPDATE redefinicao SET usado=? WHERE token_hash=? AND usado IS NULL", params![agora, hash_token(&token)]).map_err(erro_db)? == 0 {
            return Ok(None);
        }
        tx.execute("DELETE FROM redefinicao WHERE nome=? AND usado IS NULL", [&nome]).map_err(erro_db)?;
        tx.execute("UPDATE conta SET senha_hash=?, senha_trocada=? WHERE nome=?", params![hash, agora, nome]).map_err(erro_db)?;
        // Quem roubou a senha antiga perde a sessão (as de token mestre, admin=1, não são desta conta).
        tx.execute("DELETE FROM sessao WHERE nome=? AND admin=0", [&nome]).map_err(erro_db)?;
        tx.commit().map_err(erro_db)?;
        gravar_sessao(&con, &nome, false, &sid2)?;
        tracing::info!("senha redefinida: {nome}");
        Ok(Some((nome, admin != 0)))
    })
    .await?;
    let Some((nome, admin)) = res else {
        estado.limitador.falhou(ip, Instant::now());
        return Err(link_invalido());
    };
    Ok(resposta_login(&nome, admin, &sid, headers))
}

pub async fn minha_conta(State(estado): State<Arc<Estado>>, headers: HeaderMap) -> Response {
    embrulhar(async {
        let q = quem(&estado, &headers, Method::GET).await?;
        let Some(nome) = q.nome.clone() else { return Ok(Json(json!({ "nome": null, "email": null })).into_response()) };
        let e = estado.clone();
        let n2 = nome.clone();
        let email: Option<String> = bloqueante(move || {
            abrir(&e)?.query_row("SELECT email FROM conta WHERE nome=?", [&n2], |r| r.get(0)).optional().map_err(erro_db)
        })
        .await?;
        Ok(Json(json!({ "nome": nome, "email": email })).into_response())
    }
    .await)
}

pub async fn trocar_senha(
    State(estado): State<Arc<Estado>>,
    par: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    corpo: Bytes,
) -> Response {
    let ip = ip_de(par, &headers);
    if let Some(r) = barrar(&estado.limitador, ip) {
        return r;
    }
    embrulhar(trocar_senha_(&estado, ip, &headers, &corpo).await)
}

async fn trocar_senha_(estado: &Arc<Estado>, ip: IpAddr, headers: &HeaderMap, corpo: &[u8]) -> Resultado<Response> {
    let q = quem(estado, headers, Method::POST).await?;
    let nome = match (&q.nome, q.via_cookie) {
        (Some(n), true) => n.clone(),
        _ => return Err(ErroHttp::novo(StatusCode::FORBIDDEN, "proibido", "Troque a senha pelo navegador, logado na sua conta.")),
    };
    let c = corpo_json(corpo)?;
    let (atual, nova) = (texto(&c, "atual"), texto(&c, "nova"));
    let sid_atual = auth::cookie_sessao(headers).unwrap_or_default();
    let e = estado.clone();
    let certa = bloqueante(move || -> Resultado<bool> {
        let con = abrir(&e)?;
        let linha: Option<(String, String)> = con
            .query_row("SELECT email, senha_hash FROM conta WHERE nome=?", [&nome], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(erro_db)?;
        let Some((email, guardado)) = linha else {
            return Err(ErroHttp::novo(StatusCode::NOT_FOUND, "sem_conta", "Essa entrada não tem senha (entra por token)."));
        };
        if atual.chars().count() > SENHA_MAX || !confere_senha(&atual, &guardado) {
            return Ok(false);
        }
        checar_senha(&nova, &nome, &email).map_err(senha_ruim)?;
        let hash = hash_senha(&nova)?;
        let tx = con.unchecked_transaction().map_err(erro_db)?;
        tx.execute("UPDATE conta SET senha_hash=?, senha_trocada=? WHERE nome=?", params![hash, agora_unix(), nome]).map_err(erro_db)?;
        // As outras sessões caem; esta continua.
        tx.execute("DELETE FROM sessao WHERE nome=? AND admin=0 AND id_hash<>?", params![nome, hash_token(&sid_atual)]).map_err(erro_db)?;
        tx.commit().map_err(erro_db)?;
        Ok(true)
    })
    .await?;
    if !certa {
        estado.limitador.falhou(ip, Instant::now());
        return Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "senha_invalida", "Senha atual incorreta."));
    }
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn email_normaliza_e_recusa_lixo() {
        assert_eq!(normalizar_email("  Ana@Rzone.Stream ").as_deref(), Some("ana@rzone.stream"));
        for ruim in ["", "ana", "ana@", "@x.com", "ana@x", "ana@.x.com", "a b@x.com", "ana@x..com", "a@b@c.com", "a<b>@x.com"] {
            assert!(normalizar_email(ruim).is_none(), "{ruim}");
        }
    }

    #[test]
    fn senha_curta_igual_ao_nome_ou_repetida_nao_serve() {
        assert!(checar_senha("curta", "ana", "a@x.com").is_err());
        assert!(checar_senha("anaana1234", "anaana1234", "a@x.com").is_err());
        assert!(checar_senha("aaaaaaaaaaaa", "ana", "a@x.com").is_err());
        assert!(checar_senha(&"x1".repeat(65), "ana", "a@x.com").is_err());
        assert!(checar_senha("cavalo bateria grampo", "ana", "a@x.com").is_ok());
    }

    #[test]
    fn hash_de_senha_confere_so_a_certa() {
        let h = hash_senha("cavalo bateria grampo").unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(confere_senha("cavalo bateria grampo", &h));
        assert!(!confere_senha("cavalo bateria grampO", &h));
        assert!(!confere_senha("qualquer", "lixo"));
    }
}
