//! O que o web pode pedir da chamada (`frontend/web/src/features/chamadas/nativa.ts`).

use tauri::ipc::Response;
use tauri::{AppHandle, State};

use super::audio::{Ajustes, Modo};
use super::tela::Preset;
use super::video::Lugar;
use super::{Chamadas, Entrada, Falha, Retrato, Volume, conectar, emitir, largar};

/// Para uma página que recarregou no meio da chamada: ela continua aqui.
#[tauri::command]
pub fn chamada_estado(chamadas: State<'_, Chamadas>) -> Retrato {
    chamadas.atual().map_or_else(|_| Retrato::ociosa(None), |s| s.retrato())
}

#[tauri::command]
pub async fn chamada_entrar(app: AppHandle, entrada: Entrada) -> Result<(), Falha> {
    conectar(&app, entrada).await
}

#[tauri::command]
pub async fn chamada_sair(app: AppHandle) {
    largar(&app).await;
}

#[tauri::command]
pub async fn chamada_microfone(app: AppHandle, chamadas: State<'_, Chamadas>, ligar: bool, modo: Modo, ajustes: Ajustes) -> Result<(), Falha> {
    let r = chamadas.atual()?.microfone(ligar, modo, ajustes).await;
    emitir(&app);
    r
}

/// Sem `preset`, desliga.
#[tauri::command]
pub async fn chamada_camera(app: AppHandle, chamadas: State<'_, Chamadas>, preset: Option<Preset>) -> Result<(), Falha> {
    let s = chamadas.atual()?;
    let r = match preset {
        Some(p) => s.abrir_camera(&app, p).await,
        None => { s.fechar_camera().await; Ok(()) }
    };
    emitir(&app);
    r
}

/// Sem `preset`, para de compartilhar.
#[tauri::command]
pub async fn chamada_tela(app: AppHandle, chamadas: State<'_, Chamadas>, preset: Option<Preset>, texto: bool, som: bool) -> Result<(), Falha> {
    let s = chamadas.atual()?;
    let r = match preset {
        Some(p) => s.abrir_tela(&app, p, texto, som).await,
        None => { s.fechar_tela().await; Ok(()) }
    };
    emitir(&app);
    r
}

#[tauri::command]
pub fn chamada_volume(chamadas: State<'_, Chamadas>, identidade: String, volume: Volume) -> Result<(), Falha> {
    chamadas.atual()?.mudar_volume(identidade, volume);
    Ok(())
}

/// O próximo quadro de um vídeo (formato em `video::Trilha::proximo`).
#[tauri::command]
pub async fn chamada_quadro(chamadas: State<'_, Chamadas>, trilha: String, visto: u32, lugar: Lugar) -> Result<Response, Falha> {
    let video = chamadas.atual()?.video(&trilha).ok_or(Falha::ForaDaChamada)?;
    video.proximo(visto, lugar).await.map(Response::new).ok_or(Falha::ForaDaChamada)
}
