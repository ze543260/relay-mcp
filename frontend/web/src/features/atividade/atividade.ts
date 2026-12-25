import type { Fato } from "@/features/memoria/api";
import type { Mensagem, Sala } from "@/shared/api/tipos";
import { instanteDe } from "@/shared/lib/formato";

export const FILTROS = ["tudo", "mencoes", "respostas", "diretas", "decisoes"] as const;
export type FiltroAtividade = (typeof FILTROS)[number];
export const ehFiltro = (x: unknown): x is FiltroAtividade => FILTROS.some((f) => f === x);

export type ItemAtividade =
  | { tipo: "mencao" | "resposta" | "direta"; chave: string; sala: Sala; mensagem: Mensagem; ms: number; naoLida: boolean; raiz?: number }
  | { tipo: "decisao"; chave: string; sala: Sala; fato: Fato; ms: number; naoLida: true };

const escapar = (x: string) => x.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** `@nome` ou `@apelido`, sem pegar `@nomeoutro`. */
export function regexMencao(nomes: readonly string[]): RegExp | null {
  const validos = nomes.filter((n) => n.length > 0);
  return validos.length ? new RegExp(`@(${validos.map(escapar).join("|")})(?![\\w-])`, "i") : null;
}

/**
 * O que, nas últimas mensagens de um canal, é comigo: diretas, respostas a mensagens minhas e menções.
 * Uma mensagem entra uma vez só, na categoria mais forte (direta > resposta > menção).
 * As últimas `naoLidas` mensagens do canal contam como não lidas (mesma regra do selo da barra lateral).
 */
export function atividadeDoCanal(sala: Sala, mensagens: readonly Mensagem[], eu: string, mencao: RegExp | null): ItemAtividade[] {
  const minhas = new Set(mensagens.filter((m) => m.de === eu).map((m) => m.id));
  const corte = mensagens.length - Math.max(0, sala.nao_lidas ?? 0);
  return mensagens.flatMap((m, i): ItemAtividade[] => {
    if (m.de === eu || m.de === "relay") return [];
    const tipo = m.para === eu ? "direta"
      : m.reply_to !== undefined && minhas.has(m.reply_to) ? "resposta"
      : mencao?.test(m.texto) ? "mencao" : null;
    if (!tipo) return [];
    return [{ tipo, chave: `m${m.id}`, sala, mensagem: m, ms: instanteDe(m), naoLida: i >= corte, ...(tipo === "resposta" ? { raiz: m.reply_to } : {}) }];
  });
}

export function filtrar(itens: readonly ItemAtividade[], filtro: FiltroAtividade, soNaoLidas: boolean): ItemAtividade[] {
  const tipo: Record<Exclude<FiltroAtividade, "tudo">, ItemAtividade["tipo"]> = { mencoes: "mencao", respostas: "resposta", diretas: "direta", decisoes: "decisao" };
  return itens.filter((x) => (filtro === "tudo" || x.tipo === tipo[filtro]) && (!soNaoLidas || x.naoLida));
}

export function contar(itens: readonly ItemAtividade[]): Record<FiltroAtividade, number> {
  const n = { tudo: 0, mencoes: 0, respostas: 0, diretas: 0, decisoes: 0 };
  for (const x of itens) {
    if (!x.naoLida) continue;
    n.tudo += 1;
    n[x.tipo === "mencao" ? "mencoes" : x.tipo === "resposta" ? "respostas" : x.tipo === "direta" ? "diretas" : "decisoes"] += 1;
  }
  return n;
}

/** Agrupa por dia (chave AAAA-MM-DD local), do mais recente para o mais antigo. */
export function porDia<T extends { ms: number }>(itens: readonly T[]): [string, T[]][] {
  const grupos = new Map<string, T[]>();
  for (const x of [...itens].sort((a, b) => b.ms - a.ms)) {
    const dia = new Date(x.ms).toLocaleDateString("sv-SE");
    grupos.set(dia, [...(grupos.get(dia) ?? []), x]);
  }
  return [...grupos];
}
