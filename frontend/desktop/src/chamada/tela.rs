//! Captura da tela. No Wayland, pelo portal: quem escolhe a tela ou a janela é a pessoa, no seletor do próprio
//! ambiente. No X11 não existe esse seletor: vai a tela principal.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use livekit::webrtc::desktop_capturer::{CaptureError, CaptureSource, DesktopCaptureSourceType, DesktopCapturer, DesktopCapturerOptions, DesktopFrame};
use livekit::webrtc::native::yuv_helper;
use livekit::webrtc::video_frame::{I420Buffer, VideoFrame, VideoRotation};
use livekit::webrtc::video_source::VideoResolution;
use livekit::webrtc::video_source::native::NativeVideoSource;
use tokio::sync::oneshot;

use super::em_thread;
use super::video::ajustar;

/// Escolher a tela é com a pessoa; depois disto, desiste (o portal pode ter morrido sem responder).
const ESCOLHA: Duration = Duration::from_secs(180);

#[derive(Debug, Clone, Copy, serde::Deserialize)]
pub struct Preset {
    pub largura: u32,
    pub altura: u32,
    pub fps: u32,
    pub bitrate: u64,
}

pub enum Desistencia {
    /// A pessoa fechou o seletor: não é erro.
    Cancelada,
    Falhou(String),
}

/// A captura em andamento; ao sair de cena, para.
pub struct Captura(Arc<AtomicBool>);

impl Drop for Captura {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

fn converter(quadro: &DesktopFrame, limite: (u32, u32)) -> Option<I420Buffer> {
    let (l, a) = ((quadro.width() as u32) & !1, (quadro.height() as u32) & !1);
    if l < 2 || a < 2 {
        return None;
    }
    let mut yuv = I420Buffer::new(l, a);
    let (sy, su, sv) = yuv.strides();
    let (y, u, v) = yuv.data_mut();
    yuv_helper::argb_to_i420(quadro.data(), quadro.stride(), y, sy, u, su, v, sv, l as i32, a as i32);
    let destino = ajustar((l, a), limite, false);
    Some(if destino == (l, a) { yuv } else { yuv.scale(destino.0 as i32, destino.1 as i32) })
}

/// Abre o seletor e devolve a captura já no primeiro quadro, quando se sabe o tamanho. `ao_acabar` avisa quando quem
/// encerra é o sistema (botão de parar do ambiente, janela fechada).
pub async fn abrir(p: Preset, ao_acabar: impl Fn() + Send + 'static) -> Result<(Captura, NativeVideoSource), Desistencia> {
    let parar = Arc::new(AtomicBool::new(false));
    let (primeiro, comecou) = oneshot::channel::<Result<NativeVideoSource, Desistencia>>();
    let captura = Captura(parar.clone());
    em_thread("relay-tela", move || capturar(p, &parar, primeiro, ao_acabar)).map_err(|e| Desistencia::Falhou(e.to_string()))?;
    match tokio::time::timeout(ESCOLHA, comecou).await {
        Ok(Ok(Ok(fonte))) => Ok((captura, fonte)),
        Ok(Ok(Err(d))) => Err(d),
        Ok(Err(_)) => Err(Desistencia::Falhou("a captura parou".into())),
        Err(_) => Err(Desistencia::Cancelada),
    }
}

/// O do portal só existe numa sessão Wayland, e dispensa a origem: ela sai do seletor.
fn capturador() -> Option<(DesktopCapturer, Option<CaptureSource>)> {
    let criar = |tipo| {
        let mut opcoes = DesktopCapturerOptions::new(tipo);
        opcoes.set_include_cursor(true);
        DesktopCapturer::new(opcoes)
    };
    if let Some(portal) = criar(DesktopCaptureSourceType::Generic) {
        return Some((portal, None));
    }
    let x11 = criar(DesktopCaptureSourceType::Screen)?;
    let principal = x11.get_source_list().into_iter().next()?;
    Some((x11, Some(principal)))
}

fn capturar(p: Preset, parar: &AtomicBool, primeiro: oneshot::Sender<Result<NativeVideoSource, Desistencia>>, ao_acabar: impl Fn()) {
    let Some((mut capturador, origem)) = capturador() else {
        let _ = primeiro.send(Err(Desistencia::Falhou("sem captura de tela neste ambiente".into())));
        return;
    };

    let primeiro = Arc::new(Mutex::new(Some(primeiro)));
    let acabou = Arc::new(AtomicBool::new(false));
    let (avisar, fim) = (primeiro.clone(), acabou.clone());
    let mut fonte: Option<NativeVideoSource> = None;
    capturador.start_capture(origem, move |resultado| match resultado {
        Ok(quadro) => {
            let Some(imagem) = converter(&quadro, (p.largura, p.altura)) else { return };
            let fonte = fonte.get_or_insert_with(|| {
                use livekit::webrtc::video_frame::VideoBuffer;
                let nova = NativeVideoSource::new(VideoResolution { width: imagem.width(), height: imagem.height() }, true);
                if let Some(p) = avisar.lock().unwrap().take() {
                    let _ = p.send(Ok(nova.clone()));
                }
                nova
            });
            fonte.capture_frame(&VideoFrame::new(VideoRotation::VideoRotation0, imagem));
        }
        // Ainda sem quadro (seletor aberto) ou nada mudou.
        Err(CaptureError::Temporary) => {}
        Err(CaptureError::Permanent) => {
            fim.store(true, Ordering::Relaxed);
            if let Some(p) = avisar.lock().unwrap().take() {
                let _ = p.send(Err(Desistencia::Cancelada));
            }
        }
    });

    let intervalo = Duration::from_secs_f64(1.0 / f64::from(p.fps.clamp(1, 60)));
    let mut proximo = Instant::now();
    while !parar.load(Ordering::Relaxed) && !acabou.load(Ordering::Relaxed) {
        capturador.capture_frame();
        proximo += intervalo;
        match proximo.checked_duration_since(Instant::now()) {
            Some(falta) => std::thread::sleep(falta),
            // Atrasou (máquina ocupada): segue daqui, sem tentar recuperar os quadros perdidos.
            None => proximo = Instant::now(),
        }
    }
    if acabou.load(Ordering::Relaxed) {
        ao_acabar();
    }
}
