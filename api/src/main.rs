//! relay-api: o pedaço do relay que já roda em Rust.
//!
//! Convive com o relay_server.py: o proxy (Caddy na VPS, Vite em dev) manda para cá só as rotas já migradas
//! (hoje: `/chamadas*`, `/pilha*`, `GET /arquivos` e `GET /arquivos/{id}/info`); o resto segue no Python. Os dois leem o mesmo relay.sqlite, então token, sessão e
//! cookie valem igual nos dois. Rotas migram uma a uma, conferidas pela suíte de contrato (tests/contrato).

mod arquivos;
mod auth;
mod chamadas;
mod comum;
mod erro;
mod livekit;
mod pilha;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::routing::{get, post};
use axum::{Json, Router};
use serde_json::json;
use tower_http::limit::RequestBodyLimitLayer;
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

fn obrigatoria(nome: &str) -> String {
    std::env::var(nome).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| {
        eprintln!("defina {nome}");
        std::process::exit(2)
    })
}

pub fn rotas(estado: Arc<Estado>) -> Router {
    Router::new()
        .route("/chamadas/saude", get(|| async { Json(json!({ "ok": true, "servico": "relay-api", "versao": env!("CARGO_PKG_VERSION") })) }))
        .route("/chamadas", get(chamadas::listar))
        .route("/chamadas/{sala}", get(chamadas::ver))
        .route("/chamadas/{sala}/entrar", post(chamadas::entrar))
        .route("/chamadas/{sala}/transcricao", post(chamadas::transcricao))
        .route("/chamadas/webhook", post(chamadas::webhook))
        .route("/pilha", get(pilha::ver))
        .route("/pilha/mover", post(pilha::mover))
        .route("/pilha/proxima", post(pilha::proxima))
        .route("/arquivos", get(arquivos::da_sala))
        .route("/arquivos/{id}/info", get(arquivos::info))
        .fallback(|m: axum::http::Method, u: axum::http::Uri| async move {
            ErroHttp::novo(axum::http::StatusCode::NOT_FOUND, "rota", format!("Rota {m} {} não existe.", u.path()))
        })
        .layer(RequestBodyLimitLayer::new(16 * 1024))
        .layer(TimeoutLayer::with_status_code(axum::http::StatusCode::GATEWAY_TIMEOUT, Duration::from_secs(15)))
        .with_state(estado)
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
            obrigatoria("LIVEKIT_API_KEY"),
            obrigatoria("LIVEKIT_API_SECRET"),
        ),
        livekit_publica: env("LIVEKIT_URL_PUBLICA", "/lk"),
        relay_py: std::env::var("RELAY_PY_URL").ok().filter(|v| !v.is_empty()).map(|v| v.trim_end_matches('/').to_owned()),
        chamadas: Mutex::new(HashMap::new()),
        escriba: std::env::var("RELAY_ESCRIBA_URL").ok().filter(|v| !v.is_empty()).map(|v| v.trim_end_matches('/').to_owned()),
        http: reqwest::Client::builder().timeout(Duration::from_secs(5)).build().expect("cliente HTTP"),
    });
    if !estado.db.exists() {
        eprintln!("banco não encontrado: {} (o relay_server.py cria e migra o esquema)", estado.db.display());
        std::process::exit(2);
    }

    let ouvinte = tokio::net::TcpListener::bind(endereco).await.expect("abrir porta");
    tracing::info!("relay-api em http://{endereco} (LiveKit {})", estado.livekit.url_interna);
    axum::serve(ouvinte, rotas(estado))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
        .expect("servidor");
}
