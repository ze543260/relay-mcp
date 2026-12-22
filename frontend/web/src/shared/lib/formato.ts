import type { Mensagem } from "../api/tipos";

import { CORES_AGENTES as CORES } from "@/styles/tokens";

/** `claude-ana` → `ana`: sem outra informação, o agente é de quem está no nome. */
export const semPrefixo = (nome: string): string => nome.replace(/^claude-/, "") || nome;

/** Índice (0–7) da cor de uma pessoa. O agente usa a cor de quem responde por ele. */
export function indiceCor(nome: string): number {
  let h = 0;
  for (const c of semPrefixo(nome)) h = (h * 31 + c.charCodeAt(0)) >>> 0;
  return h % CORES.length;
}

/** Cor fixa (hex), para onde não dá para usar os tokens `--agente-N`, que mudam com o tema. */
export const corDe = (nome: string): string => CORES[indiceCor(nome)] ?? CORES[0];

export const siglaDe = (nome: string): string => semPrefixo(nome).slice(0, 2).toUpperCase();

/** Claudes e bots (modelos locais) contam como IA; o resto é humano. */
export const ehIa = (nome: string): boolean => /^(claude|gemma|qwen|llama|gpt)/.test(nome);

export const instanteDe = (m: Mensagem): number =>
  m.criado_em ? Date.parse(m.criado_em) : (m.criado ?? 0) * 1000;

const fmtHora = new Intl.DateTimeFormat("pt-BR", { hour: "2-digit", minute: "2-digit" });
const fmtDiaHora = new Intl.DateTimeFormat("pt-BR", { day: "2-digit", month: "2-digit", hour: "2-digit", minute: "2-digit" });

export function horaDe(ms: number): string {
  const d = new Date(ms);
  return (new Date().toDateString() === d.toDateString() ? fmtHora : fmtDiaHora).format(d);
}

/** Só a hora, sem a data (margem de uma mensagem agrupada). */
export const horaCurta = (ms: number): string => fmtHora.format(new Date(ms));

/** "agora", "18 min", "3 h", "2 d": há quanto tempo. */
export function haQuanto(ms: number): string {
  const min = Math.max(0, Math.floor((Date.now() - ms) / 60_000));
  if (min < 1) return "agora";
  if (min < 60) return `${min} min`;
  if (min < 1440) return `${Math.floor(min / 60)} h`;
  return `${Math.floor(min / 1440)} d`;
}

// crypto.randomUUID só existe em contexto seguro (HTTPS/localhost); pelo IP do Tailscale é http.
export const novoId = (): string =>
  typeof crypto.randomUUID === "function"
    ? crypto.randomUUID()
    : Array.from(crypto.getRandomValues(new Uint8Array(16)), (b) => b.toString(16).padStart(2, "0")).join("");

// "José Vitor" → "jose-vitor": tira acento antes de filtrar, senão a letra some junto.
export const normalizarNome = (bruto: string): string =>
  bruto.normalize("NFD").replace(/\p{Diacritic}/gu, "")
    .trim().toLowerCase().replace(/\s+/g, "-").replace(/[^\w.-]/g, "").slice(0, 32);

/** Uma linha de texto puro a partir de Markdown/LaTeX (citações, notificações, prévias). */
export function resumo(texto: string, max = 140): string {
  const limpo = texto
    .replace(/```[\s\S]*?```/g, " [código] ")
    .replace(/\$\$[\s\S]*?\$\$/g, " [fórmula] ")
    .replace(/^\s*\|?\s*:?-{3,}.*$/gm, " ")
    .replace(/[|#>*_`~$]/g, " ")
    .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/\s+/g, " ")
    .trim();
  return limpo.length > max ? `${limpo.slice(0, max - 1)}…` : limpo;
}
