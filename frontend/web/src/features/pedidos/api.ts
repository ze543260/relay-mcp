import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { api } from "@/shared/api/cliente";

// Pedidos a agentes de outra pessoa (relay-api: pedidos.rs): o dono aprova ou nega.

export interface Pedido {
  id: number;
  tipo: "mensagem" | "tarefa";
  sala: string;
  agente: string;
  /** Quem pediu: pessoa ou agente de outra pessoa. */
  de: string;
  msg_id: number | null;
  tarefa_id: number | null;
  resumo: string;
  estado: "pendente" | "aprovado" | "negado";
  criado_em: string;
  decidido_em: string | null;
  repassado_a: string | null;
}

export function usePedidos() {
  return useQuery({
    queryKey: ["pedidos"],
    queryFn: ({ signal }) => api<Pedido[]>("/pedidos", { sinal: signal }),
    refetchInterval: 30_000,
    retry: false,
  });
}

export function useDecidirPedido() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, acao }: { id: number; acao: "aprovar" | "negar" }) =>
      api<{ estado: string; repassado_a?: string | null }>(`/pedidos/${id}/${acao}`, { metodo: "POST" }),
    onSuccess: () => {
      void qc.invalidateQueries({ queryKey: ["pedidos"] });
      void qc.invalidateQueries({ queryKey: ["tarefas"] });
    },
  });
}
