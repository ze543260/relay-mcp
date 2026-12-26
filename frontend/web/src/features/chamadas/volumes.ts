import { useSyncExternalStore } from "react";
import { gravar, lerJson } from "@/shared/lib/armazenamento";

// Volume de cada participante, só para quem ouve: a voz (com mudo à parte, que lembra o nível) e o
// áudio da tela. Lembrado no navegador por identidade, vale nas próximas chamadas.

export interface VolumePessoa {
  /** Volume da voz, de 0 a 1. */
  voz: number;
  /** Voz silenciada sem perder o nível escolhido. */
  mudo: boolean;
  /** Volume do áudio da tela, de 0 a 1. */
  tela: number;
}

export const VOLUME_PADRAO: VolumePessoa = { voz: 1, mudo: false, tela: 1 };

const CHAVE = "relay-chamada-volumes";
const nivel = (v: unknown): number => (typeof v === "number" && Number.isFinite(v) ? Math.min(1, Math.max(0, v)) : 1);

function carregar(): Record<string, VolumePessoa> {
  const bruto = lerJson<unknown>(CHAVE, {});
  if (typeof bruto !== "object" || bruto === null || Array.isArray(bruto)) return {};
  const saida: Record<string, VolumePessoa> = {};
  for (const [id, v] of Object.entries(bruto)) {
    if (typeof v !== "object" || v === null) continue;
    const o = v as Record<string, unknown>;
    saida[id] = { voz: nivel(o.voz), mudo: o.mudo === true, tela: nivel(o.tela) };
  }
  return saida;
}

let volumes = carregar();
const ouvintes = new Set<() => void>();

/** Só quem saiu do padrão. */
export const volumesSalvos = (): Record<string, VolumePessoa> => volumes;

export const volumeDe = (identidade: string): VolumePessoa => volumes[identidade] ?? VOLUME_PADRAO;

/** Volume que de fato toca a voz (0 quando silenciada). */
export const volumeVoz = (v: VolumePessoa): number => (v.mudo ? 0 : v.voz);

export function gravarVolume(identidade: string, parcial: Partial<VolumePessoa>): VolumePessoa {
  const novo = { ...volumeDe(identidade), ...parcial };
  novo.voz = nivel(novo.voz);
  novo.tela = nivel(novo.tela);
  const padrao = novo.voz === 1 && !novo.mudo && novo.tela === 1;
  const { [identidade]: _, ...resto } = volumes;
  // Quem volta ao padrão sai do mapa: não acumula gente que nunca mais aparece.
  volumes = padrao ? resto : { ...resto, [identidade]: novo };
  gravar(CHAVE, Object.keys(volumes).length ? JSON.stringify(volumes) : null);
  ouvintes.forEach((f) => f());
  return novo;
}

export function useVolume(identidade: string): VolumePessoa {
  return useSyncExternalStore(
    (f) => { ouvintes.add(f); return () => { ouvintes.delete(f); }; },
    () => volumeDe(identidade),
    () => VOLUME_PADRAO,
  );
}
