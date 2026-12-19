import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "@tanstack/react-router";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { api, ErroApi } from "@/shared/api/cliente";

export interface ConfigJira {
  ligado: boolean;
  projetos: string[];
  site: string | null;
}

export interface Ticket {
  chave: string;
  titulo: string;
  status: string;
  /** Categoria fixa do Jira (o nome do status é traduzido e muda por fluxo). */
  categoria: "new" | "indeterminate" | "done" | "";
  tipo: string;
  prioridade: string;
  responsavel: string;
  atualizado: string;
  url: string;
}

const CINCO_MIN = 5 * 60_000;

export const useConfigJira = () => useQuery({
  queryKey: ["jira", "config"],
  queryFn: ({ signal }) => api<ConfigJira>("/jira", { sinal: signal }),
  staleTime: Infinity,
  retry: false,
});

/** 404/400/503 não adiantam repetir: o ticket não existe, é de outro projeto ou o Jira está desligado. */
const repetir = (vezes: number, e: unknown) => vezes < 1 && !(e instanceof ErroApi && [400, 404, 503].includes(e.status));

export const useTicket = (chave: string | null) => useQuery({
  queryKey: ["jira", "ticket", chave],
  queryFn: ({ signal }) => api<Ticket>(`/jira/tickets/${encodeURIComponent(chave!)}`, { sinal: signal }),
  enabled: chave !== null,
  staleTime: CINCO_MIN,
  retry: repetir,
});

const escapar = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/**
 * Chaves de ticket citadas no texto (`DEV-12` solto ou link `…/browse/DEV-12` do site configurado), na ordem,
 * sem repetir, no máximo `limite`. Ignora código (``` e `inline`) e chaves dentro de outros links.
 */
export function ticketsNoTexto(texto: string, cfg: ConfigJira | undefined, limite = 3): string[] {
  if (!cfg?.ligado || cfg.projetos.length === 0) return [];
  const semCodigo = texto.replace(/```[\s\S]*?(```|$)/g, " ").replace(/`[^`\n]*`/g, " ");
  const proj = cfg.projetos.map(escapar).join("|");
  const site = cfg.site ? escapar(cfg.site.replace(/^https?:\/\//, "")) : null;
  const padrao = new RegExp(
    (site ? `https?://${site}/browse/((?:${proj})-[1-9]\\d{0,6})(?![\\w-])|` : "") +
    `https?://\\S+|(?<![\\w/-])((?:${proj})-[1-9]\\d{0,6})(?![\\w-])`, "gi");
  const achadas: string[] = [];
  for (const m of semCodigo.matchAll(padrao)) {
    const chave = (m[1] ?? m[2])?.toUpperCase();
    if (chave && !achadas.includes(chave)) achadas.push(chave);
    if (achadas.length >= limite) break;
  }
  return achadas;
}

/** Sala de ticket (`dev-12`, criada pelo ticket-board): devolve a chave se o projeto for aceito. */
export function ticketDaSala(sala: string, cfg: ConfigJira | undefined): string | null {
  if (!cfg?.ligado) return null;
  const m = /^([a-z][a-z0-9_]{1,9})-([1-9]\d{0,6})$/i.exec(sala);
  return m && cfg.projetos.includes(m[1]!.toUpperCase()) ? `${m[1]!.toUpperCase()}-${m[2]}` : null;
}

export interface SalaTicket {
  sala: string;
  criada: boolean;
  ticket: Ticket;
}

/** Abre (ou reaproveita) a sala do ticket (`dev-123`) no servidor; a primeira vez grava o aviso com o link. */
export function useAbrirSalaTicket() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (chave: string) => api<SalaTicket>(`/jira/tickets/${encodeURIComponent(chave)}/sala`, { metodo: "POST", corpo: {} }),
    onSuccess: (r) => {
      qc.setQueryData(["jira", "ticket", r.ticket.chave], r.ticket);
      if (r.criada) void qc.invalidateQueries({ queryKey: ["salas"] });
    },
    onError: (e) => avisar("erro", traduzirErro(e).mensagem),
  });
}

/** Abre a sala do ticket e navega até ela. */
export function useIrParaSalaTicket() {
  const abrir = useAbrirSalaTicket();
  const navegar = useNavigate();
  const ir = (chave: string) => abrir.mutate(chave, { onSuccess: (r) => void navegar({ to: "/s/$sala", params: { sala: r.sala } }) });
  return { ir, abrindo: abrir.isPending ? abrir.variables : null };
}
