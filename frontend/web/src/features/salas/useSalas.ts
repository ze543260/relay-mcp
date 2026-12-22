import { useQuery } from "@tanstack/react-query";
import { useMemo } from "react";
import { ESPACO_PADRAO, useCanais, useEspacos } from "@/features/espacos/api";
import { api } from "@/shared/api/cliente";
import type { Sala } from "@/shared/api/tipos";

export function useSalas(ativo = true) {
  return useQuery({
    queryKey: ["salas"],
    queryFn: ({ signal }) => api<Sala[]>("/salas", { sinal: signal }),
    enabled: ativo,
    // As outras salas não chegam pelo SSE da sala aberta: os selos se atualizam por aqui.
    refetchInterval: 20_000,
  });
}

/** Salas agrupadas por espaço, com os canais que ainda não têm mensagem (`/salas` só conhece os que têm).
 * Num servidor antigo, sem `/canais`, é um grupo só, sem nome. */
export function useSalasPorEspaco(atual: string | null) {
  const { data: salas, isPending } = useSalas();
  const { data: canais } = useCanais();
  const { data: espacos } = useEspacos();
  return useMemo(() => {
    const porNome = new Map<string, Sala>((salas ?? []).map((s) => [s.sala, s]));
    for (const c of canais ?? []) {
      if (c.legivel && c.tipo !== "reuniao" && !porNome.has(c.nome)) {
        porNome.set(c.nome, { sala: c.nome, titulo: c.titulo, espaco: c.espaco, tipo: c.tipo, arquivada: c.arquivado_em !== null, total: 0, agentes: [] });
      }
    }
    // A sala aberta pelo link aparece mesmo antes da primeira mensagem.
    const todas = atual === null || porNome.has(atual) ? [...porNome.values()] : [{ sala: atual, total: 0, agentes: [] } as Sala, ...porNome.values()];
    const visiveis = todas.filter((s) => !s.pai && (!s.arquivada || s.sala === atual));
    const espacoDe = (s: Sala) => s.espaco ?? espacos?.find((x) => s.sala.startsWith(`${x.id}.`))?.id ?? ESPACO_PADRAO;
    const varios = (espacos?.length ?? 0) > 1;
    const grupos = varios
      ? espacos!.map((x) => ({ id: x.id, nome: x.nome as string | null, salas: visiveis.filter((s) => espacoDe(s) === x.id) }))
      : [{ id: "todas", nome: null, salas: visiveis }];
    return { todas, grupos, isPending };
  }, [salas, canais, espacos, atual, isPending]);
}
