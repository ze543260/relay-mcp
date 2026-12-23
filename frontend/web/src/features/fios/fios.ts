import type { Mensagem } from "@/shared/api/tipos";
import { instanteDe } from "@/shared/lib/formato";

/** Até quantos rostos o selo do fio mostra. */
export const MAX_ROSTOS = 3;

export interface ResumoFio {
  total: number;
  /** Quem respondeu, do mais recente para o mais antigo, sem repetir. */
  participantes: string[];
  ultimaMs: number;
}

/**
 * Raiz do fio de uma mensagem: sobe pelo `reply_to` enquanto a citada estiver carregada.
 * Resposta a uma resposta cai no mesmo fio (como no Slack). Se a original não está no
 * histórico carregado, o id dela vira a raiz, para o fio não se partir em pedaços.
 */
export function raizDe(m: Mensagem, porId: ReadonlyMap<number, Mensagem>): number {
  let atual = m;
  const vistos = new Set<number>([m.id]);
  while (atual.reply_to !== undefined) {
    const pai = porId.get(atual.reply_to);
    if (!pai) return atual.reply_to;
    if (vistos.has(pai.id)) return pai.id; // ciclo (dado corrompido): para onde fechou
    vistos.add(pai.id);
    atual = pai;
  }
  return atual.id;
}

/** Resumo de cada fio com pelo menos uma resposta, pela raiz. Eventos do relay não contam. */
export function indexarFios(mensagens: readonly Mensagem[]): Map<number, ResumoFio> {
  const porId = new Map(mensagens.map((m) => [m.id, m]));
  const fios = new Map<number, ResumoFio>();
  for (const m of mensagens) {
    if (m.reply_to === undefined || m.de === "relay") continue;
    const raiz = raizDe(m, porId);
    const ms = instanteDe(m);
    const fio = fios.get(raiz) ?? { total: 0, participantes: [], ultimaMs: 0 };
    fio.total += 1;
    if (ms >= fio.ultimaMs) {
      fio.ultimaMs = ms;
      fio.participantes = [m.de, ...fio.participantes.filter((p) => p !== m.de)];
    } else if (!fio.participantes.includes(m.de)) {
      fio.participantes.push(m.de);
    }
    fios.set(raiz, fio);
  }
  return fios;
}

export interface Fio {
  raiz: Mensagem | undefined;
  respostas: Mensagem[];
}

/** Mensagens de um fio, em ordem de chegada. */
export function mensagensDoFio(raiz: number, mensagens: readonly Mensagem[]): Fio {
  const porId = new Map(mensagens.map((m) => [m.id, m]));
  const respostas = mensagens
    .filter((m) => m.id !== raiz && m.reply_to !== undefined && m.de !== "relay" && raizDe(m, porId) === raiz)
    .sort((a, b) => instanteDe(a) - instanteDe(b) || a.id - b.id);
  return { raiz: porId.get(raiz), respostas };
}
