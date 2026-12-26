//! O som do computador, para ir junto com a tela. Grava cada programa que está tocando, menos o próprio Relay: gravar a
//! saída inteira devolveria aos outros a voz deles.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet, VecDeque};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use libpulse_binding::callbacks::ListResult;
use libpulse_binding::context::subscribe::InterestMaskSet;
use libpulse_binding::context::{Context, FlagSet as OpcoesContexto, State as EstadoContexto};
use libpulse_binding::def::BufferAttr;
use libpulse_binding::mainloop::standard::{IterateResult, Mainloop};
use libpulse_binding::proplist::properties::{APPLICATION_NAME, APPLICATION_PROCESS_ID};
use libpulse_binding::sample::{Format, Spec};
use libpulse_binding::stream::{FlagSet as OpcoesFluxo, PeekResult, State as EstadoFluxo, Stream};
use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::AudioSourceOptions;
use livekit::webrtc::audio_source::native::NativeAudioSource;

use super::audio::{PASSO, TAXA};

const CANAIS: usize = 2;
/// Mais que isto guardado de um programa é atraso: descarta.
const LIMITE: usize = 10 * PASSO * CANAIS;
/// Reprocessadores de som tocam de novo o que já veio dos programas (com a chamada no meio).
const REPROCESSADORES: [&str; 3] = ["easyeffects", "easy effects", "pulseeffects"];

pub struct Captura(Arc<AtomicBool>);

impl Drop for Captura {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

pub fn abrir() -> std::io::Result<(Captura, NativeAudioSource)> {
    let fonte = NativeAudioSource::new(AudioSourceOptions::default(), TAXA, CANAIS as u32, 0);
    let parar = Arc::new(AtomicBool::new(false));
    let (saida, sinal) = (fonte.clone(), parar.clone());
    std::thread::Builder::new().name("relay-som-tela".into()).spawn(move || {
        if let Err(e) = gravar(&saida, &sinal) {
            eprintln!("som do computador: {e}");
        }
    })?;
    Ok((Captura(parar), fonte))
}

struct Programa {
    fluxo: Stream,
    fila: VecDeque<i16>,
}

/// Este processo ou um filho dele (o webview roda à parte).
fn e_do_relay(pid: &str) -> bool {
    let eu = std::process::id().to_string();
    let pai = std::fs::read_to_string(format!("/proc/{pid}/status"))
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("PPid:").map(|p| p.trim().to_owned())));
    pid == eu || pai.as_deref() == Some(eu.as_str())
}

fn girar(laco: &mut Mainloop) -> Result<(), String> {
    match laco.iterate(false) {
        IterateResult::Success(_) => Ok(()),
        IterateResult::Quit(_) => Err("o servidor de som encerrou".into()),
        IterateResult::Err(e) => Err(format!("{e}")),
    }
}

/// Começa a gravar um programa pelo monitor da saída em que ele toca.
fn gravar_programa(contexto: &mut Context, entrada: u32, saida: u32) -> Option<Programa> {
    let spec = Spec { format: Format::S16NE, channels: CANAIS as u8, rate: TAXA };
    let mut fluxo = Stream::new(contexto, "Som do computador", &spec, None)?;
    fluxo.set_monitor_stream(entrada).ok()?;
    let fila = BufferAttr {
        maxlength: u32::MAX, tlength: u32::MAX, prebuf: u32::MAX, minreq: u32::MAX, fragsize: (PASSO * CANAIS * size_of::<i16>()) as u32,
    };
    let opcoes = OpcoesFluxo::DONT_MOVE | OpcoesFluxo::ADJUST_LATENCY;
    fluxo.connect_record(Some(&saida.to_string()), Some(&fila), opcoes).ok()?;
    Some(Programa { fluxo, fila: VecDeque::new() })
}

fn ler(p: &mut Programa) {
    if p.fluxo.get_state() != EstadoFluxo::Ready {
        return;
    }
    loop {
        match p.fluxo.peek() {
            Ok(PeekResult::Data(d)) => p.fila.extend(d.chunks_exact(2).map(|b| i16::from_ne_bytes([b[0], b[1]]))),
            Ok(PeekResult::Hole(_)) => {}
            Ok(PeekResult::Empty) | Err(_) => break,
        }
        let _ = p.fluxo.discard();
    }
    if p.fila.len() > LIMITE {
        let sobra = p.fila.len() - 2 * PASSO * CANAIS;
        p.fila.drain(..sobra);
    }
}

fn gravar(fonte: &NativeAudioSource, parar: &AtomicBool) -> Result<(), String> {
    let mut laco = Mainloop::new().ok_or("sem laço do PulseAudio")?;
    let mut contexto = Context::new(&laco, "Relay").ok_or("sem contexto do PulseAudio")?;
    contexto.connect(None, OpcoesContexto::NOFLAGS, None).map_err(|e| format!("{e}"))?;
    while contexto.get_state() != EstadoContexto::Ready {
        if parar.load(Ordering::Relaxed) || matches!(contexto.get_state(), EstadoContexto::Failed | EstadoContexto::Terminated) {
            return Err("o servidor de som não respondeu".into());
        }
        girar(&mut laco)?;
        std::thread::sleep(Duration::from_millis(5));
    }

    // Programa que abriu, fechou ou mudou de saída: a lista é refeita.
    let mudou = Rc::new(Cell::new(true));
    let aviso = mudou.clone();
    contexto.set_subscribe_callback(Some(Box::new(move |_, _, _| aviso.set(true))));
    contexto.subscribe(InterestMaskSet::SINK_INPUT, |_| {});

    // Quem está tocando agora: entrada → saída. `None` enquanto a resposta não chega inteira.
    let lista: Rc<RefCell<(HashMap<u32, u32>, bool)>> = Rc::default();
    let mut programas: HashMap<(u32, u32), Programa> = HashMap::new();
    let mut recusados: HashSet<(u32, u32)> = HashSet::new();
    let mut quadro = AudioFrame::new(TAXA, CANAIS as u32, PASSO as u32);
    let mut proximo = Instant::now();

    while !parar.load(Ordering::Relaxed) {
        girar(&mut laco)?;

        if mudou.take() {
            *lista.borrow_mut() = Default::default();
            let destino = lista.clone();
            contexto.introspect().get_sink_input_info_list(move |r| match r {
                ListResult::Item(i) => {
                    let nome = i.proplist.get_str(APPLICATION_NAME).unwrap_or_default().to_lowercase();
                    let nosso = i.proplist.get_str(APPLICATION_PROCESS_ID).is_some_and(|p| e_do_relay(&p));
                    if !nosso && !REPROCESSADORES.iter().any(|r| nome.contains(r)) {
                        destino.borrow_mut().0.insert(i.index, i.sink);
                    }
                }
                ListResult::End | ListResult::Error => destino.borrow_mut().1 = true,
            });
        }
        if std::mem::take(&mut lista.borrow_mut().1) {
            let atuais: HashSet<(u32, u32)> = lista.borrow().0.iter().map(|(e, s)| (*e, *s)).collect();
            programas.retain(|k, _| atuais.contains(k));
            recusados.retain(|k| atuais.contains(k));
            for chave in atuais {
                if programas.contains_key(&chave) || recusados.contains(&chave) {
                    continue;
                }
                match gravar_programa(&mut contexto, chave.0, chave.1) {
                    Some(p) => { programas.insert(chave, p); }
                    None => { recusados.insert(chave); }
                }
            }
        }

        programas.values_mut().for_each(ler);
        if Instant::now() >= proximo {
            proximo += Duration::from_millis(10);
            let mut soma = [0i32; PASSO * CANAIS];
            for p in programas.values_mut().filter(|p| p.fila.len() >= PASSO * CANAIS) {
                for (s, a) in soma.iter_mut().zip(p.fila.drain(..PASSO * CANAIS)) {
                    *s += i32::from(a);
                }
            }
            for (q, s) in quadro.data.to_mut().iter_mut().zip(soma) {
                *q = s.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16;
            }
            tauri::async_runtime::block_on(fonte.capture_frame(&quadro)).map_err(|e| e.message)?;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    programas.values_mut().for_each(|p| { let _ = p.fluxo.disconnect(); });
    contexto.disconnect();
    Ok(())
}
