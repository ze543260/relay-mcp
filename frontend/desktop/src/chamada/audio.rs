//! O som da chamada: toca as vozes, cada uma no volume escolhido, e captura o microfone com o cancelamento de eco do
//! WebRTC. Pelo PulseAudio, que o PipeWire também atende.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{self, TryRecvError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use libpulse_binding::def::BufferAttr;
use libpulse_binding::error::PAErr;
use libpulse_binding::sample::{Format, Spec};
use libpulse_binding::stream::Direction;
use libpulse_simple_binding::Simple;
use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use livekit::webrtc::audio_track::RtcAudioTrack;
use livekit::webrtc::native::apm::AudioProcessingModule;
use serde::Deserialize;
use tokio::sync::oneshot;
use voz::Voz;

pub const TAXA: u32 = 48_000;
/// Amostras por canal em 10 ms, o passo do WebRTC.
pub const PASSO: usize = TAXA as usize / 100;
const ESTEREO: usize = 2;
/// Voz guardada antes de começar a tocar (cobre a oscilação da rede) e o máximo antes de descartar o atraso.
const FOLGA: usize = 2 * PASSO * ESTEREO;
const LIMITE: usize = 12 * PASSO * ESTEREO;
/// Do alto-falante ao microfone, somando as duas filas do PulseAudio: ponto de partida do cancelamento de eco.
const ATRASO_MS: i32 = 60;
const CHEIO: f32 = 32_768.0;
/// Acima disto por quadro de 10 ms, o filtro completo não acompanha a fala.
const GASTO_MAX_MS: f32 = 8.0;
/// O mesmo modelo que o web baixa.
const MODELO: &[u8] = include_bytes!("../../../web/src/features/chamadas/voz/modelo.bin");

/// "voz": filtros de voz. "alta": estéreo sem filtro nenhum, para música ou instrumento.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Modo {
    Voz,
    Alta,
}

impl Modo {
    pub fn canais(self) -> u32 {
        match self {
            Self::Voz => 1,
            Self::Alta => 2,
        }
    }
}

/// O que tratar na voz; a pessoa liga e desliga cada um.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
pub struct Ajustes {
    pub ruido: bool,
    pub nivel: bool,
}

/// O cancelamento de eco do WebRTC, com os outros filtros dele se pedidos.
fn filtros(a: Ajustes) -> AudioProcessingModule {
    let mut apm = AudioProcessingModule::new(true, a.nivel, true, a.ruido);
    let _ = apm.set_stream_delay_ms(ATRASO_MS);
    apm
}

/// Uma voz (ou o som de uma tela) tocando.
struct Canal {
    fila: Arc<Mutex<VecDeque<i16>>>,
    /// `f32` em bits.
    ganho: AtomicU32,
    tarefa: tauri::async_runtime::JoinHandle<()>,
}

impl Drop for Canal {
    fn drop(&mut self) {
        self.tarefa.abort();
    }
}

/// Soma o que cada um manda e toca. Vive enquanto a chamada durar.
pub struct Mesa {
    canais: Mutex<HashMap<String, Arc<Canal>>>,
    eco: Mutex<AudioProcessingModule>,
    parar: AtomicBool,
}

fn abrir(direcao: Direction, canais: usize, nome: &str) -> Result<Simple, PAErr> {
    let spec = Spec { format: Format::S16NE, channels: canais as u8, rate: TAXA };
    let bytes = |passos: usize| (passos * PASSO * canais * size_of::<i16>()) as u32;
    let fila = BufferAttr { maxlength: u32::MAX, tlength: bytes(4), prebuf: u32::MAX, minreq: bytes(1), fragsize: bytes(1) };
    Simple::new(None, "Relay", direcao, None, nome, &spec, None, Some(&fila))
}

/// As amostras como o PulseAudio quer: bytes na ordem da máquina.
fn em_bytes(amostras: &[i16], saida: &mut Vec<u8>) {
    saida.clear();
    saida.extend(amostras.iter().flat_map(|a| a.to_ne_bytes()));
}

fn de_bytes(bytes: &[u8], saida: &mut [i16]) {
    for (a, b) in saida.iter_mut().zip(bytes.chunks_exact(2)) {
        *a = i16::from_ne_bytes([b[0], b[1]]);
    }
}

impl Mesa {
    pub fn nova() -> Arc<Self> {
        let mesa = Arc::new(Self { canais: Mutex::default(), eco: Mutex::new(filtros(Ajustes::default())), parar: AtomicBool::new(false) });
        let alto_falante = mesa.clone();
        std::thread::Builder::new().name("relay-som".into()).spawn(move || alto_falante.tocar()).expect("thread do som");
        mesa
    }

    pub fn fechar(&self) {
        self.parar.store(true, Ordering::Relaxed);
        self.canais.lock().unwrap().clear();
    }

    pub fn ligar(&self, sid: &str, trilha: RtcAudioTrack, ganho: f32) {
        let fila = Arc::new(Mutex::new(VecDeque::new()));
        let chegando = fila.clone();
        let tarefa = tauri::async_runtime::spawn(async move {
            let mut som = NativeAudioStream::new(trilha, TAXA as i32, ESTEREO as i32);
            while let Some(quadro) = som.next().await {
                let mut fila = chegando.lock().unwrap();
                fila.extend(quadro.data.iter());
                // Os relógios da rede e da placa não batem: o excesso sai em vez de virar atraso.
                if fila.len() > LIMITE {
                    let sobra = fila.len() - FOLGA;
                    fila.drain(..sobra);
                }
            }
        });
        let canal = Arc::new(Canal { fila, ganho: AtomicU32::new(ganho.to_bits()), tarefa });
        self.canais.lock().unwrap().insert(sid.to_owned(), canal);
    }

    pub fn desligar(&self, sid: &str) {
        self.canais.lock().unwrap().remove(sid);
    }

    pub fn volume(&self, sid: &str, ganho: f32) {
        if let Some(c) = self.canais.lock().unwrap().get(sid) {
            c.ganho.store(ganho.to_bits(), Ordering::Relaxed);
        }
    }

    /// Soma 10 ms de todos em `saida`. Quem ainda não juntou a folga (ou ficou sem som) entra como silêncio.
    fn somar(&self, soma: &mut [f32], comecou: &mut HashMap<String, bool>) {
        soma.fill(0.0);
        let canais: Vec<(String, Arc<Canal>)> = self.canais.lock().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        comecou.retain(|k, _| canais.iter().any(|(c, _)| c == k));
        for (sid, canal) in canais {
            let mut fila = canal.fila.lock().unwrap();
            let tocando = comecou.entry(sid).or_default();
            *tocando = fila.len() >= if *tocando { soma.len() } else { FOLGA };
            if !*tocando {
                continue;
            }
            let ganho = f32::from_bits(canal.ganho.load(Ordering::Relaxed));
            for (s, a) in soma.iter_mut().zip(fila.drain(..PASSO * ESTEREO)) {
                *s += f32::from(a) * ganho;
            }
        }
    }

    fn tocar(&self) {
        let mut soma = vec![0f32; PASSO * ESTEREO];
        let mut quadro = vec![0i16; PASSO * ESTEREO];
        let (mut bytes, mut comecou) = (Vec::new(), HashMap::new());
        while !self.parar.load(Ordering::Relaxed) {
            let saida = match abrir(Direction::Playback, ESTEREO, "Chamada") {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("alto-falante: {e}");
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
            };
            while !self.parar.load(Ordering::Relaxed) {
                self.somar(&mut soma, &mut comecou);
                for (q, s) in quadro.iter_mut().zip(&soma) {
                    *q = s.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
                }
                em_bytes(&quadro, &mut bytes);
                // O que vai tocar é a referência do que o microfone deve ignorar.
                let _ = self.eco.lock().unwrap().process_reverse_stream(&mut quadro, TAXA as i32, ESTEREO as i32);
                // Bloqueia até caber: é o que dá o ritmo. Um erro é o dispositivo que sumiu; reabre no que ficou.
                if let Err(e) = saida.write(&bytes) {
                    eprintln!("alto-falante: {e}");
                    break;
                }
            }
        }
    }
}

/// O microfone de uma chamada. A thread dele vive enquanto ele viver, porque guarda o modelo que tira o ruído (abrir o
/// modelo a cada vez cortaria a primeira palavra); já a captura só existe com o microfone aberto, e o indicador do
/// sistema apaga quando ele fecha.
pub struct Microfone(mpsc::Sender<Pedido>);

enum Pedido {
    Abrir(Ajustes, oneshot::Sender<Result<(), String>>),
    Fechar,
}

impl Microfone {
    /// `basico` fica verdadeiro se o computador não der conta do filtro completo.
    pub fn novo(fonte: NativeAudioSource, modo: Modo, mesa: Arc<Mesa>, basico: Arc<AtomicBool>) -> std::io::Result<Self> {
        let (pedir, pedidos) = mpsc::channel();
        std::thread::Builder::new().name("relay-microfone".into()).spawn(move || {
            let mut tratamento = Tratamento { mesa, basico, ajustes: None, voz: None, gasto: 0.0 };
            while let Ok(pedido) = pedidos.recv() {
                let Pedido::Abrir(ajustes, resposta) = pedido else { continue };
                if modo == Modo::Voz {
                    tratamento.ajustar(ajustes);
                }
                match abrir(Direction::Record, modo.canais() as usize, "Microfone") {
                    Ok(entrada) => {
                        let _ = resposta.send(Ok(()));
                        capturar(&entrada, &fonte, modo, &mut tratamento, &pedidos);
                    }
                    Err(e) => { let _ = resposta.send(Err(format!("{e}"))); }
                }
            }
        })?;
        Ok(Self(pedir))
    }

    /// Com ele já aberto, só troca os ajustes.
    pub async fn abrir(&self, ajustes: Ajustes) -> Result<(), String> {
        let (resposta, resultado) = oneshot::channel();
        self.0.send(Pedido::Abrir(ajustes, resposta)).map_err(|e| e.to_string())?;
        resultado.await.map_err(|e| e.to_string())?
    }

    pub fn fechar(&self) {
        let _ = self.0.send(Pedido::Fechar);
    }
}

/// A voz pela mesma cadeia do web (`frontend/voz`): tira o ruído e nivela. O eco fica com o WebRTC, que sabe o que sai
/// no alto-falante.
struct Tratamento {
    mesa: Arc<Mesa>,
    basico: Arc<AtomicBool>,
    ajustes: Option<Ajustes>,
    voz: Option<Voz>,
    /// Média do tempo de cada quadro, em ms.
    gasto: f32,
}

impl Tratamento {
    fn ajustar(&mut self, a: Ajustes) {
        if self.ajustes == Some(a) {
            return;
        }
        self.ajustes = Some(a);
        self.voz = None;
        self.gasto = 0.0;
        if (a.ruido || a.nivel) && !self.basico.load(Ordering::Relaxed) {
            match Voz::nova(a.ruido.then_some(MODELO), a.nivel) {
                Ok(v) => self.voz = Some(v),
                Err(e) => self.recusar(&format!("{e}")),
            }
        }
        self.filtrar();
    }

    /// Dois supressores seguidos estragam a voz e dois ganhos automáticos brigam: os do WebRTC só valem sem os do relay.
    fn filtrar(&self) {
        let a = self.ajustes.filter(|_| self.voz.is_none()).unwrap_or_default();
        *self.mesa.eco.lock().unwrap() = filtros(a);
    }

    fn recusar(&mut self, motivo: &str) {
        eprintln!("voz com os filtros básicos: {motivo}");
        self.basico.store(true, Ordering::Relaxed);
        self.voz = None;
    }

    fn processar(&mut self, amostras: &mut [i16]) {
        {
            let mut eco = self.mesa.eco.lock().unwrap();
            let _ = eco.set_stream_delay_ms(ATRASO_MS);
            let _ = eco.process_stream(amostras, TAXA as i32, 1);
        }
        let Some(voz) = &mut self.voz else { return };
        let inicio = Instant::now();
        for (q, a) in voz.quadro().iter_mut().zip(amostras.iter()) {
            *q = f32::from(*a) / CHEIO;
        }
        let feito = voz.processar();
        if feito.is_ok() {
            for (a, q) in amostras.iter_mut().zip(voz.quadro().iter()) {
                *a = (q * CHEIO).clamp(-CHEIO, CHEIO - 1.0) as i16;
            }
        }
        self.gasto += (inicio.elapsed().as_secs_f32() * 1e3 - self.gasto) * 0.01;
        let motivo = match feito {
            Err(e) => format!("{e}"),
            Ok(()) if self.gasto > GASTO_MAX_MS => format!("{:.1} ms por quadro de 10 ms", self.gasto),
            Ok(()) => return,
        };
        self.recusar(&motivo);
        self.filtrar();
    }
}

/// Até fechar. Ajustes novos entram com o microfone aberto.
fn capturar(entrada: &Simple, fonte: &NativeAudioSource, modo: Modo, tratamento: &mut Tratamento, pedidos: &mpsc::Receiver<Pedido>) {
    let canais = modo.canais();
    let mut bytes = vec![0u8; PASSO * canais as usize * size_of::<i16>()];
    let mut quadro = AudioFrame::new(TAXA, canais, PASSO as u32);
    loop {
        match pedidos.try_recv() {
            Ok(Pedido::Abrir(ajustes, resposta)) => {
                if modo == Modo::Voz {
                    tratamento.ajustar(ajustes);
                    // O que chegou durante a troca sairia atrasado.
                    let _ = entrada.flush();
                }
                let _ = resposta.send(Ok(()));
            }
            Ok(Pedido::Fechar) | Err(TryRecvError::Disconnected) => return,
            Err(TryRecvError::Empty) => {}
        }
        if let Err(e) = entrada.read(&mut bytes) {
            eprintln!("microfone: {e}");
            std::thread::sleep(Duration::from_millis(200));
            continue;
        }
        let amostras = quadro.data.to_mut();
        de_bytes(&bytes, amostras);
        if modo == Modo::Voz {
            tratamento.processar(amostras);
        }
        // Sem fila (queue_size_ms = 0) a entrega é na hora; o `await` não espera nada.
        if let Err(e) = tauri::async_runtime::block_on(fonte.capture_frame(&quadro)) {
            eprintln!("microfone: {e}");
        }
    }
}
