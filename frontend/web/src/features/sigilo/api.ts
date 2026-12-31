import { useMutation, useQueryClient } from "@tanstack/react-query";
import { api } from "@/shared/api/cliente";

// Níveis de sigilo (relay-api: PUT /nivel/{area}/{id}; canal em PATCH /canais; habilitação em PATCH /espacos/*/membros).

export const NIVEIS = [0, 1, 2, 3] as const;
export type Nivel = (typeof NIVEIS)[number];
export type AreaComNivel = "tarefa" | "fato" | "artefato";

/** Chaves de consulta que mostram cada área, para recarregar depois da mudança. */
const CHAVES: Record<AreaComNivel, string[]> = {
  tarefa: ["tarefas", "tarefa", "pilha"],
  fato: ["fatos", "fato", "grafo"],
  artefato: ["artefatos", "artefato"],
};

export function useMudarNivel() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ area, id, nivel }: { area: AreaComNivel; id: number; nivel: Nivel | null }) =>
      api<{ nivel: Nivel | null }>(`/nivel/${area}/${id}`, { metodo: "PUT", corpo: { nivel } }),
    onSuccess: (_r, { area }) => Promise.all(CHAVES[area].map((c) => qc.invalidateQueries({ queryKey: [c] }))),
  });
}
