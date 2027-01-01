//! Servidor do relay: API, tempo real, anexos e o web, num binário e num arquivo SQLite.
//!
//! `relay-api [--host IP] [--porta N] [--tls-cert C --tls-key K [--porta-tls N]]`, mais os comandos `convite-admin`,
//! `backup` e `saude`. A configuração vem do ambiente (README).

mod acesso;
mod agentes;
mod arquivos;
mod artefatos;
mod audio;
mod auth;
mod busca;
mod canais;
mod chamadas;
mod comum;
mod contas;
mod copia;
mod correio;
mod email;
mod erro;
mod esquema;
mod esquema_base;
mod estatico;
mod execucoes;
mod mcp;
mod oauth;
mod pedidos;
mod faxina;
mod fluxos;
mod jira;
mod limites;
mod livekit;
mod memoria;
mod mensagens;
mod perfil;
mod pilha;
mod presenca;
mod reunioes;
mod sessao;
mod sigilo;
mod status;
mod tarefas;
mod tempo_real;
mod textos;
mod tls;

use std::collections::HashMap;
use std::io::IsTerminal;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::path::PathBuf;
use std::process::ExitCode;
use std::str::FromStr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::{header, HeaderName, HeaderValue, Method, StatusCode, Uri};
use axum::middleware::Next;
use axum::response::Response;
use axum::routing::{delete, get, patch, post};
use axum::{Json, Router};
use axum_server::tls_rustls::RustlsConfig;
use axum_server::{Control, Handle};
use clap::{Parser, Subcommand};
use serde_json::json;
use tokio::signal::unix::{signal, SignalKind};
use tokio::task::JoinSet;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::set_header::{SetRequestHeaderLayer, SetResponseHeaderLayer};
use tower_http::timeout::TimeoutLayer;

/// Quanto as conexões abertas (tempo real, downloads) têm para terminar quando o servidor para.
const DESPEDIDA: Duration = Duration::from_secs(3);

pub struct Estado {
    /// Onde o servidor escuta: um pedido que chega de um destes IPs saiu desta máquina (o Caddy).
    pub enderecos: Vec<IpAddr>,
    pub db: PathBuf,
    pub token_mestre: String,
    pub livekit: livekit::LiveKit,
    pub livekit_publica: String,
    /// Chamadas em andamento (para avisar início e fim uma vez só). Some num restart: no pior caso, repete um aviso.
    pub chamadas: Mutex<HashMap<String, chamadas::EmCurso>>,
    /// Tentativas erradas de login por IP.
    pub limitador: sessao::Limitador,
    /// Pedidos que mandam e-mail (senha esquecida) por IP.
    pub envios: sessao::Limitador,
    /// Registro dinâmico de apps OAuth: no máximo 20 por IP por hora.
    pub registros_oauth: sessao::Limitador,
    /// Onde esta API se ouve por dentro: o `/mcp` chama as rotas por aqui, com o token de quem pediu.
    pub api_interna: String,
    pub correio: correio::Correio,
    /// Endereço do web nos links dos e-mails (nunca o `Host` do pedido, que o cliente escolhe).
    pub url_publica: String,
    /// `RELAY_CANAL_PRIVADO=1` libera criar canal privado.
    pub canal_privado: bool,
    /// Long-poll, SSE e "digitando".
    pub tempo_real: Arc<tempo_real::TempoReal>,
    /// Pasta dos anexos: apagar mensagem apaga os arquivos dela.
    pub pasta_arquivos: PathBuf,
    /// Tamanho máximo de um anexo, em bytes.
    pub arquivo_max: u64,
    /// Build do web.
    pub pasta_web: PathBuf,
    /// Mensagens mais velhas que isto somem na faxina; 0 guarda para sempre.
    pub retencao_dias: f64,
    /// Sem `RELAY_JIRA_*`, a integração fica desligada.
    pub jira: Option<jira::Jira>,
    /// Serviço de transcrição, só em 127.0.0.1. Sem ele, ligar a transcrição dá 503.
    pub escriba: Option<String>,
    /// Onde o áudio é transcrito quando sai desta máquina (ex.: "Google Colab"). As pessoas são avisadas antes de ligar.
    pub transcricao_externa: Option<String>,
    http: reqwest::Client,
    /// Cliente dedicado para `POST /transcrever` no escriba (transcrição pode levar até 2 min).
    pub http_escriba: reqwest::Client,
}

/// `RELAY_API_INTERNA`, ou o primeiro endereço em que a API escuta (0.0.0.0 vira 127.0.0.1). Com só HTTPS, defina
/// `RELAY_API_INTERNA` (o `/mcp` fala HTTP simples consigo mesmo).
fn api_interna(enderecos: &[SocketAddr]) -> String {
    let definido = env("RELAY_API_INTERNA", "");
    if !definido.is_empty() {
        return definido.trim_end_matches('/').to_owned();
    }
    let e = enderecos.first().copied().unwrap_or_else(|| SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 8790));
    let ip = match e.ip() {
        IpAddr::V4(v) if v.is_unspecified() => IpAddr::V4(Ipv4Addr::LOCALHOST),
        IpAddr::V6(v) if v.is_unspecified() => IpAddr::V6(std::net::Ipv6Addr::LOCALHOST),
        ip => ip,
    };
    format!("http://{}", SocketAddr::new(ip, e.port()))
}

impl Estado {
    fn do_ambiente(enderecos: &[SocketAddr]) -> Result<Self, String> {
        Ok(Self {
            enderecos: enderecos.iter().map(SocketAddr::ip).collect(),
            db: PathBuf::from(env("RELAY_DB", "relay.sqlite")),
            token_mestre: env("RELAY_TOKEN", ""),
            livekit: livekit::LiveKit::novo(
                env("LIVEKIT_URL", "http://127.0.0.1:7880"),
                env("LIVEKIT_API_KEY", ""),
                env("LIVEKIT_API_SECRET", ""),
            ),
            livekit_publica: env("LIVEKIT_URL_PUBLICA", "/lk"),
            chamadas: Mutex::default(),
            limitador: sessao::Limitador::padrao(),
            envios: sessao::Limitador::novo(5, Duration::from_secs(3600), Duration::from_secs(3600)),
            registros_oauth: sessao::Limitador::novo(20, Duration::from_secs(3600), Duration::from_secs(3600)),
            api_interna: api_interna(enderecos),
            correio: correio::Correio::do_ambiente().map_err(|e| format!("e-mail: {e}"))?,
            url_publica: env("RELAY_URL_PUBLICA", "http://127.0.0.1:5173").trim_end_matches('/').to_owned(),
            canal_privado: env("RELAY_CANAL_PRIVADO", "0") == "1",
            tempo_real: Arc::new(tempo_real::TempoReal::novo(numero("RELAY_MAX_ESPERAS", 64)?)),
            pasta_arquivos: PathBuf::from(env("RELAY_ARQUIVOS", "arquivos")),
            arquivo_max: numero::<u64>("RELAY_ARQUIVO_MAX_MB", 25)? * 1024 * 1024,
            pasta_web: PathBuf::from(env("RELAY_WEB", "frontend/web/dist")),
            retencao_dias: numero("RELAY_RETENCAO_DIAS", 0.0)?,
            jira: jira::Jira::do_ambiente(),
            escriba: Some(env("RELAY_ESCRIBA_URL", "").trim_end_matches('/').to_owned()).filter(|u| !u.is_empty()),
            transcricao_externa: Some(env("RELAY_TRANSCRICAO_EXTERNA", "").trim().to_owned()).filter(|onde| !onde.is_empty()),
            http: tls::cliente(Duration::from_secs(5)),
            http_escriba: tls::cliente(Duration::from_secs(120)),
        })
    }

    /// Pede ao escriba que entre na chamada da sala. Ele mesmo segue os metadados da sala: sai (e gera a ata)
    /// quando a transcrição é desligada ou quando só ele sobra na chamada.
    pub async fn chamar_escriba(&self, sala: &str) -> Result<(), String> {
        let Some(base) = &self.escriba else { return Err("escriba não configurado".into()) };
        let r = self.http.post(format!("{base}/entrar")).bearer_auth(&self.token_mestre)
            .json(&json!({ "sala": sala })).send().await.map_err(|e| e.to_string())?;
        if r.status().is_success() { Ok(()) } else { Err(format!("escriba respondeu {}", r.status())) }
    }

    /// Mensagem do relay na sala (início e fim de chamada, transcrição).
    pub async fn avisar_sala(self: &Arc<Self>, sala: &str, texto: &str) {
        let (na_sala, aviso) = (sala.to_owned(), texto.to_owned());
        match comum::no_banco(self, move |con| comum::mensagem_sistema(con, &na_sala, &aviso)).await {
            Ok(_) => self.tempo_real.avisar(),
            Err(_) => tracing::warn!("aviso na sala {sala} não foi gravado"),
        }
    }
}

fn env(nome: &str, padrao: &str) -> String {
    std::env::var(nome).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| padrao.to_owned())
}

fn numero<T: FromStr>(nome: &str, padrao: T) -> Result<T, String> {
    match std::env::var(nome).ok().filter(|v| !v.is_empty()) {
        Some(v) => v.trim().parse().map_err(|_| format!("{nome} deve ser um número (veio {v:?})")),
        None => Ok(padrao),
    }
}

// ---------- rotas ----------

/// Rotas que ainda leem o corpo inteiro por conta própria, com teto de 16 KB.
fn contas_canais_e_chamadas(com_livekit: bool) -> Router<Arc<Estado>> {
    // Sem LiveKit configurado, as rotas de chamada nem existem: 404 `rota`, e o web esconde o botão.
    let chamadas = if com_livekit {
        Router::new()
            .route("/chamadas", get(chamadas::listar))
            .route("/chamadas/{sala}", get(chamadas::ver))
            .route("/chamadas/{sala}/entrar", post(chamadas::entrar))
            .route("/chamadas/{sala}/transcricao", post(chamadas::transcricao))
            .route("/chamadas/webhook", post(chamadas::webhook))
    } else {
        Router::new()
    };
    chamadas
        .route("/chamadas/saude", get(|| async { Json(json!({ "ok": true, "servico": "relay-api", "versao": env!("CARGO_PKG_VERSION") })) }))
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
}

/// Daqui para dentro, `X-Forwarded-For` é o IP de quem pediu, já conferido: o que o cliente escreve não vale.
async fn marcar_ip(State(estado): State<Arc<Estado>>, ConnectInfo(par): ConnectInfo<SocketAddr>, mut pedido: Request, seguir: Next) -> Response {
    let ip = sessao::ip_da_conexao(par.ip(), pedido.headers(), &estado.enderecos);
    pedido.headers_mut().insert(sessao::IP_CONFERIDO, HeaderValue::from_str(&ip.to_string()).expect("IP é ASCII"));
    seguir.run(pedido).await
}

fn prazo(segundos: u64) -> TimeoutLayer {
    TimeoutLayer::with_status_code(StatusCode::GATEWAY_TIMEOUT, Duration::from_secs(segundos))
}

pub fn rotas(estado: Arc<Estado>) -> Router {
    let rapidas = contas_canais_e_chamadas(estado.livekit.ligado())
        .merge(agentes::rotas())
        .merge(arquivos::rotas())
        .merge(artefatos::rotas())
        .merge(busca::rotas())
        .merge(fluxos::rotas())
        .merge(memoria::rotas())
        .merge(perfil::rotas())
        .merge(pilha::rotas())
        .merge(reunioes::rotas())
        .merge(status::rotas())
        .merge(tarefas::rotas())
        .merge(sigilo::rotas())
        .merge(execucoes::rotas())
        .merge(oauth::rotas())
        .merge(pedidos::rotas())
        .layer(prazo(15));
    // Long-poll (até 300 s), SSE (até 30 min) e anexos (o tempo depende da rede de quem pede) não têm teto.
    let demoradas = mensagens::rotas().merge(reunioes::rota_de_espera()).merge(arquivos::rotas_de_conteudo());
    rapidas
        .merge(jira::rotas().layer(prazo(60)))
        .merge(audio::rotas().layer(prazo(120)))
        .merge(mcp::rota(estado.clone()))
        .merge(demoradas)
        .fallback(estatico::servir)
        .method_not_allowed_fallback(|m: Method, u: Uri| async move { comum::rota_inexistente(&m, u.path()) })
        .layer(axum::middleware::from_fn_with_state(estado.clone(), marcar_ip))
        .layer(SetResponseHeaderLayer::overriding(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")))
        .with_state(estado)
}

// ---------- linha de comando ----------

#[derive(Parser)]
#[command(version, about = "Servidor do relay")]
struct Opcoes {
    /// Endereço onde escutar. Sem --host e --porta, valem os de RELAY_API_ENDERECO (separados por vírgula)
    #[arg(long)]
    host: Option<IpAddr>,
    /// Porta [padrão: 8790]
    #[arg(long)]
    porta: Option<u16>,
    /// Certificado em PEM (ex.: de `tailscale cert <máquina>.ts.net`)
    #[arg(long, requires = "tls_key")]
    tls_cert: Option<PathBuf>,
    /// Chave do certificado, em PEM
    #[arg(long, requires = "tls_cert")]
    tls_key: Option<PathBuf>,
    /// HTTPS nesta porta, com o HTTP seguindo em --porta
    #[arg(long, requires = "tls_cert")]
    porta_tls: Option<u16>,
    #[command(subcommand)]
    comando: Option<Comando>,
}

#[derive(Subcommand)]
enum Comando {
    /// Imprime o link do primeiro admin, ou de um novo se alguém perdeu o acesso (vale 7 dias, uma vez só)
    ConviteAdmin { email: String },
    /// Escreve na saída padrão um .tar.gz com o banco e os anexos; pode rodar com o servidor no ar
    Backup,
    /// Termina com código 0 se o servidor deste ambiente responde
    Saude,
}

/// Onde escutar: `--host` e `--porta`, ou os endereços de `RELAY_API_ENDERECO`.
fn enderecos(o: &Opcoes) -> Result<Vec<SocketAddr>, String> {
    let do_ambiente = env("RELAY_API_ENDERECO", "");
    if o.host.is_some() || o.porta.is_some() || do_ambiente.is_empty() {
        return Ok(vec![SocketAddr::new(o.host.unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST)), o.porta.unwrap_or(8790))]);
    }
    do_ambiente.split(',').map(|e| e.trim().parse().map_err(|_| format!("RELAY_API_ENDERECO inválido: {e:?}"))).collect()
}

async fn saude(endereco: SocketAddr) -> Result<(), String> {
    let mut destino = endereco;
    if destino.ip().is_unspecified() {
        destino.set_ip(Ipv4Addr::LOCALHOST.into());
    }
    let r = tls::cliente(Duration::from_secs(3)).get(format!("http://{destino}/chamadas/saude")).send().await.map_err(|e| e.to_string())?;
    if r.status().is_success() { Ok(()) } else { Err(format!("o relay respondeu {}", r.status())) }
}

/// O ouvinte e o endereço de verdade: com porta 0, quem escolhe a porta é o sistema.
fn abrir_porta(endereco: SocketAddr) -> Result<(TcpListener, SocketAddr), String> {
    let abrir = || {
        let ouvinte = TcpListener::bind(endereco)?;
        ouvinte.set_nonblocking(true)?;
        let aberto = ouvinte.local_addr()?;
        Ok((ouvinte, aberto))
    };
    abrir().map_err(|e: std::io::Error| format!("abrir {endereco}: {e}"))
}

async fn pedido_de_parada() {
    let mut term = signal(SignalKind::terminate()).expect("SIGTERM");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
}

async fn servir(estado: Arc<Estado>, o: &Opcoes, enderecos: Vec<SocketAddr>) -> Result<(), String> {
    let certificado = o.tls_cert.as_deref().zip(o.tls_key.as_deref()).map(|(c, k)| tls::servidor(c, k)).transpose()?;
    // Com certificado e sem --porta-tls, tudo é HTTPS; com ela, o HTTP segue nas portas de sempre.
    let (abertas, seguras) = match (&certificado, o.porta_tls) {
        (None, _) => (enderecos, Vec::new()),
        (Some(_), None) => (Vec::new(), enderecos),
        (Some(_), Some(porta)) => {
            let seguras = enderecos.iter().map(|e| SocketAddr::new(e.ip(), porta)).collect();
            (enderecos, seguras)
        }
    };

    let (controle, mut servidores) = (Control::new(), JoinSet::new());
    let falha = |e: std::io::Error| format!("servidor: {e}");
    let primeiro_pedido = Duration::from_secs(30);
    for endereco in abertas {
        let app = rotas(estado.clone()).into_make_service_with_connect_info::<SocketAddr>();
        let (ouvinte, endereco) = abrir_porta(endereco)?;
        let servidor = axum_server::from_tcp(ouvinte).map_err(falha)?;
        servidores.spawn(servidor.handle(Handle::with_control(controle.clone())).first_request_timeout(primeiro_pedido).serve(app));
        tracing::info!("relay em http://{endereco}");
    }
    for (endereco, tls) in seguras.into_iter().zip(certificado.iter().cycle()) {
        // Como um proxy faria: é o que liga o `Secure` do cookie.
        let https = SetRequestHeaderLayer::overriding(HeaderName::from_static("x-forwarded-proto"), HeaderValue::from_static("https"));
        let app = rotas(estado.clone()).layer(https).into_make_service_with_connect_info::<SocketAddr>();
        let (ouvinte, endereco) = abrir_porta(endereco)?;
        let servidor = axum_server::from_tcp_rustls(ouvinte, RustlsConfig::from_config(tls.clone())).map_err(falha)?;
        servidores.spawn(servidor.handle(Handle::with_control(controle.clone())).first_request_timeout(primeiro_pedido).serve(app));
        tracing::info!("relay em https://{endereco}");
    }

    faxina::iniciar(estado);
    tokio::spawn(async move {
        pedido_de_parada().await;
        controle.graceful_shutdown(Some(DESPEDIDA));
    });
    while let Some(fim) = servidores.join_next().await {
        fim.map_err(|e| e.to_string())?.map_err(falha)?;
    }
    Ok(())
}

async fn rodar(o: Opcoes) -> Result<(), String> {
    let enderecos = enderecos(&o)?;
    if let Some(Comando::Saude) = o.comando {
        return saude(enderecos[0]).await;
    }
    let estado = Arc::new(Estado::do_ambiente(&enderecos)?);
    if let Some(Comando::Backup) = o.comando {
        let saida = std::io::stdout().lock();
        if saida.is_terminal() {
            return Err("mande a saída para um arquivo: relay-api backup > relay.tar.gz".into());
        }
        return copia::escrever(&estado.db, &estado.pasta_arquivos, saida);
    }
    if o.comando.is_none() && estado.token_mestre.is_empty() && enderecos.iter().any(|e| !e.ip().is_loopback()) {
        return Err("defina RELAY_TOKEN para expor fora do localhost".into());
    }
    esquema::preparar(&estado.db).map_err(|e| format!("preparar o banco {}: {e}", estado.db.display()))?;
    if let Some(Comando::ConviteAdmin { email }) = &o.comando {
        println!("{}", contas::convite_de_admin(&estado, email)?);
        return Ok(());
    }
    servir(estado, &o, enderecos).await
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "relay_api=info".into()))
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .init();
    match rodar(Opcoes::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(motivo) => {
            eprintln!("{motivo}");
            ExitCode::FAILURE
        }
    }
}
