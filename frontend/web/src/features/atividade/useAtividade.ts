import { useQueries } from "@tanstack/react-query";
import { useMemo } from "react";
import { useAgentes } from "@/features/agentes/useAgentes";
import { useSessao } from "@/features/auth/sessao";
import { useEsperam } from "@/features/inicio/useEsperam";
import { useSalas } from "@/features/salas/useSalas";
import { api } from "@/shared/api/cliente";
import type { Mensagem, PaginaHistorico, Sala } from "@/shared/api/tipos";
import { atividadeDoCanal, regexMencao, type ItemAtividade } from "./atividade";

/** Quantos canais (os de mensagem mais recente) a Atividade olha, além dos que me citam. */
export const MAX_CANAIS = 12;
/** Mensagens lidas de cada canal: cobre respostas a mensagens minhas de horas atrás sem pesar. */
const POR_CANAL = 60;

// Fora do componente: com a mesma função, o useQueries devolve o mesmo resultado enquanto nada muda.
const juntar = (rs: { data?: Mensagem[]; isPending: boolean }[]) => ({ dados: rs.map((r) => r.data), carregando: rs.some((r) => r.isPending) });

/**
 * Atividade estilo Slack, montada no cliente sobre `/salas` e `/mensagens/historico`:
 * menções, respostas, diretas e as decisões de ata que esperam por mim (de `useEsperam`).
 */
export function useAtividade(): { itens: ItemAtividade[]; canais: number; carregando: boolean } {
  const { nome, logado } = useSessao();
  const { data: salas, isPending } = useSalas(logado);
  const { data: agentes } = useAgentes(logado);
  const { itens: esperam } = useEsperam();
  const apelido = agentes?.find((a) => a.nome === nome)?.apelido ?? "";

  const olhar = useMemo((): Sala[] => {
    const comConversa = (salas ?? []).filter((s) => s.total > 0 && !s.arquivada);
    const recentes = [...comConversa].sort((a, b) => (b.ultimo_id ?? 0) - (a.ultimo_id ?? 0)).slice(0, MAX_CANAIS);
    const citam = comConversa.filter((s) => (s.mencoes ?? 0) > 0 && !recentes.includes(s));
    return [...recentes, ...citam];
  }, [salas]);

  const historicos = useQueries({
    queries: olhar.map((s) => ({
      // O último id na chave: mensagem nova no canal busca de novo; sem novidade, fica no cache.
      queryKey: ["atividade", s.sala, s.ultimo_id ?? 0],
      queryFn: ({ signal }: { signal: AbortSignal }) =>
        api<PaginaHistorico>(`/mensagens/historico?${new URLSearchParams({ sala: s.sala, limite: String(POR_CANAL) })}`, { sinal: signal })
          .then((r) => r.mensagens),
      staleTime: 60_000,
    })),
    combine: juntar,
  });

  const itens = useMemo(() => {
    const mencao = regexMencao([nome, apelido]);
    const mensagens = olhar.flatMap((s, i) => atividadeDoCanal(s, historicos.dados[i] ?? [], nome, mencao));
    const decisoes = esperam.flatMap((x): ItemAtividade[] =>
      x.tipo === "fato" ? [{ tipo: "decisao", chave: x.chave, sala: x.sala, fato: x.fato, ms: x.ms, naoLida: true }] : []);
    return [...mensagens, ...decisoes].sort((a, b) => b.ms - a.ms);
  }, [olhar, historicos.dados, esperam, nome, apelido]);

  return { itens, canais: olhar.length, carregando: isPending || (olhar.length > 0 && historicos.carregando && itens.length === 0) };
}
