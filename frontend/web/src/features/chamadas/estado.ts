import { useSyncExternalStore } from "react";
import type { AudioCaptureOptions, AudioProcessorOptions, Participant, RemoteParticipant, RemoteTrack, Room, Track as Trilha, TrackProcessor, TrackPublishOptions, VideoTrack } from "livekit-client";
import { ErroApi } from "@/shared/api/cliente";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { chamadaNativa } from "@/shared/lib/desktop";
import { pedirEntrada, urlLiveKit } from "./api";
import {
  acompanharNativa, cameraNativa, ehFalhaNativa, entrarNativa, microfoneNativo, type RetratoNativo, sairNativa, telaNativa, type TrilhaNativa, trilhasDe, volumeNativo,
} from "./nativa";
import {
  ajustesVoz, gravarAjusteVoz, gravarModoSom, gravarQualidadeCamera, type ModoSom, modoSom, PRESETS_CAMERA, PRESETS_TELA, type QualidadeCamera, qualidadeCamera, qualidadeTela,
} from "./qualidade";
import { textosChamada as t } from "./textos";
import { gravarVolume, type VolumePessoa, volumeDe, volumeVoz, volumesSalvos } from "./volumes";
import type { AjustesVoz } from "./voz/mensagens";

// Uma chamada por aba, fora do React: continua ao trocar de sala. O livekit-client (~200 KB) só carrega
// no primeiro "entrar".

export type Fase = "ociosa" | "conectando" | "conectada" | "reconectando";

/** Quem trata a minha voz: o relay (`completa`), o navegador enquanto o do relay não chega (`preparando`) ou porque ele não roda aqui. */
export type SituacaoVoz = "desligada" | "preparando" | "completa" | "navegador";
type Tratamento = TrackProcessor<Trilha.Kind.Audio, AudioProcessorOptions>;

export interface PessoaNaChamada {
  identidade: string;
  nome: string;
  eu: boolean;
  falando: boolean;
  microfone: boolean;
  camera: boolean;
  tela: boolean;
  /** Compartilhando a tela com áudio. */
  somTela: boolean;
}

export interface TelaCompartilhada {
  identidade: string;
  nome: string;
  trilha: VideoTrack | TrilhaNativa;
}

/** Transcrição ligada nesta chamada (vem dos metadados da sala do LiveKit; todos recebem igual). */
export interface Transcricao {
  por: string;
  /** Segundos desde a época. */
  desde: number;
  /** Para onde o áudio vai (ex.: "Google Colab"); ausente se não sai do servidor. */
  externa?: string;
  /** Agentes acompanhando pela transcrição ao vivo. */
  acompanham?: string[];
}

/** Lê `{"transcricao": {...}}` dos metadados da sala. Qualquer coisa estranha = desligada. */
export function lerTranscricao(metadados: string | undefined): Transcricao | null {
  try {
    const t = (JSON.parse(metadados || "{}") as { transcricao?: { por?: unknown; desde?: unknown; externa?: unknown; acompanham?: unknown } }).transcricao;
    if (!t || typeof t !== "object") return null;
    const acompanham = Array.isArray(t.acompanham) ? t.acompanham.filter((a): a is string => typeof a === "string") : [];
    return {
      por: String(t.por ?? ""), desde: Number(t.desde) || 0,
      ...(typeof t.externa === "string" && t.externa ? { externa: t.externa } : {}),
      ...(acompanham.length ? { acompanham } : {}),
    };
  } catch {
    return null;
  }
}

export interface EstadoChamada {
  fase: Fase;
  sala: string | null;
  pessoas: PessoaNaChamada[];
  microfone: boolean;
  voz: SituacaoVoz;
  compartilhando: boolean;
  camera: boolean;
  telas: TelaCompartilhada[];
  cameras: TelaCompartilhada[];
  /** Autoplay barrado pelo navegador: precisa de um clique para tocar o áudio dos outros. */
  somBloqueado: boolean;
  transcricao: Transcricao | null;
}

const OCIOSA: EstadoChamada = {
  fase: "ociosa", sala: null, pessoas: [], microfone: false, voz: "desligada", compartilhando: false, camera: false, telas: [], cameras: [], somBloqueado: false,
  transcricao: null,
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

/** Só se esta ainda é a chamada em curso. */
function definirDe(r: Room, parcial: Partial<EstadoChamada>): void {
  if (r === sala) definir(parcial);
}

export function useEstadoChamada(): EstadoChamada {
  return useSyncExternalStore(
    (f) => { ouvintes.add(f); return () => { ouvintes.delete(f); }; },
    () => estado,
    () => OCIOSA,
  );
}

function pessoa(p: Participant, eu: boolean, somTela: boolean): PessoaNaChamada {
  return {
    identidade: p.identity, nome: p.name || p.identity, eu,
    falando: p.isSpeaking, microfone: p.isMicrophoneEnabled, camera: p.isCameraEnabled, tela: p.isScreenShareEnabled, somTela,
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
    pessoas: todos.map(([p, eu]) => pessoa(p, eu, !!p.getTrackPublication(Track.Source.ScreenShareAudio))),
    microfone: r.localParticipant.isMicrophoneEnabled,
    compartilhando: r.localParticipant.isScreenShareEnabled,
    camera: r.localParticipant.isCameraEnabled,
    telas,
    cameras,
    somBloqueado: !r.canPlaybackAudio,
    transcricao: lerTranscricao(r.metadata),
  });
}

/** Aplica o volume escolhido; a lib guarda e reaplica quando a trilha (re)chega. */
async function aplicarVolume(p: RemoteParticipant, v: VolumePessoa = volumeDe(p.identity)): Promise<void> {
  const { Track } = await import("livekit-client");
  p.setVolume(volumeVoz(v), Track.Source.Microphone);
  p.setVolume(v.tela, Track.Source.ScreenShareAudio);
}

/** Volume de um participante só para mim (voz, mudo, áudio da tela); lembrado entre chamadas. */
export function definirVolume(identidade: string, parcial: Partial<VolumePessoa>): void {
  const v = gravarVolume(identidade, parcial);
  if (chamadaNativa()) { if (estado.sala) void volumeNativo(identidade, v).catch(() => undefined); return; }
  const p = sala?.remoteParticipants.get(identidade);
  if (p) void aplicarVolume(p, v);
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

/** Captura do microfone conforme o modo de som. `tratada`: o ruído e o volume ficam com o tratamento do relay. */
function capturaMicrofone(m: ModoSom, tratada: boolean): AudioCaptureOptions {
  if (m === "alta") return { echoCancellation: false, noiseSuppression: false, autoGainControl: false, voiceIsolation: false, channelCount: 2 };
  const a = ajustesVoz();
  // O eco é sempre com o navegador, que sabe o que sai no alto-falante. Já dois supressores seguidos estragam a voz, e
  // dois ganhos automáticos brigam. voiceIsolation (ligado por padrão na lib) corta começo/fim de palavra e voz baixa.
  return { echoCancellation: true, noiseSuppression: a.ruido && !tratada, autoGainControl: a.nivel && !tratada, voiceIsolation: false };
}

async function publicacaoMicrofone(m: ModoSom): Promise<TrackPublishOptions> {
  const { AudioPresets } = await import("livekit-client");
  return m === "alta"
    ? { audioPreset: AudioPresets.musicHighQuality, forceStereo: true, dtx: false, red: false }
    : { audioPreset: AudioPresets.music, dtx: true, red: true };
}

/** Quanto o microfone espera o tratamento da voz para já abrir com ele; passando disso, ele entra com a chamada andando. */
const ESPERA_TRATAMENTO = 1_500;
/** O aparelho não deu conta do tratamento: até recarregar a página, valem os filtros do navegador. */
let tratamentoRecusado = false;
/** Incrementa a cada mudança no som do microfone: descarta a troca que já foi substituída. */
let vezMicrofone = 0;
const abrindo = new WeakMap<Room, Promise<void>>();

const vozTratavel = (): boolean => modoSom() === "voz" && !tratamentoRecusado && (ajustesVoz().ruido || ajustesVoz().nivel);

function recusarTratamento(motivo: unknown): void {
  tratamentoRecusado = true;
  console.warn("Voz com os filtros do navegador:", motivo);
}

/** Baixa e deixa pronto para usar. Nulo se não é o caso ou se não deu para baixar (a próxima abertura tenta de novo). */
async function tratamentoDaVoz(r: Room): Promise<Tratamento | null> {
  if (!vozTratavel()) return null;
  try {
    const { prepararTratamento } = await import("./voz/tratamento");
    return await prepararTratamento(ajustesVoz(), () => {
      if (tratamentoRecusado) return;
      recusarTratamento("o aparelho não acompanhou");
      if (r === sala) void trocarTratamento(r);
    });
  } catch (e) {
    console.warn("Tratamento da voz não carregou:", e);
    return null;
  }
}

function situacaoVoz(tratada: boolean): SituacaoVoz {
  if (tratada) return "completa";
  return modoSom() === "voz" && (ajustesVoz().ruido || ajustesVoz().nivel) ? "navegador" : "desligada";
}

/** Abre o microfone; se ele já está publicado, só volta a falar. */
function ligarMicrofone(r: Room): Promise<void> {
  const emCurso = abrindo.get(r);
  if (emCurso) return emCurso;
  const abertura = abrirMicrofone(r).finally(() => abrindo.delete(r));
  abrindo.set(r, abertura);
  return abertura;
}

async function abrirMicrofone(r: Room): Promise<void> {
  const { LocalAudioTrack, Track } = await import("livekit-client");
  if (r.localParticipant.getTrackPublication(Track.Source.Microphone)) {
    await r.localParticipant.setMicrophoneEnabled(true);
    return;
  }
  const minha = ++vezMicrofone;
  const m = modoSom();
  const preparo = tratamentoDaVoz(r);
  const tratamento = await Promise.race([preparo, new Promise<"demorou">((f) => { setTimeout(() => f("demorou"), ESPERA_TRATAMENTO); })]);
  if (r !== sala) return;

  if (tratamento && tratamento !== "demorou") {
    const [trilha] = await r.localParticipant.createTracks({ audio: capturaMicrofone(m, true) });
    if (!(trilha instanceof LocalAudioTrack)) throw new Error("sem trilha de áudio");
    let tratada = true;
    try {
      await trilha.setProcessor(tratamento);
    } catch (e) {
      tratada = false;
      trilha.stop();
      if (r !== sala) return; // saiu da chamada no meio: não é culpa do aparelho
      recusarTratamento(e);
    }
    if (tratada) {
      if (r !== sala) { trilha.stop(); return; }
      try {
        await r.localParticipant.publishTrack(trilha, await publicacaoMicrofone(m));
      } catch (e) {
        trilha.stop();
        throw e;
      }
      definirDe(r, { voz: "completa" });
      return;
    }
    if (r !== sala) return;
  }

  await r.localParticipant.setMicrophoneEnabled(true, capturaMicrofone(m, false), await publicacaoMicrofone(m));
  definirDe(r, { voz: tratamento === "demorou" ? "preparando" : situacaoVoz(false) });
  if (tratamento === "demorou") void preparo.then(() => { if (minha === vezMicrofone && r === sala) void trocarTratamento(r); });
}

/** Põe, troca ou tira o tratamento com o microfone no ar, sem republicar: quem ouve não percebe a troca. */
async function trocarTratamento(r: Room): Promise<void> {
  const minha = ++vezMicrofone;
  const { Track } = await import("livekit-client");
  await abrindo.get(r)?.catch(() => {}); // quem abre avisa o erro
  const atual = () => (minha === vezMicrofone && r === sala ? r.localParticipant.getTrackPublication(Track.Source.Microphone)?.audioTrack : undefined);
  if (!atual() || modoSom() !== "voz") return;
  if (vozTratavel()) definirDe(r, { voz: "preparando" });
  const tratamento = await tratamentoDaVoz(r);
  const trilha = atual();
  if (!trilha) return;
  let tratada = false;
  try {
    if (tratamento) await trilha.setProcessor(tratamento);
    else await trilha.stopProcessor();
    tratada = !!tratamento;
  } catch (e) {
    if (atual() !== trilha) return;
    recusarTratamento(e);
  }
  if (atual() !== trilha) return;
  try {
    // Sem o deviceId a lib ignora as outras opções de captura.
    await trilha.restartTrack({ ...capturaMicrofone("voz", tratada), deviceId: trilha.getSourceTrackSettings().deviceId });
  } catch (e) {
    avisar("erro", erroAoEntrar(e));
  }
  if (atual() === trilha) definirDe(r, { voz: situacaoVoz(tratada) });
}

/** Liga ou desliga a supressão de ruído ou o nivelamento; com o microfone aberto, vale na hora. */
export async function definirAjusteVoz(qual: keyof AjustesVoz, ligado: boolean): Promise<void> {
  gravarAjusteVoz(qual, ligado);
  if (chamadaNativa()) return refazerMicrofoneNativo();
  if (sala) await trocarTratamento(sala);
}

function erroAoEntrar(e: unknown): string {
  if (e instanceof DOMException && (e.name === "NotAllowedError" || e.name === "NotFoundError")) return t.erros.microfone;
  if (e instanceof ErroApi) return e.status >= 500 ? t.erros.indisponivel : traduzirErro(e).mensagem;
  if (ehFalhaNativa(e)) return erroNativo(e);
  return t.erros.conexao;
}

/** No app quem libera microfone e câmera é o sistema, não o navegador. */
const erroNativo = (e: unknown): string =>
  e === "microfone" ? t.erros.microfoneApp : e === "camera" ? t.erros.cameraApp : e === "tela" ? t.erros.telaApp : t.erros.conexao;

/** O estado que o app manda vira o mesmo do navegador. */
function doApp(r: RetratoNativo): void {
  // Entre pedir para entrar e conectar, o app ainda fala da chamada anterior.
  if (r.fase === "ociosa") {
    if (estado.fase !== "conectando") definir(OCIOSA);
    if (r.fim === "outro_aparelho") avisar("info", t.erros.outroAparelho);
    else if (r.fim === "caiu") avisar("erro", t.erros.caiu);
    return;
  }
  definir({
    fase: r.fase, sala: r.sala, pessoas: r.pessoas, microfone: r.microfone, voz: situacaoVoz(!r.vozBasica), camera: r.camera, compartilhando: r.compartilhando,
    ...trilhasDe(r), somBloqueado: false, transcricao: lerTranscricao(r.metadados),
  });
}

async function entrarPeloApp(nomeSala: string): Promise<void> {
  const minha = ++geracao;
  definir({ ...OCIOSA, fase: "conectando", sala: nomeSala });
  try {
    const entrada = await pedirEntrada(nomeSala);
    if (minha !== geracao) return;
    await entrarNativa(nomeSala, entrada, volumesSalvos());
  } catch (e) {
    if (minha !== geracao) return;
    definir(OCIOSA);
    avisar("erro", erroAoEntrar(e));
    return;
  }
  // Sem microfone a pessoa fica na chamada só ouvindo; pode tentar de novo pelo botão.
  if (minha === geracao) await tentar(microfoneNativo(true));
}

/** Com o microfone aberto, o modo de som e o tratamento da voz valem na hora. */
const refazerMicrofoneNativo = async (): Promise<void> => { if (estado.microfone) await tentar(microfoneNativo(true)); };

/** Espera um comando do app; se falhar, avisa. */
const tentar = (pedido: Promise<void>): Promise<void> => pedido.catch((e: unknown) => { avisar("erro", erroNativo(e)); });

export async function entrarNaChamada(nomeSala: string): Promise<void> {
  if (estado.sala === nomeSala && estado.fase !== "ociosa") return;
  if (chamadaNativa()) return entrarPeloApp(nomeSala);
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
      audioCaptureDefaults: capturaMicrofone("voz", false),
    });
    sala = r;
    const atual = r;
    // Baixa enquanto conecta, para o microfone já abrir com a voz tratada.
    void tratamentoDaVoz(r);
    const sync = () => void sincronizar(atual);
    r.on(RoomEvent.ParticipantConnected, (p) => { void aplicarVolume(p); sync(); })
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
      .on(RoomEvent.Disconnected, (motivo) => {
        if (atual !== sala) return;
        limpar();
        // Passar para o app (ou outra aba) derruba esta conexão de propósito: não é queda.
        if (motivo === lk.DisconnectReason.DUPLICATE_IDENTITY) avisar("info", t.erros.outroAparelho);
        else avisar("erro", t.erros.caiu);
      });
    await r.connect(urlLiveKit(entrada.url), entrada.token);
    if (minha !== geracao) { void r.disconnect(); return; }
    definir({ fase: "conectada" });
    await Promise.all([...r.remoteParticipants.values()].map((p) => aplicarVolume(p)));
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
  if (chamadaNativa()) { definir(OCIOSA); return tentar(sairNativa()); }
  const r = sala;
  sala = null;
  limpar();
  if (r) await r.disconnect();
}

export async function alternarMicrofone(): Promise<void> {
  if (chamadaNativa()) return tentar(microfoneNativo(!estado.microfone));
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
  if (chamadaNativa()) return refazerMicrofoneNativo();
  const r = sala;
  if (!r) return;
  const { Track } = await import("livekit-client");
  await abrindo.get(r)?.catch(() => {});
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

async function ligarCamera(r: Room): Promise<void> {
  const p = PRESETS_CAMERA[qualidadeCamera()];
  // Camada cheia na qualidade escolhida; o simulcast manda também camadas menores para as miniaturas.
  await r.localParticipant.setCameraEnabled(true,
    { resolution: { width: p.largura, height: p.altura, frameRate: p.fps } },
    { videoEncoding: { maxBitrate: p.bitrate, maxFramerate: p.fps }, simulcast: true });
}

function erroCamera(e: unknown): string {
  const semAcesso = e instanceof DOMException && (e.name === "NotAllowedError" || e.name === "NotFoundError");
  return semAcesso ? t.erros.camera : t.erros.conexao;
}

export async function alternarCamera(): Promise<void> {
  if (chamadaNativa()) return tentar(cameraNativa(estado.camera ? null : qualidadeCamera()));
  if (!sala) return;
  const r = sala;
  try {
    if (r.localParticipant.isCameraEnabled) await r.localParticipant.setCameraEnabled(false);
    else await ligarCamera(r);
  } catch (e) {
    avisar("erro", erroCamera(e));
  }
  if (sala) await sincronizar(sala);
}

/** Troca a qualidade da câmera; com ela ligada, republica na hora com a captura nova. */
export async function definirQualidadeCamera(q: QualidadeCamera): Promise<void> {
  gravarQualidadeCamera(q);
  if (chamadaNativa()) { if (estado.camera) await tentar(cameraNativa(q)); return; }
  const r = sala;
  if (!r) return;
  const { Track } = await import("livekit-client");
  const pub = r.localParticipant.getTrackPublication(Track.Source.Camera);
  if (!pub?.track || !r.localParticipant.isCameraEnabled) return;
  try {
    await r.localParticipant.unpublishTrack(pub.track);
    if (r === sala) await ligarCamera(r);
  } catch (e) {
    avisar("erro", erroCamera(e));
  }
  if (sala) await sincronizar(sala);
}

export async function alternarTela(): Promise<void> {
  if (chamadaNativa()) return tentar(telaNativa(estado.compartilhando ? null : qualidadeTela()));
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
  acompanharNativa(doApp);
}
