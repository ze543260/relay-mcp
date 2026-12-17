import { useSyncExternalStore } from "react";
import { gravar, ler } from "@/shared/lib/armazenamento";

// Qualidade do compartilhamento de tela, escolhida por quem compartilha e lembrada no navegador.
// Quem assiste recebe a camada do tamanho em que o vídeo aparece (adaptiveStream + simulcast com
// metade da resolução), então 4K só pesa para quem está em tela cheia.

export type QualidadeTela = "texto" | "fluido" | "qhd" | "uhd";

export interface PresetTela {
  largura: number;
  altura: number;
  fps: number;
  /** Teto de envio da camada cheia, em bits/s. */
  bitrate: number;
  /** "text" prioriza nitidez (perde quadros antes); "motion" prioriza fluidez. */
  dica: "text" | "motion";
}

export const PRESETS_TELA: Record<QualidadeTela, PresetTela> = {
  texto: { largura: 1920, altura: 1080, fps: 15, bitrate: 2_500_000, dica: "text" },
  fluido: { largura: 1920, altura: 1080, fps: 60, bitrate: 8_000_000, dica: "motion" },
  qhd: { largura: 2560, altura: 1440, fps: 60, bitrate: 12_000_000, dica: "motion" },
  uhd: { largura: 3840, altura: 2160, fps: 60, bitrate: 20_000_000, dica: "motion" },
};

export const QUALIDADES_TELA = Object.keys(PRESETS_TELA) as QualidadeTela[];

const CHAVE = "relay-chamada-qualidade-tela";
export const ehQualidadeTela = (v: unknown): v is QualidadeTela => typeof v === "string" && Object.hasOwn(PRESETS_TELA, v);

const salva = ler(CHAVE);
let atual: QualidadeTela = ehQualidadeTela(salva) ? salva : "texto";
const ouvintes = new Set<() => void>();

export const qualidadeTela = (): QualidadeTela => atual;

export function definirQualidadeTela(q: QualidadeTela): void {
  if (q === atual) return;
  atual = q;
  gravar(CHAVE, q);
  ouvintes.forEach((f) => f());
}

export function useQualidadeTela(): QualidadeTela {
  return useSyncExternalStore(
    (f) => { ouvintes.add(f); return () => { ouvintes.delete(f); }; },
    () => atual,
    () => "texto",
  );
}

// Som do microfone: "voz" (padrão, com filtros de voz) ou "alta" (música/instrumento: estéreo
// 128 kbps, sem cancelamento de eco, supressão de ruído nem ganho automático; pede fone).
export type ModoSom = "voz" | "alta";
const CHAVE_SOM = "relay-chamada-modo-som";
let somAtual: ModoSom = ler(CHAVE_SOM) === "alta" ? "alta" : "voz";
const ouvintesSom = new Set<() => void>();

export const modoSom = (): ModoSom => somAtual;
export const ehModoSom = (v: unknown): v is ModoSom => v === "voz" || v === "alta";

export function gravarModoSom(m: ModoSom): void {
  if (m === somAtual) return;
  somAtual = m;
  gravar(CHAVE_SOM, m);
  ouvintesSom.forEach((f) => f());
}

export function useModoSom(): ModoSom {
  return useSyncExternalStore(
    (f) => { ouvintesSom.add(f); return () => { ouvintesSom.delete(f); }; },
    () => somAtual,
    () => "voz",
  );
}
