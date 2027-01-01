//! Transcrição síncrona de áudios curtos (`POST /transcrever`), reutilizando o `Whisper` e o VAD do escriba.
//!
//! Aceita `multipart/form-data` (`audio` + `prompt` opcional) ou corpo binário cru (com `X-Prompt` opcional).
//! Converte formatos comprimidos (Opus/WebM, Ogg, M4A/MP4, MP3, AAC) para WAV 16 kHz mono via `ffmpeg`; WAV já
//! compatível passa direto. Fila limitada por semáforo para não degradar chamadas em andamento.

use std::fs;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{header, HeaderMap, StatusCode};
use axum::Json;
use serde_json::{json, Value};
use subtle::ConstantTimeEq;
use tokio::process::Command;
use tokio::sync::Semaphore;
use tracing::{info, warn};

use crate::corte::TAXA;
use crate::{env, Escriba, Resultado};

/// Tamanho máximo do áudio aceito (10 MB).
pub const AUDIO_MAX_BYTES: usize = 10 * 1024 * 1024;
/// Limite do corpo HTTP (folga para multipart e cabeçalhos).
pub const LIMITE_CORPO: usize = AUDIO_MAX_BYTES + 256 * 1024;
const TEMPO_FFMPEG: Duration = Duration::from_secs(30);
/// Abaixo disto, o arquivo é silêncio digital absoluto (sem energia nenhuma).
const PICO_MINIMO: i16 = 10;

static CONTADOR_TMP: AtomicU64 = AtomicU64::new(1);

pub struct ControleAudio {
    semaforo: Arc<Semaphore>,
    esperando: Arc<AtomicUsize>,
    fila_max: usize,
    max_ms: u64,
    ffmpeg: String,
}

impl ControleAudio {
    pub fn do_ambiente() -> Resultado<Self> {
        let concorrencia: usize = env("ESCRIBA_CONCORRENCIA", "1").parse().map_err(|e| format!("ESCRIBA_CONCORRENCIA: {e}"))?;
        let fila_max: usize = env("ESCRIBA_FILA_MAX", "8").parse().map_err(|e| format!("ESCRIBA_FILA_MAX: {e}"))?;
        let max_s: u64 = env("ESCRIBA_AUDIO_MAX_S", "180").parse().map_err(|e| format!("ESCRIBA_AUDIO_MAX_S: {e}"))?;
        Ok(Self {
            semaforo: Arc::new(Semaphore::new(concorrencia.clamp(1, 2))),
            esperando: Arc::new(AtomicUsize::new(0)),
            fila_max: fila_max.max(1),
            max_ms: max_s.saturating_mul(1000),
            ffmpeg: env("ESCRIBA_FFMPEG", "ffmpeg"),
        })
    }

    fn tentar_entrar(&self) -> Option<GuardaFila> {
        loop {
            let atual = self.esperando.load(Ordering::Acquire);
            if atual >= self.fila_max {
                return None;
            }
            if self.esperando.compare_exchange(atual, atual + 1, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                return Some(GuardaFila(Arc::clone(&self.esperando)));
            }
        }
    }
}

struct GuardaFila(Arc<AtomicUsize>);

impl Drop for GuardaFila {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Release);
    }
}

struct PastaTemporaria(PathBuf);

impl PastaTemporaria {
    fn criar() -> std::io::Result<Self> {
        let n = CONTADOR_TMP.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("escriba-audio-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir)?;
        Ok(Self(dir))
    }

    fn caminho(&self) -> &Path {
        &self.0
    }
}

impl Drop for PastaTemporaria {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Magic bytes dos contêineres/codecs de áudio suportados (WebM/MKV, Ogg, WAV, MP4/M4A, FLAC, MP3/AAC, AMR).
pub fn magic_valido(b: &[u8]) -> bool {
    if b.len() < 4 {
        return false;
    }
    b.starts_with(&[0x1A, 0x45, 0xDF, 0xA3])
        || b.starts_with(b"OggS")
        || (b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WAVE")
        || (b.len() >= 12 && &b[4..8] == b"ftyp")
        || b.starts_with(b"fLaC")
        || b.starts_with(b"ID3")
        || b.starts_with(b"#!AMR")
        || (b[0] == 0xFF && (b[1] & 0xE0) == 0xE0)
}

fn decodificar_percent(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(a), Some(b)) = ((bytes[i + 1] as char).to_digit(16), (bytes[i + 2] as char).to_digit(16))
        {
            out.push(((a << 4) | b) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn boundary_de(ct: &str) -> Option<String> {
    if !ct.to_ascii_lowercase().starts_with("multipart/form-data") {
        return None;
    }
    for parte in ct.split(';').skip(1) {
        let p = parte.trim();
        if let Some((k, v)) = p.split_once('=')
            && k.trim().eq_ignore_ascii_case("boundary")
        {
            let b = v.trim().trim_matches('"');
            if !b.is_empty() {
                return Some(b.to_owned());
            }
        }
    }
    None
}

fn nome_campo(cabecalhos: &str) -> Option<String> {
    for linha in cabecalhos.lines() {
        let Some((k, v)) = linha.split_once(':') else { continue };
        if !k.trim().eq_ignore_ascii_case("content-disposition") {
            continue;
        }
        for param in v.split(';').skip(1) {
            if let Some((pk, pv)) = param.trim().split_once('=')
                && pk.trim().eq_ignore_ascii_case("name")
            {
                return Some(pv.trim().trim_matches('"').to_owned());
            }
        }
    }
    None
}

fn achar(palheiro: &[u8], agulha: &[u8]) -> Option<usize> {
    palheiro.windows(agulha.len()).position(|w| w == agulha)
}

fn parse_multipart(corpo: &[u8], boundary: &str) -> Result<(Vec<u8>, Option<String>), &'static str> {
    let delim = format!("--{boundary}").into_bytes();
    let mut pos = achar(corpo, &delim).ok_or("multipart_invalido")?;
    let mut audio: Option<Vec<u8>> = None;
    let mut prompt: Option<String> = None;

    while pos < corpo.len() {
        pos += delim.len();
        if corpo[pos..].starts_with(b"--") {
            break;
        }
        if corpo[pos..].starts_with(b"\r\n") {
            pos += 2;
        } else if corpo[pos..].starts_with(b"\n") {
            pos += 1;
        } else {
            return Err("multipart_invalido");
        }
        let resto = &corpo[pos..];
        let (fim_cab, pulo) = match achar(resto, b"\r\n\r\n") {
            Some(i) => (i, 4),
            None => match achar(resto, b"\n\n") {
                Some(i) => (i, 2),
                None => return Err("multipart_invalido"),
            },
        };
        let cab_str = String::from_utf8_lossy(&resto[..fim_cab]);
        let inicio_dados = pos + fim_cab + pulo;
        let prox = achar(&corpo[inicio_dados..], &delim).ok_or("multipart_invalido")?;
        let mut fim_dados = inicio_dados + prox;
        if fim_dados >= inicio_dados + 2 && &corpo[fim_dados - 2..fim_dados] == b"\r\n" {
            fim_dados -= 2;
        } else if fim_dados >= inicio_dados + 1 && corpo[fim_dados - 1] == b'\n' {
            fim_dados -= 1;
        }
        let dados = &corpo[inicio_dados..fim_dados];
        if let Some(campo) = nome_campo(&cab_str) {
            match campo.as_str() {
                "audio" => audio = Some(dados.to_vec()),
                "prompt" => prompt = Some(String::from_utf8_lossy(dados).into_owned()),
                _ => {}
            }
        }
        pos = inicio_dados + prox;
    }
    Ok((audio.ok_or("audio_ausente")?, prompt))
}

fn extrair_entrada(cabecalhos: &HeaderMap, corpo: &[u8]) -> Result<(Vec<u8>, Option<String>), &'static str> {
    let ct = cabecalhos.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    if let Some(boundary) = boundary_de(ct) {
        return parse_multipart(corpo, &boundary);
    }
    let prompt = cabecalhos.get("x-prompt").and_then(|v| v.to_str().ok()).map(decodificar_percent);
    Ok((corpo.to_vec(), prompt))
}

/// Analisa um WAV 16 kHz mono 16-bit PCM: devolve `(duracao_ms, tem_som)`.
fn inspecionar_wav(bytes: &[u8]) -> Option<(u64, bool)> {
    let mut leitor = hound::WavReader::new(Cursor::new(bytes)).ok()?;
    let spec = leitor.spec();
    if spec.channels != 1 || spec.sample_rate != TAXA || spec.bits_per_sample != 16 || spec.sample_format != hound::SampleFormat::Int {
        return None;
    }
    let mut amostras = 0u64;
    let mut tem_som = false;
    for s in leitor.samples::<i16>() {
        let v = s.ok()?;
        amostras += 1;
        if v.saturating_abs() >= PICO_MINIMO {
            tem_som = true;
        }
    }
    let duracao_ms = amostras * 1000 / u64::from(TAXA);
    Some((duracao_ms, tem_som))
}

async fn preparar_wav(entrada: &[u8], pasta: &Path, ffmpeg: &str) -> Result<(PathBuf, u64, bool), (&'static str, String)> {
    let wav = pasta.join("audio.wav");
    if let Some((duracao_ms, tem_som)) = inspecionar_wav(entrada) {
        fs::write(&wav, entrada).map_err(|e| ("erro_interno", format!("gravar wav: {e}")))?;
        return Ok((wav, duracao_ms, tem_som));
    }
    let bruto = pasta.join("entrada.bin");
    fs::write(&bruto, entrada).map_err(|e| ("erro_interno", format!("gravar entrada: {e}")))?;
    let mut cmd = Command::new(ffmpeg);
    cmd.args(["-nostdin", "-y", "-i"])
        .arg(&bruto)
        .args(["-vn", "-ar", "16000", "-ac", "1", "-c:a", "pcm_s16le", "-f", "wav"])
        .arg(&wav)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let processo = cmd.spawn().map_err(|e| ("erro_interno", format!("{ffmpeg}: {e}")))?;
    let saida = tokio::time::timeout(TEMPO_FFMPEG, processo.wait_with_output())
        .await
        .map_err(|_| ("audio_invalido", "conversão de áudio excedeu o tempo".into()))?
        .map_err(|e| ("erro_interno", format!("ffmpeg: {e}")))?;
    if !saida.status.success() {
        let err = String::from_utf8_lossy(&saida.stderr);
        let detalhe = err.lines().last().unwrap_or("formato inválido").to_owned();
        return Err(("audio_invalido", detalhe));
    }
    let bytes_wav = fs::read(&wav).map_err(|e| ("erro_interno", format!("ler wav: {e}")))?;
    let (duracao_ms, tem_som) = inspecionar_wav(&bytes_wav).ok_or(("audio_invalido", "WAV convertido inválido".into()))?;
    Ok((wav, duracao_ms, tem_som))
}

pub async fn transcrever(State(escriba): State<Arc<Escriba>>, cabecalhos: HeaderMap, corpo: Bytes) -> (StatusCode, Json<Value>) {
    let autorizacao = cabecalhos.get(header::AUTHORIZATION).map_or(&b""[..], |v| v.as_bytes());
    if !bool::from(autorizacao.ct_eq(format!("Bearer {}", escriba.token).as_bytes())) {
        return (StatusCode::UNAUTHORIZED, Json(json!({ "erro": "token" })));
    }
    let (audio, prompt) = match extrair_entrada(&cabecalhos, &corpo) {
        Ok(v) => v,
        Err(codigo) => return (StatusCode::BAD_REQUEST, Json(json!({ "erro": codigo }))),
    };
    if audio.is_empty() {
        return (StatusCode::BAD_REQUEST, Json(json!({ "erro": "arquivo_vazio" })));
    }
    if audio.len() > AUDIO_MAX_BYTES {
        return (StatusCode::PAYLOAD_TOO_LARGE, Json(json!({ "erro": "audio_grande" })));
    }
    if !magic_valido(&audio) {
        return (StatusCode::BAD_REQUEST, Json(json!({ "erro": "audio_invalido" })));
    }
    let Some(_guarda_fila) = escriba.audio.tentar_entrar() else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "erro": "ocupado" })));
    };
    let Ok(_vaga) = escriba.audio.semaforo.acquire().await else {
        return (StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "erro": "ocupado" })));
    };
    let pasta = match PastaTemporaria::criar() {
        Ok(p) => p,
        Err(e) => return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "erro": format!("pasta temp: {e}") }))),
    };
    let comeco = Instant::now();
    let (wav, duracao_ms, tem_som) = match preparar_wav(&audio, pasta.caminho(), &escriba.audio.ffmpeg).await {
        Ok(v) => v,
        Err(("audio_invalido", detalhe)) => {
            return (StatusCode::BAD_REQUEST, Json(json!({ "erro": "audio_invalido", "detalhe": detalhe })));
        }
        Err((_, detalhe)) => {
            warn!("preparar áudio falhou: {detalhe}");
            return (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "erro": "erro_interno", "detalhe": detalhe })));
        }
    };
    if duracao_ms > escriba.audio.max_ms {
        return (StatusCode::BAD_REQUEST, Json(json!({ "erro": "audio_longo", "duracao_ms": duracao_ms })));
    }
    if !tem_som || duracao_ms < 100 {
        return (StatusCode::OK, Json(json!({ "transcricao": "", "duracao_ms": duracao_ms })));
    }
    let chamada_ativa = escriba.fila.tamanho() > 0 || escriba.sessoes().values().any(|s| !s.is_finished());
    let threads = if chamada_ativa { escriba.motor.threads().min(2).max(1) } else { escriba.motor.threads() };
    match escriba.motor.transcrever_com_prompt(&[wav], prompt.as_deref(), Some(threads)).await {
        Ok(t) => {
            let texto = t
                .segmentos
                .into_iter()
                .flatten()
                .map(|s| s.texto)
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            info!("áudio transcrito ({duracao_ms} ms) em {} ms ({} chars)", comeco.elapsed().as_millis(), texto.chars().count());
            (StatusCode::OK, Json(json!({ "transcricao": texto, "duracao_ms": duracao_ms })))
        }
        Err(e) => {
            warn!("transcrição de áudio falhou: {e}");
            (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "erro": "transcricao_falhou", "detalhe": e.to_string() })))
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::corte::Trecho;

    fn wav_bytes(amostras: &[i16]) -> Vec<u8> {
        let pasta = tempfile::tempdir().unwrap();
        let arquivo = pasta.path().join("t.wav");
        Trecho { inicio: 0.0, audio: amostras.to_vec() }.gravar(&arquivo).unwrap();
        fs::read(&arquivo).unwrap()
    }

    #[test]
    fn magic_bytes_aceitos_e_recusados() {
        assert!(magic_valido(&[0x1A, 0x45, 0xDF, 0xA3, 0x01]));
        assert!(magic_valido(b"OggS\x00\x02"));
        assert!(magic_valido(b"RIFF\x24\x00\x00\x00WAVEfmt "));
        assert!(magic_valido(b"\x00\x00\x00\x20ftypM4A "));
        assert!(magic_valido(b"ID3\x03\x00"));
        assert!(magic_valido(&[0xFF, 0xFB, 0x90, 0x00]));
        assert!(magic_valido(b"fLaC\x00\x00"));
        assert!(!magic_valido(b""));
        assert!(!magic_valido(b"<html>oi</html>"));
        assert!(!magic_valido(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn multipart_extrai_audio_e_prompt() {
        let wav = wav_bytes(&[0; 160]);
        let mut corpo = Vec::new();
        corpo.extend_from_slice(b"--abc123\r\nContent-Disposition: form-data; name=\"prompt\"\r\n\r\nLume, Prisma\r\n");
        corpo.extend_from_slice(b"--abc123\r\nContent-Disposition: form-data; name=\"audio\"; filename=\"a.wav\"\r\nContent-Type: audio/wav\r\n\r\n");
        corpo.extend_from_slice(&wav);
        corpo.extend_from_slice(b"\r\n--abc123--\r\n");
        let mut h = HeaderMap::new();
        h.insert(header::CONTENT_TYPE, "multipart/form-data; boundary=abc123".parse().unwrap());
        let (a, p) = extrair_entrada(&h, &corpo).unwrap();
        assert_eq!(a, wav);
        assert_eq!(p.as_deref(), Some("Lume, Prisma"));
    }

    #[test]
    fn wav_silencio_e_duracao() {
        let mudo = wav_bytes(&vec![0i16; 16_000]);
        assert_eq!(inspecionar_wav(&mudo), Some((1000, false)));
        let som = wav_bytes(&vec![1500i16; 8_000]);
        assert_eq!(inspecionar_wav(&som), Some((500, true)));
    }
}
