//! relay-api: o pedaço do relay que já roda em Rust.
//!
//! Convive com o relay_server.py: o proxy (Caddy na VPS, Vite em dev) manda para cá só as rotas já migradas
//! (hoje: `/chamadas*`, o login `/sessao`, as contas com senha `/conta*`, `/pilha*`, `GET /arquivos`,
//! `GET /arquivos/{id}/info`, `/espacos*`, `/canais*`, `/agentes/{nome}/escopos`, `/salas`, `/mensagens*`, `/digitando`
//! e `/leituras`); o resto segue no Python. Os dois leem o mesmo relay.sqlite, então token, sessão e cookie valem igual
//! nos dois; o que o Python escreve acorda o SSE daqui pelo vigia de `PRAGMA data_version` (tempo_real.rs). Rotas migram uma a uma, conferidas pela suíte de contrato (tests/contrato).

mod acesso;
mod arquivos;
mod canais;
mod auth;
mod chamadas;
mod comum;
mod contas;
mod correio;
mod email;
mod erro;
mod esquema;
mod livekit;
mod mensagens;
mod pilha;
mod sessao;
mod tempo_real;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::http::{header, HeaderValue};
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use serde_json::json;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::set_header::SetResponseHeaderLayer;
use tower_http::timeout::TimeoutLayer;

use crate::erro::ErroHttp;

pub struct Estado {
    pub db: PathBuf,
    pub token_mestre: String,
    pub livekit: livekit::LiveKit,
    pub livekit_publica: String,
    /// relay_server.py, para mensagens de sistema na sala (ele é quem notifica o SSE).
    pub relay_py: Option<String>,
    /// Chamadas em andamento (para avisar início e fim uma vez só). Some num restart: no pior caso, repete um aviso.
    pub chamadas: Mutex<HashMap<String, chamadas::EmCurso>>,
    /// Tentativas erradas de login por IP.
    pub limitador: sessao::Limitador,
    /// Pedidos que mandam e-mail (senha esquecida) por IP.
    pub envios: sessao::Limitador,
    pub correio: correio::Correio,
    /// Endereço do web nos links dos e-mails (nunca o `Host` do pedido, que o cliente escolhe).
    pub url_publica: String,
    /// `RELAY_CANAL_PRIVADO=1` libera criar canal privado (só depois da trava do relay_server.py em produção).
    pub canal_privado: bool,
    /// Long-poll, SSE e "digitando" (as rotas de mensagem vieram do Python na Fase 0, PR 4).
    pub tempo_real: Arc<tempo_real::TempoReal>,
    /// Pasta dos anexos (a mesma do Python): apagar mensagem apaga os arquivos dela.
    pub pasta_arquivos: PathBuf,
    /// Serviço de transcrição (transcricao/escriba.py), só em 127.0.0.1. Sem ele, ligar a transcrição dá 503.
    pub escriba: Option<String>,
    http: reqwest::Client,
}

impl Estado {
    /// Pede ao escriba que entre na chamada da sala. Ele mesmo segue os metadados da sala: sai (e gera a ata)
    /// quando a transcrição é desligada ou quando só ele sobra na chamada.
    pub async fn chamar_escriba(&self, sala: &str) -> Result<(), String> {
        let Some(base) = &self.escriba else { return Err("escriba não configurado".into()) };
        let r = self.http.post(format!("{base}/entrar")).bearer_auth(&self.token_mestre)
            .json(&json!({ "sala": sala })).send().await.map_err(|e| e.to_string())?;
        if r.status().is_success() { Ok(()) } else { Err(format!("escriba respondeu {}", r.status())) }
    }

    /// Acorda o SSE do relay_server.py depois de uma escrita feita aqui (o evento já está no banco; sem isto,
    /// chegaria na próxima volta do SSE, em até 15 s).
    pub async fn notificar(&self) {
        let Some(base) = &self.relay_py else { return };
        if let Err(e) = self.http.post(format!("{base}/interno/notificar")).bearer_auth(&self.token_mestre).send().await {
            tracing::warn!("notificar o relay: {e}");
        }
    }

    pub async fn avisar_sala(&self, sala: &str, texto: &str) {
        let Some(base) = &self.relay_py else { return };
        let corpo = json!({ "sala": sala, "de": "relay", "texto": texto });
        let r = self.http.post(format!("{base}/mensagens")).bearer_auth(&self.token_mestre).json(&corpo).send().await;
        match r {
            Ok(r) if r.status().is_success() => {}
            Ok(r) => tracing::warn!("aviso na sala {sala}: relay respondeu {}", r.status()),
            Err(e) => tracing::warn!("aviso na sala {sala}: {e}"),
        }
    }
}

fn env(nome: &str, padrao: &str) -> String {
    std::env::var(nome).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| padrao.to_owned())
}

pub fn rotas(estado: Arc<Estado>) -> Router {
    // Sem LiveKit configurado, as rotas de chamada nem existem: 404 `rota`, e o web esconde o botão.
    let chamadas = Router::new()
        .route("/chamadas", get(chamadas::listar))
        .route("/chamadas/{sala}", get(chamadas::ver))
        .route("/chamadas/{sala}/entrar", post(chamadas::entrar))
        .route("/chamadas/{sala}/transcricao", post(chamadas::transcricao))
        .route("/chamadas/webhook", post(chamadas::webhook));
    let normais = Router::new()
        .route("/chamadas/saude", get(|| async { Json(json!({ "ok": true, "servico": "relay-api", "versao": env!("CARGO_PKG_VERSION") })) }))
        .merge(if estado.livekit.ligado() { chamadas } else { Router::new() })
        .route("/sessao", post(sessao::entrar).delete(sessao::sair))
        .route("/conta", get(contas::minha_conta))
        .route("/conta/senha", post(contas::trocar_senha))
        .route("/conta/esqueci", post(contas::esqueci))
        .route("/conta/redefinir", post(contas::redefinir))
        .route("/conta/convite", post(contas::ver_convite))
        .route("/conta/convite/aceitar", post(contas::aceitar_convite))
        .route("/conta/convites", post(contas::convidar).get(contas::listar_convites))
        .route("/conta/convites/{id}", delete(contas::cancelar_convite))
        .route("/conta/contas", get(contas::listar_contas))
        .route("/pilha", get(pilha::ver))
        .route("/pilha/mover", post(pilha::mover))
        .route("/pilha/proxima", post(pilha::proxima))
        .route("/arquivos", get(arquivos::da_sala))
        .route("/arquivos/{id}/info", get(arquivos::info))
        .route("/espacos", get(canais::espacos).post(canais::espaco_criar))
        .route("/espacos/{id}", patch(canais::espaco_renomear))
        .route("/espacos/{id}/agentes", get(canais::agentes_meus).post(canais::agente_criar))
        .route("/espacos/{id}/agentes/{nome}", delete(canais::agente_revogar))
        .route("/espacos/{id}/membros", get(canais::espaco_membros).post(canais::espaco_por))
        .route("/espacos/{id}/membros/{nome}", patch(canais::espaco_mudar).delete(canais::espaco_tirar))
        .route("/canais", get(canais::canais).post(canais::canal_criar))
        .route("/canais/{nome}", get(canais::canal_ver).patch(canais::canal_alterar))
        .route("/canais/{nome}/membros", get(canais::canal_membros).post(canais::canal_por))
        .route("/canais/{nome}/membros/{membro}", delete(canais::canal_tirar))
        .route("/agentes/{nome}/escopos", get(canais::escopos_ver).put(canais::escopos_definir))
        .layer(RequestBodyLimitLayer::new(16 * 1024))
        .layer(TimeoutLayer::with_status_code(axum::http::StatusCode::GATEWAY_TIMEOUT, Duration::from_secs(15)));
    // Mensagens: corpo de até 64 KB (o handler devolve o 413 do contrato) e sem o teto de 15 s, porque o
    // long-poll espera até 300 s e o SSE fica aberto até 30 min.
    let mensagens = mensagens::rotas()
        .layer(axum::extract::DefaultBodyLimit::disable())
        .layer(RequestBodyLimitLayer::new(256 * 1024));
    normais
        .merge(mensagens)
        .fallback(|m: axum::http::Method, u: axum::http::Uri| async move {
            ErroHttp::novo(axum::http::StatusCode::NOT_FOUND, "rota", format!("Rota {m} {} não existe.", u.path()))
        })
        .layer(SetResponseHeaderLayer::overriding(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")))
        .with_state(estado)
}

/// `relay-api convite-admin <email>`: imprime o link do primeiro admin (ou de um novo, se alguém perdeu o acesso).
/// Só quem já tem acesso ao servidor roda isto; o link vale 7 dias e funciona uma vez.
fn comando_unico(estado: &Estado, comando: &str) -> i32 {
    let email = std::env::args().nth(2).unwrap_or_default();
    if comando != "convite-admin" || email.is_empty() {
        eprintln!("uso: relay-api convite-admin <email>");
        return 2;
    }
    match contas::convite_de_admin(estado, &email) {
        Ok(link) => {
            println!("{link}");
            0
        }
        Err(motivo) => {
            eprintln!("{motivo}");
            1
        }
    }
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "relay_api=info".into()))
        .init();

    let token_mestre = env("RELAY_TOKEN", "");
    let endereco: SocketAddr = env("RELAY_API_ENDERECO", "127.0.0.1:8791").parse().expect("RELAY_API_ENDERECO inválido");
    if !endereco.ip().is_loopback() && token_mestre.is_empty() {
        eprintln!("defina RELAY_TOKEN para expor fora do localhost");
        std::process::exit(2);
    }
    let estado = Arc::new(Estado {
        db: PathBuf::from(env("RELAY_DB", "relay.sqlite")),
        token_mestre,
        livekit: livekit::LiveKit::novo(
            env("LIVEKIT_URL", "http://127.0.0.1:7880"),
            env("LIVEKIT_API_KEY", ""),
            env("LIVEKIT_API_SECRET", ""),
        ),
        livekit_publica: env("LIVEKIT_URL_PUBLICA", "/lk"),
        relay_py: std::env::var("RELAY_PY_URL").ok().filter(|v| !v.is_empty()).map(|v| v.trim_end_matches('/').to_owned()),
        chamadas: Mutex::new(HashMap::new()),
        limitador: sessao::Limitador::padrao(),
        envios: sessao::Limitador::novo(5, Duration::from_secs(3600), Duration::from_secs(3600)),
        correio: correio::Correio::do_ambiente().unwrap_or_else(|e| {
            eprintln!("e-mail: {e}");
            std::process::exit(2)
        }),
        canal_privado: env("RELAY_CANAL_PRIVADO", "0") == "1",
        tempo_real: Arc::new(tempo_real::TempoReal::novo(env("RELAY_MAX_ESPERAS", "64").parse().unwrap_or(64))),
        pasta_arquivos: PathBuf::from(env("RELAY_ARQUIVOS", "arquivos")),
        url_publica: env("RELAY_URL_PUBLICA", "http://127.0.0.1:5173").trim_end_matches('/').to_owned(),
        escriba: std::env::var("RELAY_ESCRIBA_URL").ok().filter(|v| !v.is_empty()).map(|v| v.trim_end_matches('/').to_owned()),
        http: reqwest::Client::builder().timeout(Duration::from_secs(5)).build().expect("cliente HTTP"),
    });
    if !estado.db.exists() {
        eprintln!("banco não encontrado: {} (o relay_server.py cria e migra o esquema)", estado.db.display());
        std::process::exit(2);
    }
    if let Err(e) = contas::migrar(&estado.db) {
        eprintln!("criar tabelas de conta: {e}");
        std::process::exit(2);
    }
    if let Err(e) = esquema::migrar(&estado.db) {
        eprintln!("migrar esquema (espaços e canais): {e}");
        std::process::exit(2);
    }

    if let Some(comando) = std::env::args().nth(1) {
        std::process::exit(comando_unico(&estado, &comando));
    }

    estado.tempo_real.vigiar(estado.db.clone());

    let ouvinte = tokio::net::TcpListener::bind(endereco).await.expect("abrir porta");
    tracing::info!("relay-api em http://{endereco} (LiveKit {})", estado.livekit.url_interna);
    axum::serve(ouvinte, rotas(estado).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .expect("servidor");
}
