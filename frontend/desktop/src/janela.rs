//! A janela principal: primeiro a tela de conexão (dentro do app), depois o web do servidor.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use tauri::webview::{DownloadEvent, NewWindowResponse};
use tauri::{AppHandle, Emitter, Manager, Url, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tauri_plugin_opener::OpenerExt;

use crate::servidor::Servidor;
use crate::{avisos, bandeja};

pub const PRINCIPAL: &str = "principal";
/// Fundo do Relay DS no claro e no escuro (`frontend/design/tokens.json`): a janela não pisca em branco ao abrir.
const FUNDO_CLARO: tauri::window::Color = tauri::window::Color(0xF6, 0xF6, 0xF4, 0xFF);
const FUNDO_ESCURO: tauri::window::Color = tauri::window::Color(0x14, 0x14, 0x13, 0xFF);

fn ponte() -> String {
    let dados = serde_json::json!({
        "versao": env!("CARGO_PKG_VERSION"),
        "sistema": std::env::consts::OS,
        "chamadaNativa": cfg!(target_os = "linux"),
    });
    include_str!("ponte.js").replacen("__DADOS__", &dados.to_string(), 1)
}

fn da_tela_de_conexao(url: &Url) -> bool {
    url.scheme() == "tauri" || url.host_str() == Some("tauri.localhost") || url.as_str() == "about:blank"
}

fn do_servidor(app: &AppHandle, url: &Url) -> bool {
    app.state::<Servidor>().atual().is_some_and(|s| s.origin() == url.origin())
}

fn abrir_no_navegador(app: &AppHandle, url: &Url) {
    if matches!(url.scheme(), "http" | "https" | "mailto") && let Err(e) = app.opener().open_url(url.as_str(), None::<&str>) {
        eprintln!("não deu para abrir {url}: {e}");
    }
}

/// Um anexo aberto "em outra aba": precisa da sessão do app, então vai numa janela dele, sem acesso aos comandos.
fn abrir_anexo(app: &AppHandle, url: Url) {
    static PROXIMO: AtomicU32 = AtomicU32::new(1);
    let rotulo = format!("anexo-{}", PROXIMO.fetch_add(1, Ordering::Relaxed));
    let app2 = app.clone();
    let criada = WebviewWindowBuilder::new(app, rotulo, WebviewUrl::External(url))
        .title("Relay")
        .inner_size(1000.0, 760.0)
        .on_navigation(move |destino| do_servidor(&app2, destino))
        .on_download(baixar)
        .build();
    if let Err(e) = criada {
        eprintln!("janela do anexo: {e}");
    }
}

/// `nome.pdf`, `nome (1).pdf`, …: nunca escreve por cima de um arquivo que já existe.
fn caminho_livre(pasta: &Path, nome: &Path) -> PathBuf {
    let base = nome.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let extensao = nome.extension().map(|x| format!(".{}", x.to_string_lossy())).unwrap_or_default();
    (0..)
        .map(|n| pasta.join(if n == 0 { format!("{base}{extensao}") } else { format!("{base} ({n}){extensao}") }))
        .find(|p| !p.exists())
        .expect("sempre há um número livre")
}

fn baixar(webview: tauri::Webview, evento: DownloadEvent<'_>) -> bool {
    let app = webview.app_handle();
    match evento {
        DownloadEvent::Requested { destination, .. } => {
            let Ok(pasta) = app.path().download_dir() else { return false };
            let nome = destination.file_name().map_or_else(|| PathBuf::from("arquivo"), PathBuf::from);
            *destination = caminho_livre(&pasta, &nome);
        }
        DownloadEvent::Finished { path, success, .. } => {
            let nome = path.as_deref().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned());
            match (success, nome) {
                (true, nome) => avisos::simples("Arquivo baixado", nome.as_deref().unwrap_or("Está na pasta Downloads.")),
                (false, nome) => avisos::simples("O download falhou", nome.as_deref().unwrap_or("Tente de novo.")),
            }
        }
        _ => {}
    }
    true
}

/// Quantas não lidas o web põe no começo do título: `(3) #geral · Relay`.
fn nao_lidas(titulo: &str) -> u32 {
    titulo.strip_prefix('(').and_then(|t| t.split_once(')')).and_then(|(n, _)| n.parse().ok()).unwrap_or(0)
}

pub fn criar(app: &AppHandle, visivel: bool) -> tauri::Result<WebviewWindow> {
    let (navegacao, novas) = (app.clone(), app.clone());
    let janela = WebviewWindowBuilder::new(app, PRINCIPAL, WebviewUrl::App("index.html".into()))
        .title("Relay")
        .inner_size(1280.0, 820.0)
        .min_inner_size(380.0, 480.0)
        .visible(visivel)
        .zoom_hotkeys_enabled(true)
        // O web recebe os arquivos arrastados; com o do Tauri ligado, eles não chegam na página.
        .disable_drag_drop_handler()
        .initialization_script(ponte())
        .on_navigation(move |url| {
            let dentro = da_tela_de_conexao(url) || do_servidor(&navegacao, url);
            if !dentro {
                abrir_no_navegador(&navegacao, url);
            }
            dentro
        })
        .on_new_window(move |url, _| {
            if do_servidor(&novas, &url) {
                abrir_anexo(&novas, url);
            } else {
                abrir_no_navegador(&novas, &url);
            }
            NewWindowResponse::Deny
        })
        .on_download(baixar)
        .on_document_title_changed(|janela, titulo| {
            let _ = janela.set_title(&titulo);
            bandeja::nao_lidas(janela.app_handle(), nao_lidas(&titulo));
        })
        .build()?;
    let escuro = janela.theme().is_ok_and(|t| t == tauri::Theme::Dark);
    janela.set_background_color(Some(if escuro { FUNDO_ESCURO } else { FUNDO_CLARO }))?;
    Ok(janela)
}

pub fn mostrar(app: &AppHandle) {
    if let Some(j) = app.get_webview_window(PRINCIPAL) {
        let _ = j.show();
        let _ = j.unminimize();
        let _ = j.set_focus();
    }
}

pub fn navegar(app: &AppHandle, destino: Url) {
    if let Some(j) = app.get_webview_window(PRINCIPAL) && let Err(e) = j.navigate(destino) {
        eprintln!("não deu para abrir o relay: {e}");
    }
}

/// Volta para a tela de conexão. Com `trocar`, ela pede o endereço em vez de reconectar sozinha.
pub fn tela_de_conexao(app: &AppHandle, trocar: bool) {
    let base = if cfg!(windows) { "http://tauri.localhost/index.html" } else { "tauri://localhost/index.html" };
    let destino = format!("{base}{}", if trocar { "?trocar=1" } else { "" });
    navegar(app, Url::parse(&destino).expect("endereço fixo"));
    mostrar(app);
}

/// `relay://chamada/<canal>` e `relay://s/<canal>` abrem o canal. Entrar na chamada fica para o clique da pessoa:
/// um link de fora não liga o microfone de ninguém.
fn caminho_do_link(link: &Url) -> Option<String> {
    let canal = link.path_segments()?.next().filter(|c| !c.is_empty())?;
    (link.scheme() == "relay" && matches!(link.host_str(), Some("chamada" | "s"))).then(|| format!("/s/{canal}"))
}

pub fn abrir_link(app: &AppHandle, link: &Url) {
    mostrar(app);
    let Some(caminho) = caminho_do_link(link) else { return };
    let servidor = app.state::<Servidor>();
    if servidor.aberto() {
        let _ = app.emit_to(PRINCIPAL, "abrir", caminho);
    } else {
        *servidor.pendente.lock().unwrap() = Some(caminho);
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn contagem_do_titulo() {
        assert_eq!(nao_lidas("(12) #geral · Relay"), 12);
        assert_eq!(nao_lidas("#geral (3) · Relay"), 0);
    }

    #[test]
    fn links_do_relay() {
        let caminho = |l: &str| caminho_do_link(&Url::parse(l).unwrap());
        assert_eq!(caminho("relay://chamada/acme.geral").as_deref(), Some("/s/acme.geral"));
        assert_eq!(caminho("relay://s/caf%C3%A9").as_deref(), Some("/s/caf%C3%A9"));
        assert_eq!(caminho("relay://outra/geral"), None);
        assert_eq!(caminho("relay://chamada/"), None);
    }
}
