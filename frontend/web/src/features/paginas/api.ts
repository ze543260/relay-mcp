import { useMutation, useQueries, useQueryClient } from "@tanstack/react-query";
import { useMemo } from "react";
import type { Artefato, ArtefatoComConteudo } from "@/features/artefatos/api";
import { useSalasPorEspaco } from "@/features/salas/useSalas";
import { api } from "@/shared/api/cliente";
import { traduzirErro } from "@/shared/api/erros";
import type { Sala } from "@/shared/api/tipos";
import { avisar } from "@/shared/lib/avisar";
import { ehPagina, indexar, type Indice } from "./paginas";

/** Quantas páginas (as editadas por último) entram na busca de backlinks: cada uma é uma leitura do conteúdo. */
export const MAX_ANALISE = 60;

export interface GrupoPaginas {
  id: string;
  nome: string | null;
  canais: { sala: Sala; paginas: Artefato[] }[];
}

// Fora do componente: mesma função, mesmo resultado entre renderizações enquanto nada muda.
const juntarListas = (rs: { data?: Artefato[]; isPending: boolean }[]) => ({ listas: rs.map((r) => r.data), carregando: rs.some((r) => r.isPending) });
const juntarConteudos = (rs: { data?: ArtefatoComConteudo }[]) => rs.map((r) => r.data);

/**
 * Árvore de páginas: espaço → canal → páginas. Usa a mesma chave de cache da aba Artefatos,
 * então o SSE do canal aberto e a edição em qualquer lugar atualizam as duas telas.
 */
export function usePaginas(): { grupos: GrupoPaginas[]; todas: Artefato[]; indice: Indice; carregando: boolean } {
  const { grupos: gruposSalas, isPending } = useSalasPorEspaco(null);
  const salas = useMemo(() => gruposSalas.flatMap((g) => g.salas), [gruposSalas]);
  const { listas, carregando } = useQueries({
    queries: salas.map((s) => ({
      queryKey: ["artefatos", s.sala],
      queryFn: ({ signal }: { signal: AbortSignal }) => api<Artefato[]>(`/artefatos?${new URLSearchParams({ sala: s.sala })}`, { sinal: signal }),
      staleTime: 60_000,
    })),
    combine: juntarListas,
  });

  return useMemo(() => {
    const doCanal = new Map(salas.map((s, i) => [s.sala, (listas[i] ?? []).filter(ehPagina)]));
    const grupos = gruposSalas.map((g) => ({
      id: g.id,
      nome: g.nome,
      canais: g.salas.map((s) => ({ sala: s, paginas: doCanal.get(s.sala) ?? [] }))
        .sort((a, b) => b.paginas.length - a.paginas.length || (a.sala.titulo ?? a.sala.sala).localeCompare(b.sala.titulo ?? b.sala.sala)),
    }));
    const todas = [...doCanal.values()].flat().sort((a, b) => Date.parse(b.atualizado_em) - Date.parse(a.atualizado_em));
    return { grupos, todas, indice: indexar(todas), carregando: isPending || (salas.length > 0 && carregando && todas.length === 0) };
  }, [gruposSalas, salas, listas, carregando, isPending]);
}

/** Conteúdo atual das páginas mais recentes, para achar quem cita quem. Mesma chave do painel de artefato. */
export function useConteudos(paginas: readonly Artefato[], ativo: boolean): (ArtefatoComConteudo | undefined)[] {
  const alvo = paginas.slice(0, MAX_ANALISE);
  return useQueries({
    queries: alvo.map((p) => ({
      queryKey: ["artefato", p.id, "atual"],
      queryFn: ({ signal }: { signal: AbortSignal }) => api<ArtefatoComConteudo>(`/artefatos/${p.id}`, { sinal: signal }),
      staleTime: 5 * 60_000,
      enabled: ativo,
    })),
    combine: juntarConteudos,
  });
}

export interface NovaPagina {
  sala: string;
  titulo: string;
  conteudo: string;
  resumo: string;
}

export function useCriarPagina() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (d: NovaPagina) => api<Artefato>("/artefatos", { metodo: "POST", corpo: { ...d, tipo: "markdown" } }),
    onSuccess: (a) => void qc.invalidateQueries({ queryKey: ["artefatos", a.sala] }),
    onError: (e) => avisar("erro", traduzirErro(e).mensagem),
  });
}
