//! Escriba: a transcrição das chamadas do relay.
//!
//! Quando alguém liga a transcrição, o servidor do relay marca isso nos metadados da sala do LiveKit e pede
//! `POST /entrar {"sala"}` aqui, com o Bearer dos dois. O escriba entra na chamada como participante e grava as falas de
//! cada microfone; ao sair, transcreve (na GPU, se houver, ou com o whisper-cli), publica a ata na sala e apaga o áudio.
//! `GET /saude` diz o que está gravando e quantas atas esperam na fila.

mod ata;
mod audio;
mod chamada;
mod corte;
mod fila;
mod gpu;
mod whisper;

use std::collections::BTreeMap;
use std::io::IsTerminal;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use jiff::tz::TimeZone;
use serde::Deserialize;
use serde_json::{json, Value};
use subtle::ConstantTimeEq;
use tokio::signal::unix::{signal, SignalKind};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

use fila::Fila;
use gpu::Gpu;
use whisper::Whisper;

type Resultado<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

/// O `docker stop` espera 10 s antes de matar.
const TEMPO_PARA_SAIR: Duration = Duration::from_secs(8);
/// O WebRTC escreve centenas de linhas por chamada, com os endereços de rede: dele, só o que pedirem em `RUST_LOG`.
const LOG: &str = "relay_escriba=info,livekit=warn,livekit_signaling=error";

struct Escriba {
    livekit: String,
    chave: String,
    segredo: String,
    relay: String,
    /// O mesmo token vale para chamar o escriba e para ele publicar no relay.
    token: String,
    http: reqwest::Client,
    /// Uma pasta por chamada, até a ata sair.
    dados: PathBuf,
    /// RMS (amostras de 16 bits) acima do qual o som do microfone é voz.
    limiar: f64,
    fuso: TimeZone,
    motor: Whisper,
    /// Modelo maior e resumo, quando configurada.
    gpu: Option<Gpu>,
    fila: Fila,
    audio: audio::ControleAudio,
    sessoes: Mutex<BTreeMap<String, JoinHandle<()>>>,
    /// Cada sessão guarda um receptor até ter saído da chamada.
    parar: watch::Sender<bool>,
}

impl Escriba {
    fn do_ambiente() -> Resultado<Self> {
        let [chave, segredo, token] = ["LIVEKIT_API_KEY", "LIVEKIT_API_SECRET", "RELAY_TOKEN"].map(|nome| env(nome, ""));
        if [&chave, &segredo, &token].iter().any(|v| v.is_empty()) {
            return Err("defina LIVEKIT_API_KEY, LIVEKIT_API_SECRET e RELAY_TOKEN".into());
        }
        let http = reqwest::Client::builder().timeout(Duration::from_secs(30)).build()?;
        Ok(Self {
            livekit: env("LIVEKIT_URL", "ws://127.0.0.1:7880"),
            chave,
            segredo,
            relay: env("RELAY_URL", "http://127.0.0.1:8791").trim_end_matches('/').to_owned(),
            token,
            dados: env("ESCRIBA_DADOS", "/dados").into(),
            limiar: env("ESCRIBA_LIMIAR", "300").parse().map_err(|e| format!("ESCRIBA_LIMIAR: {e}"))?,
            fuso: TimeZone::system(),
            motor: Whisper::do_ambiente()?,
            gpu: Gpu::do_ambiente(&http)?,
            http,
            fila: Fila::default(),
            audio: audio::ControleAudio::do_ambiente()?,
            sessoes: Mutex::default(),
            parar: watch::Sender::new(false),
        })
    }

    /// Um POST ao relay.
    async fn postar(&self, rota: &str, corpo: Value) -> Resultado<()> {
        let pedido = self.http.post(format!("{}{rota}", self.relay)).bearer_auth(&self.token).json(&corpo);
        pedido.send().await?.error_for_status()?;
        Ok(())
    }

    fn sessoes(&self) -> MutexGuard<'_, BTreeMap<String, JoinHandle<()>>> {
        self.sessoes.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Variável de ambiente; vazia vale como ausente.
fn env(nome: &str, padrao: &str) -> String {
    std::env::var(nome).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| padrao.to_owned())
}

/// Segundos desde a época.
fn agora() -> f64 {
    SystemTime::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs_f64()
}

/// O que pode aparecer em nome de sala e em nome de arquivo.
fn caractere_simples(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '-')
}

#[derive(Deserialize)]
struct Pedido {
    sala: String,
}

async fn entrar(State(escriba): State<Arc<Escriba>>, cabecalhos: HeaderMap, corpo: Bytes) -> (StatusCode, Json<Value>) {
    let autorizacao = cabecalhos.get(header::AUTHORIZATION).map_or(&b""[..], |v| v.as_bytes());
    if !bool::from(autorizacao.ct_eq(format!("Bearer {}", escriba.token).as_bytes())) {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "erro": "token" })));
    }
    let Some(sala) = sala_pedida(&corpo) else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "erro": "sala" })));
    };
    let mut sessoes = escriba.sessoes();
    if sessoes.get(&sala).is_some_and(|s| !s.is_finished()) {
        return (StatusCode::OK, Json(json!({ "sala": sala, "ja_estava": true })));
    }
    let resposta = json!({ "sala": sala, "ja_estava": false });
    let sessao = {
        let (escriba, sala) = (escriba.clone(), sala.clone());
        async move {
            if let Err(e) = chamada::participar(&escriba, &sala).await {
                error!("{sala}: a transcrição falhou: {e}");
            }
        }
    };
    sessoes.insert(sala, tokio::spawn(sessao));
    (StatusCode::ACCEPTED, Json(resposta))
}

fn sala_pedida(corpo: &[u8]) -> Option<String> {
    let Pedido { sala } = serde_json::from_slice(corpo).ok()?;
    let valida = (1..=64).contains(&sala.chars().count()) && sala.chars().all(caractere_simples);
    valida.then_some(sala)
}

async fn saude(State(escriba): State<Arc<Escriba>>) -> Json<Value> {
    let sessoes = escriba.sessoes();
    let gravando: Vec<&String> = sessoes.iter().filter(|(_, s)| !s.is_finished()).map(|(sala, _)| sala).collect();
    Json(json!({ "ok": true, "gravando": gravando, "na_fila": escriba.fila.tamanho() }))
}

async fn servir() -> Resultado<()> {
    let escriba = Arc::new(Escriba::do_ambiente()?);
    std::fs::create_dir_all(&escriba.dados)?;
    fila::retomar(&escriba)?;
    let rotas = Router::new()
        .route("/entrar", post(entrar))
        .route("/saude", get(saude))
        .layer(DefaultBodyLimit::max(4096))
        .merge(Router::new().route("/transcrever", post(audio::transcrever)).layer(DefaultBodyLimit::max(audio::LIMITE_CORPO)))
        .with_state(escriba.clone());
    let endereco = env("ESCRIBA_ENDERECO", "127.0.0.1:8794");
    let ouvinte = tokio::net::TcpListener::bind(&endereco).await.map_err(|e| format!("{endereco}: {e}"))?;
    let gpu = if escriba.gpu.is_some() { " e GPU" } else { "" };
    info!("escriba em http://{endereco}, com {}{gpu}", escriba.motor.descricao);

    let mut termino = signal(SignalKind::terminate())?;
    tokio::select! {
        fim = axum::serve(ouvinte, rotas) => fim?,
        () = fila::atender(&escriba) => {}
        _ = termino.recv() => {}
        _ = tokio::signal::ctrl_c() => {}
    }
    // As sessões gravam as falas abertas e saem da chamada; as atas ficam para o próximo início.
    escriba.parar.send_replace(true);
    let _ = tokio::time::timeout(TEMPO_PARA_SAIR, escriba.parar.closed()).await;
    Ok(())
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::try_from_default_env().unwrap_or_else(|_| LOG.into()))
        .with_ansi(std::io::stderr().is_terminal())
        .with_writer(std::io::stderr)
        .init();
    match servir().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(motivo) => {
            eprintln!("{motivo}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn nome_de_sala() {
        let pedida = |sala: &str| sala_pedida(json!({ "sala": sala }).to_string().as_bytes());
        for valida in ["geral", "7days.fe-web_2", "reunião", &"a".repeat(64)] {
            assert_eq!(pedida(valida).as_deref(), Some(valida));
        }
        for invalida in ["", "a/b", "a b", "geral\n", &"a".repeat(65)] {
            assert_eq!(pedida(invalida), None, "{invalida}");
        }
        assert_eq!(sala_pedida(b"{}"), None);
        assert_eq!(sala_pedida(b"sala=geral"), None);
    }
}
