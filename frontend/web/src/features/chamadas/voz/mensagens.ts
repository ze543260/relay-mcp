// O que a página e o AudioWorklet dizem um ao outro.

/** O que tratar na voz de quem fala. */
export interface AjustesVoz {
  /** Supressão de ruído (DeepFilterNet3). */
  ruido: boolean;
  /** Nivelamento do volume. */
  nivel: boolean;
}

export interface OpcoesProcessador {
  codigo: WebAssembly.Module;
  /** Só com a supressão de ruído. */
  modelo: ArrayBuffer | null;
  nivel: boolean;
}

/** `pronto`: já trata a voz. `lento`: o aparelho não acompanha. `falhou`: a voz está passando sem tratamento. */
export type AvisoProcessador = "pronto" | "lento" | "falhou";

export const NOME_PROCESSADOR = "relay-voz";
