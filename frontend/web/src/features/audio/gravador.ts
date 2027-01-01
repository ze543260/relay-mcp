import { useCallback, useEffect, useRef, useState } from "react";

/** Barras da onda guardadas com o áudio (o balão desenha estas). */
export const BARRAS = 48;
/** Teto de um áudio: acima disso vira anexo comum. */
export const DURACAO_MAX_MS = 3 * 60_000;

export interface Gravacao {
  arquivo: File;
  duracao_ms: number;
  onda: number[];
  url: string;
}

type Fase = "parado" | "pedindo" | "gravando" | "pronto";

/** Opus em WebM onde dá (Chrome, Firefox, Android); AAC em MP4 no Safari. 32 kbps mono basta para voz. */
function formato(): { mime: string; ext: string } {
  for (const [mime, ext] of [["audio/webm;codecs=opus", "webm"], ["audio/ogg;codecs=opus", "ogg"], ["audio/mp4", "m4a"]] as const) {
    if (typeof MediaRecorder !== "undefined" && MediaRecorder.isTypeSupported(mime)) return { mime, ext };
  }
  return { mime: "", ext: "webm" };
}

/** Reduz os níveis colhidos durante a gravação a BARRAS valores de 0 a 100. */
export function resumirOnda(niveis: number[], barras = BARRAS): number[] {
  if (!niveis.length) return Array.from({ length: barras }, () => 0);
  const pico = Math.max(...niveis, 1e-3);
  return Array.from({ length: barras }, (_, i) => {
    const ini = Math.floor((i * niveis.length) / barras);
    const fim = Math.max(ini + 1, Math.floor(((i + 1) * niveis.length) / barras));
    const fatia = niveis.slice(ini, fim);
    return Math.round((Math.max(...fatia) / pico) * 100);
  });
}

/** Grava do microfone, colhendo o nível para a onda. `ao vivo` traz as últimas barras para o visor. */
export function useGravador() {
  const [fase, setFase] = useState<Fase>("parado");
  const [ms, setMs] = useState(0);
  const [aoVivo, setAoVivo] = useState<number[]>([]);
  const [erro, setErro] = useState<string | null>(null);
  const [gravacao, setGravacao] = useState<Gravacao | null>(null);
  const partes = useRef<{ rec: MediaRecorder; stream: MediaStream; ctx: AudioContext; niveis: number[]; inicio: number; timer: number; cancelado: boolean } | null>(null);

  const soltar = useCallback(() => {
    const p = partes.current;
    if (!p) return;
    clearInterval(p.timer);
    p.stream.getTracks().forEach((t) => t.stop());
    void p.ctx.close();
    partes.current = null;
  }, []);

  const descartar = useCallback(() => {
    if (partes.current) {
      partes.current.cancelado = true;
      if (partes.current.rec.state !== "inactive") partes.current.rec.stop();
      soltar();
    }
    setGravacao((g) => { if (g) URL.revokeObjectURL(g.url); return null; });
    setFase("parado");
    setMs(0);
    setAoVivo([]);
  }, [soltar]);

  const parar = useCallback(() => {
    const p = partes.current;
    if (p && p.rec.state !== "inactive") p.rec.stop();
  }, []);

  const comecar = useCallback(async () => {
    setErro(null);
    setFase("pedindo");
    let stream: MediaStream;
    try {
      stream = await navigator.mediaDevices.getUserMedia({ audio: { echoCancellation: true, noiseSuppression: true, channelCount: 1 } });
    } catch (e) {
      setErro(e instanceof DOMException && e.name === "NotAllowedError" ? "permissao" : "microfone");
      setFase("parado");
      return;
    }
    const { mime, ext } = formato();
    const rec = new MediaRecorder(stream, mime ? { mimeType: mime, audioBitsPerSecond: 32_000 } : undefined);
    const ctx = new AudioContext();
    const analisador = ctx.createAnalyser();
    analisador.fftSize = 512;
    ctx.createMediaStreamSource(stream).connect(analisador);
    const amostra = new Uint8Array(analisador.fftSize);
    const pedacos: Blob[] = [];
    const inicio = performance.now();
    const niveis: number[] = [];
    const timer = window.setInterval(() => {
      analisador.getByteTimeDomainData(amostra);
      let soma = 0;
      for (const v of amostra) soma += ((v - 128) / 128) ** 2;
      const rms = Math.sqrt(soma / amostra.length);
      niveis.push(rms);
      const agora = performance.now() - inicio;
      setMs(agora);
      setAoVivo(resumirOnda(niveis.slice(-60), 30));
      if (agora >= DURACAO_MAX_MS) rec.stop();
    }, 100);
    partes.current = { rec, stream, ctx, niveis, inicio, timer, cancelado: false };
    rec.ondataavailable = (e) => { if (e.data.size) pedacos.push(e.data); };
    rec.onstop = () => {
      const p = partes.current;
      const cancelado = p?.cancelado ?? true;
      const duracao_ms = Math.round(performance.now() - inicio);
      soltar();
      if (cancelado || !pedacos.length) return;
      const tipo = (mime || pedacos[0]!.type || "audio/webm").split(";")[0]!;
      const arquivo = new File(pedacos, `audio-${new Date().toISOString().replace(/[:.]/g, "-")}.${ext}`, { type: tipo });
      setGravacao({ arquivo, duracao_ms, onda: resumirOnda(niveis), url: URL.createObjectURL(arquivo) });
      setFase("pronto");
    };
    rec.start(250);
    setFase("gravando");
  }, [soltar]);

  useEffect(() => () => { partes.current && (partes.current.cancelado = true); soltar(); }, [soltar]);

  return { fase, ms, aoVivo, erro, gravacao, comecar, parar, descartar, limparErro: () => setErro(null) };
}

export function relogio(ms: number): string {
  const s = Math.floor(ms / 1000);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}
