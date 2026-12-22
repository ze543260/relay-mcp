import { useSyncExternalStore } from "react";

// Como a chamada aparece (o que ela é fica em estado.ts): tela inteira do canal, ou minimizada enquanto se usa o resto do app.

export type ModoPalco = "palco" | "grade";

export interface Vista {
  /** A pessoa quer a chamada grande. Só aparece no canal dela; fora dele fica minimizada. */
  aberta: boolean;
  /** O palco está montado agora: a versão minimizada some. */
  visivel: boolean;
  /** null = escolhe sozinho: palco quando alguém mostra a tela, grade quando não. */
  modo: ModoPalco | null;
  /** Quem a pessoa fixou no destaque (`tela:nome` ou `pessoa:nome`). */
  foco: string | null;
}

const INICIAL: Vista = { aberta: true, visivel: false, modo: null, foco: null };
let vista = INICIAL;
const ouvintes = new Set<() => void>();

export function mudarVista(parcial: Partial<Vista>): void {
  vista = { ...vista, ...parcial };
  ouvintes.forEach((f) => f());
}

/** Chamada nova começa grande e sem as escolhas da anterior. */
export const novaVista = (): void => mudarVista({ aberta: true, modo: null, foco: null });

export const useVista = (): Vista => useSyncExternalStore(
  (f) => { ouvintes.add(f); return () => { ouvintes.delete(f); }; },
  () => vista,
  () => INICIAL,
);
