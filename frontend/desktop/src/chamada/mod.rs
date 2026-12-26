//! A chamada em Rust, com o SDK do LiveKit. O web continua dono da tela: manda os comandos (`comandos.rs`), recebe o
//! estado pelo evento `chamada` e busca os quadros de vídeo um a um.

mod audio;
mod camera;
pub mod comandos;
mod som_do_computador;
mod tela;
mod video;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use livekit::options::{AudioEncoding, DegradationPreference, VideoEncoding};
use livekit::prelude::*;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_source::AudioSourceOptions;
use livekit::webrtc::video_source::RtcVideoSource;
use livekit::webrtc::video_source::native::NativeVideoSource;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::{bandeja, janela};
use audio::{Ajustes, Mesa, Microfone, Modo};
use tela::{Desistencia, Preset};
use video::Trilha;

const EVENTO: &str = "chamada";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Fase {
    Ociosa,
    Conectada,
    Reconectando,
}

/// Por que a chamada acabou sem a pessoa pedir.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fim {
    OutroAparelho,
    Caiu,
}

/// O web traduz para a mensagem certa; o detalhe vai para o log.
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Falha {
    Conexao,
    Microfone,
    Camera,
    Tela,
    ForaDaChamada,
}

/// Roda uma captura numa thread própria, dentro do runtime: o SDK cria tarefas ao abrir uma fonte de vídeo.
fn em_thread(nome: &str, corpo: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    let runtime = tauri::async_runtime::handle();
    std::thread::Builder::new().name(nome.to_owned()).spawn(move || {
        let _dentro = runtime.inner().enter();
        corpo();
    })?;
    Ok(())
}

fn falha(tipo: Falha, detalhe: impl std::fmt::Display) -> Falha {
    eprintln!("chamada ({tipo:?}): {detalhe}");
    tipo
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Volume {
    voz: f32,
    tela: f32,
}

impl Volume {
    fn de(self, origem: TrackSource) -> f32 {
        if origem == TrackSource::ScreenshareAudio { self.tela } else { self.voz }.clamp(0.0, 1.0)
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Pessoa {
    identidade: String,
    nome: String,
    eu: bool,
    falando: bool,
    microfone: bool,
    camera: bool,
    tela: bool,
    som_tela: bool,
}

#[derive(Debug, Clone, Serialize)]
struct Imagem {
    identidade: String,
    nome: String,
    trilha: String,
}

/// A chamada como o web a vê.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Retrato {
    fase: Fase,
    sala: Option<String>,
    fim: Option<Fim>,
    pessoas: Vec<Pessoa>,
    microfone: bool,
    voz_basica: bool,
    camera: bool,
    compartilhando: bool,
    telas: Vec<Imagem>,
    cameras: Vec<Imagem>,
    metadados: String,
}

impl Retrato {
    fn ociosa(fim: Option<Fim>) -> Self {
        Self {
            fase: Fase::Ociosa, sala: None, fim, pessoas: vec![], microfone: false, voz_basica: false, camera: false, compartilhando: false,
            telas: vec![], cameras: vec![], metadados: String::new(),
        }
    }
}

struct Voz {
    modo: Modo,
    ajustes: Ajustes,
    fonte: NativeAudioSource,
    microfone: Microfone,
}

struct CameraLigada {
    previa: Arc<Trilha>,
    _captura: camera::Captura,
}

struct TelaLigada {
    previa: Arc<Trilha>,
    _captura: tela::Captura,
    _som: Option<som_do_computador::Captura>,
}

struct Sessao {
    canal: String,
    sala: Room,
    mesa: Arc<Mesa>,
    fase: Mutex<Fase>,
    /// Vídeos dos outros, pelo id da trilha.
    videos: Mutex<HashMap<String, Arc<Trilha>>>,
    volumes: Mutex<HashMap<String, Volume>>,
    voz: tokio::sync::Mutex<Option<Voz>>,
    /// O computador não deu conta do filtro completo da voz.
    voz_basica: Arc<AtomicBool>,
    camera: Mutex<Option<CameraLigada>>,
    tela: Mutex<Option<TelaLigada>>,
    escolhendo_tela: AtomicBool,
    encerrada: AtomicBool,
}

/// Uma chamada por vez, no app inteiro.
#[derive(Default)]
pub struct Chamadas {
    atual: Mutex<Option<Arc<Sessao>>>,
    /// Muda a cada entrada e saída: uma conexão que demorou e já foi trocada por outra é descartada.
    geracao: AtomicU64,
}

impl Chamadas {
    fn atual(&self) -> Result<Arc<Sessao>, Falha> {
        self.atual.lock().unwrap().clone().ok_or(Falha::ForaDaChamada)
    }
}

fn aberta(p: Option<TrackPublication>) -> bool {
    p.is_some_and(|p| !p.is_muted())
}

/// O mesmo para mim e para os outros: o que importa de cada pessoa na chamada.
fn retratar(p: &Participant, eu: bool) -> Pessoa {
    let publicacoes = p.track_publications();
    let de = |origem: TrackSource| publicacoes.values().find(|x| x.source() == origem).cloned();
    let identidade = p.identity().to_string();
    let nome = p.name();
    Pessoa {
        nome: if nome.is_empty() { identidade.clone() } else { nome },
        identidade,
        eu,
        falando: p.is_speaking(),
        microfone: aberta(de(TrackSource::Microphone)),
        camera: aberta(de(TrackSource::Camera)),
        tela: de(TrackSource::Screenshare).is_some(),
        som_tela: de(TrackSource::ScreenshareAudio).is_some(),
    }
}

impl Sessao {
    fn retrato(&self) -> Retrato {
        let mut outros: Vec<RemoteParticipant> = self.sala.remote_participants().into_values().collect();
        outros.sort_by_key(|p| (p.joined_at(), p.identity().to_string()));

        let eu = retratar(&Participant::Local(self.sala.local_participant()), true);
        let imagem = |p: &Pessoa, trilha: &Trilha| Imagem { identidade: p.identidade.clone(), nome: p.nome.clone(), trilha: trilha.id.clone() };
        let previa_tela = self.tela.lock().unwrap().as_ref().map(|t| imagem(&eu, &t.previa));
        let previa_camera = self.camera.lock().unwrap().as_ref().map(|c| imagem(&eu, &c.previa));
        let mut r = Retrato {
            fase: *self.fase.lock().unwrap(),
            sala: Some(self.canal.clone()),
            fim: None,
            microfone: eu.microfone,
            voz_basica: self.voz_basica.load(Ordering::Relaxed),
            camera: previa_camera.is_some(),
            compartilhando: previa_tela.is_some(),
            telas: previa_tela.into_iter().collect(),
            cameras: previa_camera.into_iter().collect(),
            pessoas: vec![eu],
            metadados: self.sala.metadata(),
        };

        let videos = self.videos.lock().unwrap();
        for p in outros {
            let publicacoes = p.track_publications();
            let pessoa = retratar(&Participant::Remote(p), false);
            for x in publicacoes.values() {
                let Some(trilha) = videos.get(x.sid().as_str()) else { continue };
                match x.source() {
                    TrackSource::Screenshare => r.telas.push(imagem(&pessoa, trilha)),
                    TrackSource::Camera if !x.is_muted() => r.cameras.push(imagem(&pessoa, trilha)),
                    _ => {}
                }
            }
            r.pessoas.push(pessoa);
        }
        r
    }

    fn video(&self, id: &str) -> Option<Arc<Trilha>> {
        if let Some(t) = self.videos.lock().unwrap().get(id) {
            return Some(t.clone());
        }
        let camera = self.camera.lock().unwrap().as_ref().map(|c| c.previa.clone());
        let tela = self.tela.lock().unwrap().as_ref().map(|t| t.previa.clone());
        [camera, tela].into_iter().flatten().find(|t| t.id == id)
    }

    fn volume_de(&self, identidade: &str) -> Volume {
        self.volumes.lock().unwrap().get(identidade).copied().unwrap_or(Volume { voz: 1.0, tela: 1.0 })
    }

    fn mudar_volume(&self, identidade: String, v: Volume) {
        if let Some(p) = self.sala.remote_participants().get(&ParticipantIdentity(identidade.clone())) {
            for x in p.track_publications().values() {
                self.mesa.volume(x.sid().as_str(), v.de(x.source()));
            }
        }
        self.volumes.lock().unwrap().insert(identidade, v);
    }

    async fn publicar(&self, trilha: LocalTrack, opcoes: TrackPublishOptions) -> Result<(), RoomError> {
        self.sala.local_participant().publish_track(trilha, opcoes).await.map(drop)
    }

    /// Pela origem, não pelo id: depois de uma reconexão completa o servidor troca os ids.
    async fn despublicar(&self, origem: TrackSource) {
        let eu = self.sala.local_participant();
        for (sid, p) in eu.track_publications() {
            if p.source() == origem && let Err(e) = eu.unpublish_track(&sid).await {
                eprintln!("parar {origem:?}: {e}");
            }
        }
    }

    fn microfone_publicado(&self) -> Option<LocalTrackPublication> {
        self.sala.local_participant().track_publications().into_values().find(|p| p.source() == TrackSource::Microphone)
    }

    async fn microfone(&self, ligar: bool, modo: Modo, ajustes: Ajustes) -> Result<(), Falha> {
        let mut voz = self.voz.lock().await;
        if !ligar {
            if let Some(p) = self.microfone_publicado() {
                p.mute();
            }
            if let Some(v) = voz.as_ref() {
                v.microfone.fechar();
            }
            return Ok(());
        }
        if voz.as_ref().is_some_and(|v| v.modo != modo) {
            *voz = None;
            self.despublicar(TrackSource::Microphone).await;
        }
        let v = match voz.as_mut() {
            Some(v) => v,
            None => {
                let fonte = NativeAudioSource::new(AudioSourceOptions::default(), audio::TAXA, modo.canais(), 0);
                let microfone = Microfone::novo(fonte.clone(), modo, self.mesa.clone(), self.voz_basica.clone()).map_err(|e| falha(Falha::Microfone, e))?;
                voz.insert(Voz { modo, ajustes, fonte, microfone })
            }
        };
        v.ajustes = ajustes;
        v.microfone.abrir(ajustes).await.map_err(|e| falha(Falha::Microfone, e))?;
        match self.microfone_publicado() {
            Some(p) => p.unmute(),
            None => {
                let trilha = LocalAudioTrack::create_audio_track("microfone", RtcAudioSource::Native(v.fonte.clone()));
                let voz_comum = modo == Modo::Voz;
                let opcoes = TrackPublishOptions {
                    source: TrackSource::Microphone,
                    audio_encoding: Some(AudioEncoding { max_bitrate: if voz_comum { 48_000 } else { 128_000 } }),
                    dtx: voz_comum,
                    red: voz_comum,
                    ..Default::default()
                };
                if let Err(e) = self.publicar(LocalTrack::Audio(trilha), opcoes).await {
                    v.microfone.fechar();
                    return Err(falha(Falha::Conexao, e));
                }
            }
        }
        Ok(())
    }

    /// Publica um vídeo e devolve a prévia dele.
    async fn publicar_video(&self, nome: &str, fonte: NativeVideoSource, opcoes: TrackPublishOptions) -> Result<Arc<Trilha>, Falha> {
        static PROXIMA: AtomicU64 = AtomicU64::new(1);
        let trilha = LocalVideoTrack::create_video_track(nome, RtcVideoSource::Native(fonte));
        self.publicar(LocalTrack::Video(trilha.clone()), opcoes).await.map_err(|e| falha(Falha::Conexao, e))?;
        Ok(Trilha::nova(format!("eu-{nome}-{}", PROXIMA.fetch_add(1, Ordering::Relaxed)), trilha.rtc_track(), None))
    }

    async fn fechar_camera(&self) {
        *self.camera.lock().unwrap() = None;
        self.despublicar(TrackSource::Camera).await;
    }

    async fn abrir_camera(self: &Arc<Self>, app: &AppHandle, p: Preset) -> Result<(), Falha> {
        self.fechar_camera().await;
        let ao_cair = self.quando_acabar(app, |s| async move { s.fechar_camera().await });
        let (captura, fonte) = camera::abrir(p, ao_cair).await.map_err(|e| falha(Falha::Camera, e))?;
        let opcoes = TrackPublishOptions {
            source: TrackSource::Camera,
            video_encoding: Some(VideoEncoding { max_bitrate: p.bitrate, max_framerate: f64::from(p.fps) }),
            simulcast: true,
            ..Default::default()
        };
        let previa = self.publicar_video("camera", fonte, opcoes).await?;
        *self.camera.lock().unwrap() = Some(CameraLigada { previa, _captura: captura });
        Ok(())
    }

    async fn fechar_tela(&self) {
        *self.tela.lock().unwrap() = None;
        self.despublicar(TrackSource::Screenshare).await;
        self.despublicar(TrackSource::ScreenshareAudio).await;
    }

    /// Volta quando a tela já está indo, ou quando a pessoa desiste no seletor (que não é erro).
    async fn abrir_tela(self: &Arc<Self>, app: &AppHandle, p: Preset, texto: bool, com_som: bool) -> Result<(), Falha> {
        if self.tela.lock().unwrap().is_some() || self.escolhendo_tela.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let ao_acabar = self.quando_acabar(app, |s| async move { s.fechar_tela().await });
        let escolha = tela::abrir(p, ao_acabar).await;
        self.escolhendo_tela.store(false, Ordering::Release);
        let (captura, fonte) = match escolha {
            Ok(pronta) => pronta,
            Err(Desistencia::Cancelada) => return Ok(()),
            Err(Desistencia::Falhou(e)) => return Err(falha(Falha::Tela, e)),
        };
        if self.encerrada.load(Ordering::Acquire) {
            return Ok(());
        }
        let opcoes = TrackPublishOptions {
            source: TrackSource::Screenshare,
            video_encoding: Some(VideoEncoding { max_bitrate: p.bitrate, max_framerate: f64::from(p.fps) }),
            simulcast: true,
            // Sem CPU ou rede para tudo: texto mantém a nitidez, movimento equilibra resolução e quadros.
            degradation_preference: Some(if texto { DegradationPreference::MaintainResolution } else { DegradationPreference::Balanced }),
            ..Default::default()
        };
        let previa = self.publicar_video("tela", fonte, opcoes).await?;
        let som = if com_som { self.publicar_som_do_computador().await } else { None };
        *self.tela.lock().unwrap() = Some(TelaLigada { previa, _captura: captura, _som: som });
        Ok(())
    }

    /// Sem o som, a tela vai do mesmo jeito.
    async fn publicar_som_do_computador(&self) -> Option<som_do_computador::Captura> {
        let (captura, fonte) = som_do_computador::abrir().map_err(|e| falha(Falha::Tela, e)).ok()?;
        let trilha = LocalAudioTrack::create_audio_track("som-da-tela", RtcAudioSource::Native(fonte));
        let opcoes = TrackPublishOptions {
            source: TrackSource::ScreenshareAudio,
            audio_encoding: Some(AudioEncoding { max_bitrate: 128_000 }),
            // O DTX cortaria trechos baixos.
            dtx: false,
            red: false,
            ..Default::default()
        };
        self.publicar(LocalTrack::Audio(trilha), opcoes).await.map_err(|e| falha(Falha::Tela, e)).ok()?;
        Some(captura)
    }

    /// Aviso, de fora do runtime, de que uma captura terminou sozinha.
    fn quando_acabar<F, T>(self: &Arc<Self>, app: &AppHandle, fechar: F) -> impl Fn() + Send + 'static
    where
        F: Fn(Arc<Self>) -> T + Send + 'static,
        T: Future<Output = ()> + Send + 'static,
    {
        let (fraca, app) = (Arc::downgrade(self), app.clone());
        move || {
            let Some(sessao) = fraca.upgrade() else { return };
            let (fechando, app) = (fechar(sessao), app.clone());
            tauri::async_runtime::spawn(async move {
                fechando.await;
                emitir(&app);
            });
        }
    }

    /// Solta microfone, câmera, tela e som antes de sair da sala: o indicador do sistema apaga na hora.
    async fn encerrar(&self) {
        self.encerrada.store(true, Ordering::Release);
        *self.voz.lock().await = None;
        *self.camera.lock().unwrap() = None;
        *self.tela.lock().unwrap() = None;
        self.videos.lock().unwrap().clear();
        self.mesa.fechar();
        // Já desconectada devolve erro, e tudo bem.
        let _ = self.sala.close().await;
    }
}

fn emitir(app: &AppHandle) {
    let retrato = app.state::<Chamadas>().atual().map_or_else(|_| Retrato::ociosa(None), |s| s.retrato());
    enviar(app, &retrato);
}

fn enviar(app: &AppHandle, r: &Retrato) {
    bandeja::chamada(app, r.sala.clone().map(|s| (s, r.microfone)));
    if let Err(e) = app.emit_to(janela::PRINCIPAL, EVENTO, r) {
        eprintln!("estado da chamada: {e}");
    }
}

/// O que `entrar` recebe do web, que é quem pede o token ao servidor com a sessão da pessoa.
#[derive(Deserialize)]
pub struct Entrada {
    canal: String,
    url: String,
    token: String,
    volumes: HashMap<String, Volume>,
}

async fn conectar(app: &AppHandle, e: Entrada) -> Result<(), Falha> {
    let chamadas = app.state::<Chamadas>();
    largar(app).await;
    let minha = chamadas.geracao.fetch_add(1, Ordering::AcqRel) + 1;

    let mut opcoes = RoomOptions::default();
    opcoes.adaptive_stream = true;
    opcoes.dynacast = true;
    let (sala, eventos) = Room::connect(&e.url, &e.token, opcoes).await.map_err(|x| falha(Falha::Conexao, x))?;
    if chamadas.geracao.load(Ordering::Acquire) != minha {
        let _ = sala.close().await;
        return Err(Falha::ForaDaChamada);
    }
    let sessao = Arc::new(Sessao {
        canal: e.canal,
        sala,
        mesa: Mesa::nova(),
        fase: Mutex::new(Fase::Conectada),
        videos: Mutex::default(),
        volumes: Mutex::new(e.volumes),
        voz: tokio::sync::Mutex::default(),
        voz_basica: Arc::default(),
        camera: Mutex::default(),
        tela: Mutex::default(),
        escolhendo_tela: AtomicBool::new(false),
        encerrada: AtomicBool::new(false),
    });
    tauri::async_runtime::spawn(acompanhar(app.clone(), Arc::downgrade(&sessao), eventos));
    tauri::async_runtime::spawn(poupar(Arc::downgrade(&sessao)));
    *chamadas.atual.lock().unwrap() = Some(sessao);
    emitir(app);
    Ok(())
}

/// Sai da chamada atual, se houver.
async fn largar(app: &AppHandle) {
    let chamadas = app.state::<Chamadas>();
    chamadas.geracao.fetch_add(1, Ordering::AcqRel);
    let sessao = chamadas.atual.lock().unwrap().take();
    if let Some(s) = sessao {
        enviar(app, &Retrato::ociosa(None));
        s.encerrar().await;
    }
}

async fn acompanhar(app: AppHandle, fraca: Weak<Sessao>, mut eventos: UnboundedReceiver<RoomEvent>) {
    while let Some(evento) = eventos.recv().await {
        let Some(s) = fraca.upgrade() else { return };
        match evento {
            RoomEvent::TrackSubscribed { track, publication, participant } => {
                let sid = publication.sid().to_string();
                match track {
                    RemoteTrack::Audio(a) => {
                        let ganho = s.volume_de(participant.identity().as_str()).de(publication.source());
                        s.mesa.ligar(&sid, a.rtc_track(), ganho);
                    }
                    RemoteTrack::Video(v) => {
                        let trilha = Trilha::nova(sid.clone(), v.rtc_track(), Some(publication));
                        s.videos.lock().unwrap().insert(sid, trilha);
                    }
                }
            }
            RoomEvent::TrackUnsubscribed { publication, .. } => {
                let sid = publication.sid().to_string();
                s.mesa.desligar(&sid);
                s.videos.lock().unwrap().remove(&sid);
            }
            RoomEvent::Reconnecting => *s.fase.lock().unwrap() = Fase::Reconectando,
            RoomEvent::Reconnected => *s.fase.lock().unwrap() = Fase::Conectada,
            RoomEvent::Disconnected { reason } => {
                let chamadas = app.state::<Chamadas>();
                let era_esta = {
                    let mut atual = chamadas.atual.lock().unwrap();
                    let era = atual.as_ref().is_some_and(|x| Arc::ptr_eq(x, &s));
                    if era { *atual = None; }
                    era
                };
                // Quem saiu por vontade própria já foi avisado em `largar`.
                if era_esta {
                    let fim = if reason == livekit::DisconnectReason::DuplicateIdentity { Fim::OutroAparelho } else { Fim::Caiu };
                    s.encerrar().await;
                    enviar(&app, &Retrato::ociosa(Some(fim)));
                }
                return;
            }
            RoomEvent::ParticipantConnected(_) | RoomEvent::ParticipantDisconnected(_) | RoomEvent::ActiveSpeakersChanged { .. }
            | RoomEvent::TrackMuted { .. } | RoomEvent::TrackUnmuted { .. } | RoomEvent::TrackPublished { .. } | RoomEvent::TrackUnpublished { .. }
            | RoomEvent::LocalTrackPublished { .. } | RoomEvent::LocalTrackUnpublished { .. } | RoomEvent::RoomMetadataChanged { .. }
            | RoomEvent::ParticipantNameChanged { .. } => {}
            _ => continue,
        }
        if !s.encerrada.load(Ordering::Acquire) {
            emitir(&app);
        }
    }
}

async fn poupar(fraca: Weak<Sessao>) {
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let Some(s) = fraca.upgrade() else { return };
        if s.encerrada.load(Ordering::Acquire) {
            return;
        }
        let videos: Vec<Arc<Trilha>> = s.videos.lock().unwrap().values().cloned().collect();
        videos.iter().for_each(|v| v.poupar());
    }
}

/// Da bandeja e do atalho: age na chamada aberta, sem passar pelo web.
pub fn alternar_microfone(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let Ok(s) = app.state::<Chamadas>().atual() else { return };
        let aberto = s.microfone_publicado().is_some_and(|p| !p.is_muted());
        let (modo, ajustes) = s.voz.lock().await.as_ref().map_or((Modo::Voz, Ajustes { ruido: true, nivel: true }), |v| (v.modo, v.ajustes));
        if s.microfone(!aberto, modo, ajustes).await.is_err() {
            crate::avisos::simples("Relay", "Sem acesso ao microfone.");
        }
        emitir(&app);
    });
}

pub fn sair(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { largar(&app).await });
}

/// Ao fechar o app: avisa o servidor, para os outros não ficarem vendo alguém que já foi.
pub fn encerrar(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::block_on(async move {
        let _ = tokio::time::timeout(Duration::from_secs(2), largar(&app)).await;
    });
}
