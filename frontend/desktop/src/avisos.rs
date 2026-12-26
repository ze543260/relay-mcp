//! Avisos do sistema. O web pede com `new Notification(...)`, que a ponte troca pelo comando `avisar`.

use notify_rust::Notification;
use tauri::AppHandle;

fn montar(titulo: &str, corpo: &str) -> Notification {
    let mut n = Notification::new();
    n.appname("Relay").summary(titulo).body(&escapar(corpo));
    #[cfg(target_os = "linux")]
    n.icon("relay-desktop").hint(notify_rust::Hint::DesktopEntry("Relay".into()));
    n
}

/// O corpo aceita marcação em boa parte dos ambientes Linux: a mensagem de alguém não pode virar link ou imagem.
fn escapar(texto: &str) -> String {
    if cfg!(target_os = "linux") {
        texto.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
    } else {
        texto.to_owned()
    }
}

/// Aviso do próprio app, sem clique.
pub fn simples(titulo: &str, corpo: &str) {
    if let Err(e) = montar(titulo, corpo).show() {
        eprintln!("aviso: {e}");
    }
}

#[tauri::command]
pub fn avisar(app: AppHandle, id: u32, titulo: String, corpo: String) {
    // Esperar o clique segura a thread até o aviso sumir.
    std::thread::spawn(move || {
        let mut n = montar(&titulo, &corpo);
        #[cfg(target_os = "linux")]
        n.action("default", "Abrir");
        match n.show() {
            #[cfg(target_os = "linux")]
            Ok(aberto) => aberto.wait_for_action(|acao| {
                if acao == "default" {
                    use tauri::Emitter;
                    crate::janela::mostrar(&app);
                    let _ = app.emit_to(crate::janela::PRINCIPAL, "aviso-clicado", id);
                }
            }),
            #[cfg(not(target_os = "linux"))]
            Ok(_) => { let _ = (&app, id); }
            Err(e) => eprintln!("aviso: {e}"),
        }
    });
}
