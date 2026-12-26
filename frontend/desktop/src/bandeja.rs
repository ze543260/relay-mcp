//! Ícone da bandeja: abre a janela, mostra que há mensagem nova e controla a chamada sem abrir o app.

use std::sync::Mutex;

use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, include_image};
use tauri_plugin_autostart::ManagerExt;

use crate::janela;

const ID: &str = "relay";
const NORMAL: Image<'_> = include_image!("icons/bandeja.png");
const COM_NOVAS: Image<'_> = include_image!("icons/bandeja-novas.png");

/// O que a bandeja mostra agora.
#[derive(Default, Clone, PartialEq)]
struct Situacao {
    nao_lidas: u32,
    /// Canal da chamada e se o microfone está aberto.
    chamada: Option<(String, bool)>,
}

#[derive(Default)]
pub struct Bandeja(Mutex<Situacao>);

fn menu(app: &AppHandle, s: &Situacao) -> tauri::Result<Menu<tauri::Wry>> {
    let item = |id: &str, texto: &str| MenuItem::with_id(app, id, texto, true, None::<&str>);
    let menu = Menu::new(app)?;
    menu.append(&item("abrir", "Abrir o Relay")?)?;
    if let Some((sala, aberto)) = &s.chamada {
        menu.append(&PredefinedMenuItem::separator(app)?)?;
        menu.append(&MenuItem::with_id(app, "canal", format!("Em chamada: {sala}"), false, None::<&str>)?)?;
        menu.append(&item("microfone", if *aberto { "Silenciar" } else { "Abrir microfone" })?)?;
        menu.append(&item("sair-da-chamada", "Sair da chamada")?)?;
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    let com_o_sistema = app.autolaunch().is_enabled().unwrap_or(false);
    menu.append(&CheckMenuItem::with_id(app, "com-o-sistema", "Abrir com o sistema", true, com_o_sistema, None::<&str>)?)?;
    menu.append(&item("recarregar", "Recarregar")?)?;
    menu.append(&item("trocar", "Trocar de servidor…")?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&item("encerrar", "Encerrar o Relay")?)?;
    Ok(menu)
}

fn ao_escolher(app: &AppHandle, id: &str) {
    match id {
        "abrir" => janela::mostrar(app),
        "recarregar" => janela::tela_de_conexao(app, false),
        "trocar" => janela::tela_de_conexao(app, true),
        "com-o-sistema" => {
            let inicio = app.autolaunch();
            let mudou = if inicio.is_enabled().unwrap_or(false) { inicio.disable() } else { inicio.enable() };
            if let Err(e) = mudou {
                eprintln!("abrir com o sistema: {e}");
            }
            redesenhar(app);
        }
        "encerrar" => app.exit(0),
        #[cfg(target_os = "linux")]
        "microfone" => crate::chamada::alternar_microfone(app),
        #[cfg(target_os = "linux")]
        "sair-da-chamada" => crate::chamada::sair(app),
        _ => {}
    }
}

pub fn criar(app: &AppHandle) -> tauri::Result<()> {
    TrayIconBuilder::with_id(ID)
        .icon(NORMAL)
        .tooltip("Relay")
        .menu(&menu(app, &Situacao::default())?)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| ao_escolher(app, e.id.as_ref()))
        .on_tray_icon_event(|icone, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                janela::mostrar(icone.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn redesenhar(app: &AppHandle) {
    let app = app.clone();
    // Menu e ícone são da GTK: só na thread principal.
    let _ = app.clone().run_on_main_thread(move || {
        let s = app.state::<Bandeja>().0.lock().unwrap().clone();
        let Some(icone) = app.tray_by_id(ID) else { return };
        let dica = match s.nao_lidas {
            0 => "Relay".to_owned(),
            1 => "Relay: 1 mensagem nova".to_owned(),
            n => format!("Relay: {n} mensagens novas"),
        };
        let _ = icone.set_icon(Some(if s.nao_lidas > 0 { COM_NOVAS } else { NORMAL }));
        let _ = icone.set_tooltip(Some(dica));
        match menu(&app, &s) {
            Ok(m) => { let _ = icone.set_menu(Some(m)); }
            Err(e) => eprintln!("menu da bandeja: {e}"),
        }
    });
}

fn mudar(app: &AppHandle, f: impl FnOnce(&mut Situacao)) {
    let estado = app.state::<Bandeja>();
    let mut s = estado.0.lock().unwrap();
    let antes = s.clone();
    f(&mut s);
    let mudou = *s != antes;
    drop(s);
    if mudou {
        redesenhar(app);
    }
}

pub fn nao_lidas(app: &AppHandle, n: u32) {
    mudar(app, |s| s.nao_lidas = n);
}

#[cfg(target_os = "linux")]
pub fn chamada(app: &AppHandle, atual: Option<(String, bool)>) {
    mudar(app, |s| s.chamada = atual);
}
