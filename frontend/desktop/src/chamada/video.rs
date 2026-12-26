//! Vídeo recebido (e a prévia do que eu mando): guarda só o último quadro. A página pede o próximo quando está pronta
//! para desenhar, então nunca se acumula atraso, e o que ninguém está vendo não é convertido.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use livekit::prelude::*;
use livekit::webrtc::native::yuv_helper;
use livekit::webrtc::video_frame::{BoxVideoBuffer, VideoRotation};
use livekit::webrtc::video_stream::native::NativeVideoStream;
use livekit::webrtc::video_track::RtcVideoTrack;
use tokio::sync::watch;

/// Quanto um pedido espera por um quadro novo antes de voltar vazio (uma tela parada quase não manda quadros).
const ESPERA: Duration = Duration::from_secs(2);
/// Sem ninguém pedindo por este tempo, a trilha para de ser baixada.
const SEM_USO: Duration = Duration::from_secs(5);
/// O mesmo vídeo pode estar no palco e numa miniatura: vale o maior tamanho pedido neste intervalo.
const RECENTE: Duration = Duration::from_secs(3);
const QUALIDADE: i32 = 88;

pub struct Quadro {
    numero: u32,
    giro: u16,
    imagem: BoxVideoBuffer,
}

/// Onde o vídeo aparece na página, em pixels da tela.
#[derive(Debug, Clone, Copy, serde::Deserialize)]
pub struct Lugar {
    pub largura: u32,
    pub altura: u32,
    /// Preenche o lugar cortando as sobras, em vez de caber inteiro nele.
    pub cobrir: bool,
}

impl Lugar {
    /// O tamanho a pedir ao servidor. Para preencher um lugar muito largo ou alto, o vídeo (16:9) precisa ser maior que ele.
    fn camada(self) -> (u32, u32) {
        let Self { largura: l, altura: a, cobrir } = self;
        if cobrir { (l.max(a * 16 / 9), a.max(l * 9 / 16)) } else { (l, a) }
    }
}

struct Uso {
    ultimo: Instant,
    recentes: Vec<(Instant, (u32, u32))>,
    /// O tamanho que o servidor sabe.
    tamanho: (u32, u32),
    ligada: bool,
}

pub struct Trilha {
    pub id: String,
    ultimo: watch::Receiver<Option<Arc<Quadro>>>,
    /// Só as dos outros: por ela o servidor sabe o tamanho em que o vídeo aparece aqui.
    publicacao: Option<RemoteTrackPublication>,
    uso: Mutex<Uso>,
    tarefa: tauri::async_runtime::JoinHandle<()>,
}

impl Drop for Trilha {
    fn drop(&mut self) {
        self.tarefa.abort();
    }
}

impl Trilha {
    pub fn nova(id: String, trilha: RtcVideoTrack, publicacao: Option<RemoteTrackPublication>) -> Arc<Self> {
        let (guardar, ultimo) = watch::channel(None);
        let tarefa = tauri::async_runtime::spawn(async move {
            let mut video = NativeVideoStream::new(trilha);
            let mut numero = 0;
            while let Some(q) = video.next().await {
                numero += 1;
                let giro = match q.rotation {
                    VideoRotation::VideoRotation0 => 0,
                    VideoRotation::VideoRotation90 => 90,
                    VideoRotation::VideoRotation180 => 180,
                    VideoRotation::VideoRotation270 => 270,
                };
                if guardar.send(Some(Arc::new(Quadro { numero, giro, imagem: q.buffer }))).is_err() {
                    break;
                }
            }
        });
        let uso = Mutex::new(Uso { ultimo: Instant::now(), recentes: Vec::new(), tamanho: (0, 0), ligada: true });
        Arc::new(Self { id, ultimo, publicacao, uso, tarefa })
    }

    /// Pede ao servidor a camada do tamanho em que o vídeo aparece, e volta a baixar se tinha parado.
    fn ajustar(&self, tamanho: (u32, u32)) {
        let Some(p) = &self.publicacao else { return };
        let mut uso = self.uso.lock().unwrap();
        uso.ultimo = Instant::now();
        uso.recentes.retain(|(quando, outro)| quando.elapsed() < RECENTE && *outro != tamanho);
        uso.recentes.push((Instant::now(), tamanho));
        let tamanho = uso.recentes.iter().fold((0, 0), |m, (_, t)| (m.0.max(t.0), m.1.max(t.1)));
        if !uso.ligada {
            uso.ligada = true;
            p.set_enabled(true);
        }
        // Só muda de camada com uma diferença que se note, não a cada pixel de uma janela sendo redimensionada.
        let mudou = |a: u32, b: u32| a.abs_diff(b) * 5 > b;
        if mudou(tamanho.0, uso.tamanho.0) || mudou(tamanho.1, uso.tamanho.1) {
            uso.tamanho = tamanho;
            p.update_video_dimensions(TrackDimension(tamanho.0, tamanho.1));
        }
    }

    /// Para de baixar o vídeo que ninguém está vendo (chamada minimizada, por exemplo).
    pub fn poupar(&self) {
        let Some(p) = &self.publicacao else { return };
        let mut uso = self.uso.lock().unwrap();
        if uso.ligada && uso.ultimo.elapsed() > SEM_USO {
            uso.ligada = false;
            p.set_enabled(false);
        }
    }

    /// O primeiro quadro depois do `visto`, no tamanho do `lugar`: número (u32), giro (u16) e um JPEG. Vazio se não
    /// chegou nenhum a tempo; `None` se o vídeo acabou.
    pub async fn proximo(&self, visto: u32, lugar: Lugar) -> Option<Vec<u8>> {
        self.ajustar(lugar.camada());
        let mut ultimo = self.ultimo.clone();
        let novo = async { ultimo.wait_for(|q| q.as_ref().is_some_and(|q| q.numero != visto)).await.ok().and_then(|q| q.clone()) };
        let quadro = match tokio::time::timeout(ESPERA, novo).await {
            Err(_) => return Some(Vec::new()),
            Ok(q) => q?,
        };
        let pronto = tauri::async_runtime::spawn_blocking(move || comprimir(&quadro, lugar)).await;
        match pronto {
            Ok(Ok(bytes)) => Some(bytes),
            Ok(Err(e)) => { eprintln!("quadro: {e}"); Some(Vec::new()) }
            Err(_) => None,
        }
    }
}

/// O tamanho par que cabe em `limite` (ou o preenche, com `cobrir`) sem ampliar nem deformar.
pub fn ajustar((l, a): (u32, u32), (max_l, max_a): (u32, u32), cobrir: bool) -> (u32, u32) {
    let (na_largura, na_altura) = (f64::from(max_l) / f64::from(l), f64::from(max_a) / f64::from(a));
    let escala = if cobrir { na_largura.max(na_altura) } else { na_largura.min(na_altura) }.min(1.0);
    let par = |v: u32| (((f64::from(v) * escala).round() as u32) & !1).max(2);
    (par(l), par(a))
}

fn comprimir(q: &Quadro, lugar: Lugar) -> Result<Vec<u8>, turbojpeg::Error> {
    // Girado, a largura da tela limita a altura da imagem.
    let limite = if q.giro % 180 == 0 { (lugar.largura, lugar.altura) } else { (lugar.altura, lugar.largura) };
    let mut yuv = q.imagem.to_i420();
    let (l, a) = ajustar((q.imagem.width(), q.imagem.height()), (limite.0.max(16), limite.1.max(16)), lugar.cobrir);
    if (l, a) != (q.imagem.width(), q.imagem.height()) {
        yuv = yuv.scale(l as i32, a as i32);
    }
    // Passa por RGB porque o vídeo usa a faixa reduzida (16 a 235) e o JPEG, a cheia: direto, o preto sai cinza.
    let passo = l * 4;
    let mut bgra = vec![0u8; (passo * a) as usize];
    let ((py, pu, pv), (sy, su, sv)) = (yuv.data(), yuv.strides());
    yuv_helper::i420_to_argb(py, sy, pu, su, pv, sv, &mut bgra, passo, l as i32, a as i32);

    let mut jpeg = turbojpeg::Compressor::new()?;
    jpeg.set_quality(QUALIDADE)?;
    jpeg.set_subsamp(turbojpeg::Subsamp::Sub2x2)?;
    let imagem = turbojpeg::Image {
        pixels: bgra.as_slice(), width: l as usize, pitch: passo as usize, height: a as usize, format: turbojpeg::PixelFormat::BGRA,
    };
    let corpo = jpeg.compress_to_owned(imagem)?;
    let mut saida = Vec::with_capacity(corpo.len() + 6);
    saida.extend(q.numero.to_le_bytes());
    saida.extend(q.giro.to_le_bytes());
    saida.extend_from_slice(&corpo);
    Ok(saida)
}

#[cfg(test)]
mod testes {
    use super::ajustar;

    #[test]
    fn nunca_amplia_nem_deforma() {
        assert_eq!(ajustar((1920, 1080), (960, 960), false), (960, 540));
        assert_eq!(ajustar((1920, 1080), (605, 156), true), (604, 340));
        assert_eq!(ajustar((640, 360), (1920, 1080), false), (640, 360));
        assert_eq!(ajustar((1367, 769), (4000, 4000), false), (1366, 768));
    }
}
