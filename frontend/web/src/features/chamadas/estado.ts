import { useSyncExternalStore } from "react";
import type { Participant, RemoteTrack, Room, VideoTrack } from "livekit-client";
import { ErroApi } from "@/shared/api/cliente";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { pedirEntrada, urlLiveKit } from "./api";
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
  tela: boolean;
}

export interface TelaCompartilhada {
  identidade: string;
  nome: string;
  trilha: VideoTrack;
}

/** Transcrição ligada nesta chamada (vem dos metadados da sala do LiveKit; todos recebem igual). */
export interface Transcricao {
  por: string;
  /** Segundos desde a época. */
  desde: number;
}

/** Lê `{"transcricao": {...}}` dos metadados da sala. Qualquer coisa estranha = desligada. */
export function lerTranscricao(metadados: string | undefined): Transcricao | null {
  try {
    const t = (JSON.parse(metadados || "{}") as { transcricao?: { por?: unknown; desde?: unknown } }).transcricao;
    return t && typeof t === "object" ? { por: String(t.por ?? ""), desde: Number(t.desde) || 0 } : null;
  } catch {
    return null;
  }
}

export interface EstadoChamada {
  fase: Fase;
  sala: string | null;
  pessoas: PessoaNaChamada[];
  microfone: boolean;
  compartilhando: boolean;
  telas: TelaCompartilhada[];
  /** Autoplay barrado pelo navegador: precisa de um clique para tocar o áudio dos outros. */
  somBloqueado: boolean;
  transcricao: Transcricao | null;
}

const OCIOSA: EstadoChamada = {
  fase: "ociosa", sala: null, pessoas: [], microfone: false, compartilhando: false, telas: [], somBloqueado: false, transcricao: null,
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
    falando: p.isSpeaking, microfone: p.isMicrophoneEnabled, tela: p.isScreenShareEnabled,
  };
}

async function sincronizar(r: Room): Promise<void> {
  if (r !== sala) return;
  const { Track } = await import("livekit-client");
  const todos: [Participant, boolean][] = [[r.localParticipant, true], ...[...r.remoteParticipants.values()].map((p) => [p, false] as [Participant, boolean])];
  const telas: TelaCompartilhada[] = [];
  for (const [p] of todos) {
    const trilha = p.getTrackPublication(Track.Source.ScreenShare)?.videoTrack;
    if (trilha) telas.push({ identidade: p.identity, nome: p.name || p.identity, trilha });
  }
  definir({
    pessoas: todos.map(([p, eu]) => pessoa(p, eu)),
    microfone: r.localParticipant.isMicrophoneEnabled,
    compartilhando: r.localParticipant.isScreenShareEnabled,
    telas,
    somBloqueado: !r.canPlaybackAudio,
    transcricao: lerTranscricao(r.metadata),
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
      audioCaptureDefaults: { echoCancellation: true, noiseSuppression: true, autoGainControl: true },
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
      .on(RoomEvent.RoomMetadataChanged, sync)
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
      await r.localParticipant.setMicrophoneEnabled(true);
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
    await sala.localParticipant.setMicrophoneEnabled(!sala.localParticipant.isMicrophoneEnabled);
  } catch (e) {
    avisar("erro", erroAoEntrar(e));
  }
  if (sala) await sincronizar(sala);
}

export async function alternarTela(): Promise<void> {
  if (!sala) return;
  try {
    const { AudioPresets } = await import("livekit-client");
    // O áudio da tela costuma ser música ou vídeo: estéreo a 128 kbps, sem o tratamento de voz do
    // microfone (eco, ruído, ganho) e sem DTX, que cortaria trechos baixos.
    await sala.localParticipant.setScreenShareEnabled(
      !sala.localParticipant.isScreenShareEnabled,
      {
        audio: { echoCancellation: false, noiseSuppression: false, autoGainControl: false, voiceIsolation: false, channelCount: 2 },
      },
      { audioPreset: AudioPresets.musicHighQuality, forceStereo: true, dtx: false, red: false },
    );
  } catch (e) {
    // Cancelar o seletor de tela do navegador não é erro.
    if (!(e instanceof DOMException && e.name === "NotAllowedError")) avisar("erro", t.erros.conexao);
  }
  if (sala) await sincronizar(sala);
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
