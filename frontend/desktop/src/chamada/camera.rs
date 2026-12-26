//! Câmera pelo V4L2, direto do kernel: sem depender de plugin nenhum do sistema.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use livekit::webrtc::native::yuv_helper;
use livekit::webrtc::video_frame::{I420Buffer, VideoFrame, VideoRotation};
use livekit::webrtc::video_source::VideoResolution;
use livekit::webrtc::video_source::native::NativeVideoSource;
use tokio::sync::oneshot;
use v4l::buffer::Type;
use v4l::io::traits::CaptureStream;
use v4l::prelude::MmapStream;
use v4l::video::Capture;
use v4l::video::capture::Parameters;
use v4l::{Device, Format, FourCC};

use super::em_thread;
use super::tela::Preset;

const MJPG: FourCC = FourCC { repr: *b"MJPG" };
const YUYV: FourCC = FourCC { repr: *b"YUYV" };

pub struct Captura(Arc<AtomicBool>);

impl Drop for Captura {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

/// A primeira câmera que manda um formato conhecido, no tamanho mais próximo do pedido.
fn preparar(p: Preset) -> Result<(Device, Format), String> {
    let mut motivo = "nenhuma câmera encontrada".to_owned();
    let mut nos = v4l::context::enum_devices();
    nos.sort_by_key(v4l::context::Node::index);
    for no in nos {
        let tentativa = || -> std::io::Result<Option<(Device, Format)>> {
            let camera = Device::with_path(no.path())?;
            let formatos: Vec<FourCC> = camera.enum_formats()?.into_iter().map(|f| f.fourcc).collect();
            // MJPG primeiro: em USB 2, o formato cru não passa de 720p a 10 fps.
            let Some(fourcc) = [MJPG, YUYV].into_iter().find(|f| formatos.contains(f)) else { return Ok(None) };
            let aceito = camera.set_format(&Format::new(p.largura, p.altura, fourcc))?;
            // Nem toda câmera aceita escolher a taxa; a dela serve.
            let _ = camera.set_params(&Parameters::with_fps(p.fps));
            Ok(Some((camera, aceito)))
        };
        match tentativa() {
            Ok(Some(pronta)) => return Ok(pronta),
            Ok(None) => {}
            Err(e) => motivo = format!("{}: {e}", no.path().display()),
        }
    }
    Err(motivo)
}

fn de_mjpg(leitor: &mut turbojpeg::Decompressor, jpeg: &[u8]) -> Result<I420Buffer, turbojpeg::Error> {
    let cabecalho = leitor.read_header(jpeg)?;
    let (l, a) = (cabecalho.width & !1, cabecalho.height & !1);
    let passo = cabecalho.width * 4;
    let mut bgra = vec![0u8; passo * cabecalho.height];
    leitor.decompress(jpeg, turbojpeg::Image {
        pixels: bgra.as_mut_slice(), width: cabecalho.width, pitch: passo, height: cabecalho.height, format: turbojpeg::PixelFormat::BGRA,
    })?;
    let mut yuv = I420Buffer::new(l as u32, a as u32);
    let (sy, su, sv) = yuv.strides();
    let (y, u, v) = yuv.data_mut();
    yuv_helper::argb_to_i420(&bgra, passo as u32, y, sy, u, su, v, sv, l as i32, a as i32);
    Ok(yuv)
}

/// YUYV tem a cor em todas as linhas; o I420, em uma a cada duas.
fn de_yuyv(dados: &[u8], f: &Format) -> Option<I420Buffer> {
    let (l, a, passo) = ((f.width & !1) as usize, (f.height & !1) as usize, f.stride as usize);
    if l == 0 || dados.len() < passo * a {
        return None;
    }
    let mut yuv = I420Buffer::new(l as u32, a as u32);
    let (sy, su, sv) = yuv.strides();
    let (y, u, v) = yuv.data_mut();
    for (n, linha) in dados.chunks(passo).take(a).enumerate() {
        let destino = &mut y[n * sy as usize..][..l];
        for (d, par) in destino.chunks_exact_mut(2).zip(linha.chunks_exact(4)) {
            (d[0], d[1]) = (par[0], par[2]);
        }
        if n % 2 == 0 {
            let (lu, lv) = (&mut u[n / 2 * su as usize..][..l / 2], &mut v[n / 2 * sv as usize..][..l / 2]);
            for ((cu, cv), par) in lu.iter_mut().zip(lv).zip(linha.chunks_exact(4)) {
                (*cu, *cv) = (par[1], par[3]);
            }
        }
    }
    Some(yuv)
}

/// Liga a câmera. `ao_cair` avisa quando ela some (desplugada).
pub async fn abrir(p: Preset, ao_cair: impl Fn() + Send + 'static) -> Result<(Captura, NativeVideoSource), String> {
    let parar = Arc::new(AtomicBool::new(false));
    let captura = Captura(parar.clone());
    let (abriu, resultado) = oneshot::channel();
    let ligar = move || {
        let (camera, formato) = match preparar(p) {
            Ok(pronta) => pronta,
            Err(e) => { let _ = abriu.send(Err(e)); return }
        };
        let mut fluxo = match MmapStream::with_buffers(&camera, Type::VideoCapture, 4) {
            Ok(f) => f,
            Err(e) => { let _ = abriu.send(Err(e.to_string())); return }
        };
        let fonte = NativeVideoSource::new(VideoResolution { width: formato.width & !1, height: formato.height & !1 }, false);
        let _ = abriu.send(Ok(fonte.clone()));
        if let Err(e) = capturar(&mut fluxo, &formato, &fonte, &parar) {
            eprintln!("câmera: {e}");
            ao_cair();
        }
    };
    em_thread("relay-camera", ligar).map_err(|e| e.to_string())?;
    let fonte = resultado.await.map_err(|e| e.to_string())??;
    Ok((captura, fonte))
}

fn capturar(fluxo: &mut MmapStream<'_>, formato: &Format, fonte: &NativeVideoSource, parar: &AtomicBool) -> Result<(), String> {
    let mut leitor = turbojpeg::Decompressor::new().map_err(|e| e.to_string())?;
    while !parar.load(Ordering::Relaxed) {
        let (dados, sobre) = fluxo.next().map_err(|e| e.to_string())?;
        let dados = &dados[..(sobre.bytesused as usize).min(dados.len())];
        // Um quadro estragado no meio é comum em câmera USB: pula.
        let imagem = if formato.fourcc == MJPG { de_mjpg(&mut leitor, dados).ok() } else { de_yuyv(dados, formato) };
        if let Some(imagem) = imagem {
            fonte.capture_frame(&VideoFrame::new(VideoRotation::VideoRotation0, imagem));
        }
    }
    Ok(())
}
