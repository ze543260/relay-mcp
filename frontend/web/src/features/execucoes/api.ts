import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { api } from "@/shared/api/cliente";

// Execuções de agente (relay-api: /execucoes*). docs/PLANO-SIGILO.md, seção 5.

export type Operacao = "criar" | "editar" | "apagar" | "externo";

export interface Execucao {
  id: string;
  agente: string;
  dono: string | null;
  /** mcp, fluxo, vigia, api ou oauth:<app>. */
  origem: string;
  inicio: string;
  fim: string;
  desfeita_em: string | null;
  desfeita_por: string | null;
  passos: number;
  externos: number;
  pendentes: number;
}

export interface Passo {
  id: number;
  area: string;
  alvo: number | null;
  sala: string | null;
  operacao: Operacao;
  quando: string;
  desfeito_em: string | null;
  resumo?: string;
  campos?: string[];
  descricao?: string | null;
  link?: string | null;
}

export interface ExecucaoDetalhe extends Execucao {
  itens: Passo[];
  /** Passos em canais ou itens que quem pede não lê. */
  restritos: number;
}

export interface Saldo {
  desfeitos: number[];
  conflitos: { id: number; motivo: "mudou_depois" | "restrito" | "sem_permissao" | "desconhecido" }[];
  externos: { id: number; descricao: string | null; link: string | null }[];
}

const e = encodeURIComponent;

/** 404 = quem pede não pode ver as execuções desse agente: a seção some, sem erro. */
export function useExecucoes(agente: string | null) {
  return useQuery({
    queryKey: ["execucoes", agente],
    queryFn: ({ signal }) => api<Execucao[]>(`/execucoes?agente=${e(agente ?? "")}&limite=30`, { sinal: signal }),
    enabled: agente !== null,
    retry: false,
  });
}

/** Execução que mexeu num item (mensagem, tarefa). */
export function useExecucaoDoItem(area: string, alvo: number | null) {
  return useQuery({
    queryKey: ["execucoes", "item", area, alvo],
    queryFn: ({ signal }) => api<Execucao[]>(`/execucoes?area=${e(area)}&alvo=${alvo}`, { sinal: signal }),
    enabled: alvo !== null,
    retry: false,
  });
}

export function useExecucao(id: string | null) {
  return useQuery({
    queryKey: ["execucao", id],
    queryFn: ({ signal }) => api<ExecucaoDetalhe>(`/execucoes/${e(id ?? "")}`, { sinal: signal }),
    enabled: id !== null,
  });
}

export function useDesfazer() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, passos }: { id: string; passos?: number[] }) =>
      api<Saldo>(`/execucoes/${e(id)}/desfazer`, { metodo: "POST", corpo: passos ? { passos } : {} }),
    // O que foi desfeito pode estar em qualquer lista: recarrega tudo.
    onSuccess: () => qc.invalidateQueries(),
  });
}
