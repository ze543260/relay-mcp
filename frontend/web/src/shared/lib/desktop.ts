// O app de computador do relay (frontend/desktop) abre este mesmo web e põe `window.relayDesktop` antes da página.

interface PonteDesktop {
  versao: string;
  /** `linux`, `windows` ou `macos`. */
  sistema: string;
  /** O webview daqui não tem WebRTC: quem faz a chamada é o app, em Rust. */
  chamadaNativa: boolean;
  chamar: <T>(comando: string, args?: Record<string, unknown>) => Promise<T>;
  /** Devolve a função que para de ouvir. */
  ouvir: <T>(evento: string, aoChegar: (dados: T) => void) => () => void;
}

declare global {
  interface Window {
    relayDesktop?: PonteDesktop;
  }
}

/** A ponte com o app, ou `null` no navegador. */
export const desktop = (): PonteDesktop | null => (typeof window === "undefined" ? null : window.relayDesktop ?? null);

export const chamadaNativa = (): boolean => desktop()?.chamadaNativa === true;
