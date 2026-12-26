import { chamadaNativa } from "@/shared/lib/desktop";

// Onde a tela pode ser capturada. Navegador de celular não captura tela: no Android quem faz isso é o app do Relay.
// Não dá para confiar só na existência de getDisplayMedia: há navegador Android que tem a função e sempre recusa.

export type ModoTela =
  /** Aqui mesmo: o navegador do computador, ou o app de computador. */
  | "navegador"
  /** Android: a chamada passa para o app. */
  | "app"
  /** iPhone e iPad: sem captura no navegador e sem app. */
  | "ios"
  /** Computador sem suporte (navegador antigo ou página sem HTTPS). */
  | "nenhum";

type Navegador = Pick<Navigator, "userAgent" | "maxTouchPoints"> & { mediaDevices?: Partial<MediaDevices> };

export function modoTela(nav: Navegador = navigator): ModoTela {
  if (chamadaNativa()) return "navegador";
  const { userAgent: ua, maxTouchPoints: toques } = nav;
  if (/Android/i.test(ua)) return "app";
  // O iPad se apresenta como Mac, mas Mac não tem tela de toque.
  if (/iPhone|iPad|iPod/.test(ua) || (/Macintosh/.test(ua) && toques > 1)) return "ios";
  if (typeof nav.mediaDevices?.getDisplayMedia === "function") return "navegador";
  // Android com "versão para computador" ligada esconde o nome do sistema.
  return /Linux/.test(ua) && toques > 0 ? "app" : "nenhum";
}

export const URL_APK = "https://github.com/ze543260/relay-mcp/releases/latest/download/relay.apk";

/** Abre o app nesta chamada; sem o app (ou com uma versão sem chamadas), o navegador baixa o APK. */
export const linkApp = (sala: string): string =>
  `intent://chamada/${encodeURIComponent(sala)}#Intent;scheme=relay;package=dev.josev.relay;S.browser_fallback_url=${encodeURIComponent(URL_APK)};end`;
