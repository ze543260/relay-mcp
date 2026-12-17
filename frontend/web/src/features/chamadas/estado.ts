import { useSyncExternalStore } from "react";
import type { AudioCaptureOptions, Participant, RemoteTrack, Room, TrackPublishOptions, VideoTrack } from "livekit-client";
import { ErroApi } from "@/shared/api/cliente";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { pedirEntrada, urlLiveKit } from "./api";
import { gravarModoSom, type ModoSom, modoSom, PRESETS_TELA, qualidadeTela } from "./qualidade";
import { textosChamada as t } from "./textos";

// Uma chamada por aba, fora do React: continua ao trocar de sala. O livekit-client (~200 KB) só carrega
// no primeiro "entrar".

export type Fase = "ociosa" | "conectando" | "conectada" | "reconectando";

export interface PessoaNaChamada {
  identidade: string;
  nome: string;
  eu: boolean;
  falando: boolean;
  microfone: boolean;
  camera: boolean;
  tela: boolean;
}

export interface TelaCompartilhada {
  identidade: string;
  nome: string;
  trilha: VideoTrack;
}

export interface EstadoChamada {
  fase: Fase;
  sala: string | null;
  pessoas: PessoaNaChamada[];
  microfone: boolean;
  compartilhando: boolean;
  camera: boolean;
  telas: TelaCompartilhada[];
  cameras: TelaCompartilhada[];
  /** Autoplay barrado pelo navegador: precisa de um clique para tocar o áudio dos outros. */
  somBloqueado: boolean;
}

const OCIOSA: EstadoChamada = {
  fase: "ociosa", sala: null, pessoas: [], microfone: false, compartilhando: false, camera: false, telas: [], cameras: [], somBloqueado: false,
};

let estado: EstadoChamada = OCIOSA;
let sala: Room | null = null;
/** Incrementa a cada entrar/sair: descarta resultados de uma tentativa que já foi substituída. */
let geracao = 0;
const ouvintes = new Set<() => void>();
const audios = new Map<string, HTMLMediaElement[]>();

function definir(parcial: Partial<EstadoChamada>): void {
  estado = { ...estado, ...parcial };
  ouvintes.forEach((f) => f());
}

export function useEstadoChamada(): EstadoChamada {
  return useSyncExternalStore(
    (f) => { ouvintes.add(f); return () => { ouvintes.delete(f); }; },
    () => estado,
    () => OCIOSA,
  );
}

export const podeCompartilharTela = (): boolean =>
  typeof navigator !== "undefined" && typeof navigator.mediaDevices?.getDisplayMedia === "function";

function pessoa(p: Participant, eu: boolean): PessoaNaChamada {
  return {
    identidade: p.identity, nome: p.name || p.identity, eu,
    falando: p.isSpeaking, microfone: p.isMicrophoneEnabled, camera: p.isCameraEnabled, tela: p.isScreenShareEnabled,
  };
}

async function sincronizar(r: Room): Promise<void> {
  if (r !== sala) return;
  const { Track } = await import("livekit-client");
  const todos: [Participant, boolean][] = [[r.localParticipant, true], ...[...r.remoteParticipants.values()].map((p) => [p, false] as [Participant, boolean])];
  const telas: TelaCompartilhada[] = [];
  const cameras: TelaCompartilhada[] = [];
  for (const [p] of todos) {
    const nome = p.name || p.identity;
    const tela = p.getTrackPublication(Track.Source.ScreenShare)?.videoTrack;
    if (tela) telas.push({ identidade: p.identity, nome, trilha: tela });
    const cam = p.getTrackPublication(Track.Source.Camera);
    if (cam?.videoTrack && !cam.isMuted) cameras.push({ identidade: p.identity, nome, trilha: cam.videoTrack });
  }
  definir({
    pessoas: todos.map(([p, eu]) => pessoa(p, eu)),
    microfone: r.localParticipant.isMicrophoneEnabled,
    compartilhando: r.localParticipant.isScreenShareEnabled,
    camera: r.localParticipant.isCameraEnabled,
    telas,
    cameras,
    somBloqueado: !r.canPlaybackAudio,
  });
}

function tocar(trilha: RemoteTrack, sid: string): void {
  if (trilha.kind !== "audio") return;
  const el = trilha.attach();
  el.hidden = true;
  document.body.appendChild(el);
  audios.set(sid, [...(audios.get(sid) ?? []), el]);
}

function calar(trilha: RemoteTrack, sid: string): void {
  trilha.detach().forEach((el) => el.remove());
  audios.get(sid)?.forEach((el) => el.remove());
  audios.delete(sid);
}

function limpar(): void {
  audios.forEach((els) => els.forEach((el) => el.remove()));
  audios.clear();
  sala = null;
  definir(OCIOSA);
}

/** Captura e publicação do microfone conforme o modo de som. */
function capturaMicrofone(m: ModoSom): AudioCaptureOptions {
  return m === "alta"
    ? { echoCancellation: false, noiseSuppression: false, autoGainControl: false, voiceIsolation: false, channelCount: 2 }
    // voiceIsolation (ligado por padrão na lib) corta começo/fim de palavra e voz baixa.
    : { echoCancellation: true, noiseSuppression: true, autoGainControl: true, voiceIsolation: false };
}

async function publicacaoMicrofone(m: ModoSom): Promise<TrackPublishOptions> {
  const { AudioPresets } = await import("livekit-client");
  return m === "alta"
    ? { audioPreset: AudioPresets.musicHighQuality, forceStereo: true, dtx: false, red: false }
    : { audioPreset: AudioPresets.music, dtx: true, red: true };
}

async function ligarMicrofone(r: Room): Promise<void> {
  const m = modoSom();
  await r.localParticipant.setMicrophoneEnabled(true, capturaMicrofone(m), await publicacaoMicrofone(m));
}

function erroAoEntrar(e: unknown): string {
  if (e instanceof DOMException && (e.name === "NotAllowedError" || e.name === "NotFoundError")) return t.erros.microfone;
  if (e instanceof ErroApi) return e.status >= 500 ? t.erros.indisponivel : traduzirErro(e).mensagem;
  return t.erros.conexao;
}

export async function entrarNaChamada(nomeSala: string): Promise<void> {
  if (estado.sala === nomeSala && estado.fase !== "ociosa") return;
  await sairDaChamada();
  const minha = ++geracao;
  definir({ ...OCIOSA, fase: "conectando", sala: nomeSala });
  let r: Room | null = null;
  try {
    const [lk, entrada] = await Promise.all([import("livekit-client"), pedirEntrada(nomeSala)]);
    if (minha !== geracao) return;
    const { RoomEvent } = lk;
    r = new lk.Room({
      adaptiveStream: true,
      dynacast: true,
      // voiceIsolation (ligado por padrão na lib) é o filtro agressivo que corta começo/fim de palavra e voz
      // baixa; a supressão de ruído comum do navegador basta.
      audioCaptureDefaults: { echoCancellation: true, noiseSuppression: true, autoGainControl: true, voiceIsolation: false },
    });
    sala = r;
    const atual = r;
    const sync = () => void sincronizar(atual);
    r.on(RoomEvent.ParticipantConnected, sync)
      .on(RoomEvent.ParticipantDisconnected, sync)
      .on(RoomEvent.ActiveSpeakersChanged, sync)
      .on(RoomEvent.TrackMuted, sync)
      .on(RoomEvent.TrackUnmuted, sync)
      .on(RoomEvent.LocalTrackPublished, sync)
      .on(RoomEvent.LocalTrackUnpublished, sync)
      .on(RoomEvent.TrackPublished, sync)
      .on(RoomEvent.TrackUnpublished, sync)
      .on(RoomEvent.AudioPlaybackStatusChanged, sync)
      .on(RoomEvent.TrackSubscribed, (trilha, pub) => { tocar(trilha, pub.trackSid); sync(); })
      .on(RoomEvent.TrackUnsubscribed, (trilha, pub) => { calar(trilha, pub.trackSid); sync(); })
      .on(RoomEvent.Reconnecting, () => { if (atual === sala) definir({ fase: "reconectando" }); })
      .on(RoomEvent.Reconnected, () => { if (atual === sala) definir({ fase: "conectada" }); })
      .on(RoomEvent.Disconnected, () => {
        if (atual !== sala) return;
        limpar();
        avisar("erro", t.erros.caiu);
      });
    await r.connect(urlLiveKit(entrada.url), entrada.token);
    if (minha !== geracao) { void r.disconnect(); return; }
    definir({ fase: "conectada" });
    await sincronizar(r);
    try {
      await ligarMicrofone(r);
    } catch (e) {
      // Sem microfone a pessoa fica na chamada só ouvindo; pode tentar de novo pelo botão.
      if (minha === geracao) avisar("erro", erroAoEntrar(e));
    }
    await sincronizar(r);
  } catch (e) {
    if (minha !== geracao) return;
    if (r && r === sala) {
      sala = null; // o Disconnected abaixo não deve avisar "caiu"
      void r.disconnect();
    }
    limpar();
    avisar("erro", erroAoEntrar(e));
  }
}

export async function sairDaChamada(): Promise<void> {
  geracao++;
  const r = sala;
  sala = null;
  limpar();
  if (r) await r.disconnect();
}

export async function alternarMicrofone(): Promise<void> {
  if (!sala) return;
  try {
    if (sala.localParticipant.isMicrophoneEnabled) await sala.localParticipant.setMicrophoneEnabled(false);
    else await ligarMicrofone(sala);
  } catch (e) {
    avisar("erro", erroAoEntrar(e));
  }
  if (sala) await sincronizar(sala);
}

/** Troca o modo de som; com o microfone aberto, republica na hora com a captura nova. */
export async function definirModoSom(m: ModoSom): Promise<void> {
  gravarModoSom(m);
  const r = sala;
  if (!r) return;
  const { Track } = await import("livekit-client");
  const pub = r.localParticipant.getTrackPublication(Track.Source.Microphone);
  const aberto = r.localParticipant.isMicrophoneEnabled;
  try {
    // Sem isso o setMicrophoneEnabled só desmutaria a trilha antiga, com a captura antiga.
    if (pub?.track) await r.localParticipant.unpublishTrack(pub.track);
    if (aberto && r === sala) await ligarMicrofone(r);
  } catch (e) {
    avisar("erro", erroAoEntrar(e));
  }
  if (sala) await sincronizar(sala);
}

export async function alternarCamera(): Promise<void> {
  if (!sala) return;
  const r = sala;
  try {
    if (r.localParticipant.isCameraEnabled) {
      await r.localParticipant.setCameraEnabled(false);
    } else {
      const { VideoPresets } = await import("livekit-client");
      // 1080p30 na camada cheia; o simulcast manda também camadas menores para as miniaturas.
      await r.localParticipant.setCameraEnabled(true,
        { resolution: VideoPresets.h1080.resolution },
        { videoEncoding: VideoPresets.h1080.encoding, simulcast: true });
    }
  } catch (e) {
    const semAcesso = e instanceof DOMException && (e.name === "NotAllowedError" || e.name === "NotFoundError");
    avisar("erro", semAcesso ? t.erros.camera : t.erros.conexao);
  }
  if (sala) await sincronizar(sala);
}

export async function alternarTela(): Promise<void> {
  if (!sala) return;
  const r = sala;
  try {
    if (r.localParticipant.isScreenShareEnabled) {
      await r.localParticipant.setScreenShareEnabled(false);
    } else {
      await compartilharTela(r);
    }
  } catch (e) {
    // Cancelar o seletor de tela do navegador não é erro.
    if (!(e instanceof DOMException && e.name === "NotAllowedError")) avisar("erro", t.erros.conexao);
  }
  if (sala) await sincronizar(sala);
}

/**
 * Captura a tela por conta própria (e não pelo setScreenShareEnabled) para usar a qualidade como
 * teto: a lib pede a resolução como "ideal" e o Chrome amplia uma tela 1080p para 4K, o que só gasta
 * CPU. Aqui a tela vai no tamanho real, até o limite escolhido.
 */
async function compartilharTela(r: Room): Promise<void> {
  const { AudioPresets, Track } = await import("livekit-client");
  const p = PRESETS_TELA[qualidadeTela()];
  const midia = await navigator.mediaDevices.getDisplayMedia({
    video: { width: { max: p.largura }, height: { max: p.altura }, frameRate: { ideal: p.fps, max: p.fps } },
    // O áudio da tela costuma ser música ou vídeo: sem o tratamento de voz do microfone.
    audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false, channelCount: 2 },
  });
  const [video] = midia.getVideoTracks();
  const [audio] = midia.getAudioTracks();
  if (!video || r !== sala) {
    midia.getTracks().forEach((x) => x.stop());
    return;
  }
  video.contentHint = p.dica;
  try {
    await r.localParticipant.publishTrack(video, {
      source: Track.Source.ScreenShare,
      screenShareEncoding: { maxBitrate: p.bitrate, maxFramerate: p.fps },
      // Sem CPU/banda para tudo: texto mantém a nitidez, movimento equilibra resolução e quadros.
      degradationPreference: p.dica === "text" ? "maintain-resolution" : "balanced",
    });
    if (audio) {
      // Estéreo a 128 kbps e sem DTX, que cortaria trechos baixos.
      await r.localParticipant.publishTrack(audio, {
        source: Track.Source.ScreenShareAudio,
        audioPreset: AudioPresets.musicHighQuality, forceStereo: true, dtx: false, red: false,
      });
    }
  } catch (e) {
    midia.getTracks().forEach((x) => x.stop());
    throw e;
  }
}

export async function liberarSom(): Promise<void> {
  if (!sala) return;
  await sala.startAudio();
  await sincronizar(sala);
}

if (typeof window !== "undefined") {
  // Fechar a aba sai da chamada na hora (sem esperar o timeout do servidor).
  window.addEventListener("pagehide", () => { void sala?.disconnect(); });
}
