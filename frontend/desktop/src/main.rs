//! Relay no computador: o web do servidor numa janela própria, com bandeja, avisos do sistema, links `relay://` e, no
//! Linux, a chamada em Rust (o webview de lá não tem WebRTC).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod avisos;
mod bandeja;
#[cfg(target_os = "linux")]
mod chamada;
mod janela;
mod servidor;

use tauri::{AppHandle, Manager, RunEvent, Url, WindowEvent};
use tauri_plugin_deep_link::DeepLinkExt;
use tauri_plugin_window_state::StateFlags;

/// Usado pelo "Abrir com o sistema": sobe direto na bandeja.
const MINIMIZADO: &str = "--minimizado";
/// Para ligar a um atalho do ambiente (no Wayland, um app não registra atalho global): age na chamada já aberta.
const MICROFONE: &str = "--microfone";
const SAIR_DA_CHAMADA: &str = "--sair-da-chamada";

/// Uma segunda execução cai aqui e termina; quem age é a que já estava aberta.
fn segunda_execucao(app: &AppHandle, args: &[String]) {
    let tem = |a: &str| args.iter().any(|x| x == a);
    #[cfg(target_os = "linux")]
    if tem(MICROFONE) {
        return chamada::alternar_microfone(app);
    } else if tem(SAIR_DA_CHAMADA) {
        return chamada::sair(app);
    }
    if !tem(MINIMIZADO) && !tem(MICROFONE) && !tem(SAIR_DA_CHAMADA) {
        janela::mostrar(app);
    }
}

fn abrir_links(app: &AppHandle, links: &[Url]) {
    if let Some(link) = links.first() {
        janela::abrir_link(app, link);
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let minimizado = args.iter().any(|a| a == MINIMIZADO);

    let construtor = tauri::Builder::default()
        // Precisa ser o primeiro plugin.
        .plugin(tauri_plugin_single_instance::init(|app, args, _| segunda_execucao(app, &args)))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_autostart::Builder::new().args([MINIMIZADO]).build())
        // Sem VISIBLE: quem fechou na bandeja não reabre com a janela escondida.
        .plugin(tauri_plugin_window_state::Builder::default().with_state_flags(StateFlags::all() - StateFlags::VISIBLE).build())
        .manage(servidor::Servidor::default())
        .manage(bandeja::Bandeja::default());

    #[cfg(target_os = "linux")]
    let construtor = construtor.manage(chamada::Chamadas::default());

    construtor
        .invoke_handler(tauri::generate_handler![
            servidor::servidor_salvo,
            servidor::conectar,
            avisos::avisar,
            #[cfg(target_os = "linux")]
            chamada::comandos::chamada_estado,
            #[cfg(target_os = "linux")]
            chamada::comandos::chamada_entrar,
            #[cfg(target_os = "linux")]
            chamada::comandos::chamada_sair,
            #[cfg(target_os = "linux")]
            chamada::comandos::chamada_microfone,
            #[cfg(target_os = "linux")]
            chamada::comandos::chamada_camera,
            #[cfg(target_os = "linux")]
            chamada::comandos::chamada_tela,
            #[cfg(target_os = "linux")]
            chamada::comandos::chamada_volume,
            #[cfg(target_os = "linux")]
            chamada::comandos::chamada_quadro,
        ])
        .setup(move |app| {
            let app = app.handle();
            servidor::carregar(app);
            if let Err(e) = bandeja::criar(app) {
                eprintln!("sem bandeja neste ambiente: {e}");
            }
            // Aberto por um link: ele espera a conexão (`Servidor::pendente`).
            if let Ok(Some(links)) = app.deep_link().get_current() {
                abrir_links(app, &links);
            }
            let handle = app.clone();
            app.deep_link().on_open_url(move |e| abrir_links(&handle, &e.urls()));
            janela::criar(app, !minimizado)?;
            Ok(())
        })
        .on_window_event(|janela, evento| {
            // Fechar esconde na bandeja: os avisos e a chamada continuam. "Encerrar o Relay" fica no menu de lá.
            if let WindowEvent::CloseRequested { api, .. } = evento
                && janela.label() == janela::PRINCIPAL
                && janela.app_handle().tray_by_id("relay").is_some()
            {
                api.prevent_close();
                let _ = janela.hide();
            }
        })
        .build(tauri::generate_context!())
        .expect("o app não abriu")
        .run(|_app, _evento| {
            #[cfg(target_os = "linux")]
            if let RunEvent::Exit = _evento {
                chamada::encerrar(_app);
            }
            #[cfg(not(target_os = "linux"))]
            let _ = RunEvent::Ready;
        });
}
