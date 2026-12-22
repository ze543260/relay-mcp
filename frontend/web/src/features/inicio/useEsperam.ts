import { useQueries } from "@tanstack/react-query";
import { useMemo } from "react";
import { useAgentes } from "@/features/agentes/useAgentes";
import { useSessao } from "@/features/auth/sessao";
import type { Reuniao } from "@/features/equipe/api";
import type { Fato } from "@/features/memoria/api";
import { useSalas } from "@/features/salas/useSalas";
import { api } from "@/shared/api/cliente";
import type { Mensagem, PaginaHistorico, Sala } from "@/shared/api/tipos";
import { instanteDe } from "@/shared/lib/formato";

export type ItemEspera =
  | { tipo: "mensagem"; chave: string; sala: Sala; mensagem: Mensagem; ms: number }
  | { tipo: "fato"; chave: string; sala: Sala; fato: Fato; ms: number };

const escapar = (x: string) => x.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");

/** Últimas mensagens de um canal: servem de prévia e para achar as menções não lidas. */
export const consultaPrevia = (s: Sala) => ({
  queryKey: ["previa", s.sala],
  queryFn: ({ signal }: { signal: AbortSignal }) =>
    api<PaginaHistorico>(`/mensagens/historico?${new URLSearchParams({ sala: s.sala, limite: String(Math.min(100, Math.max(5, s.nao_lidas ?? 0))) })}`, { sinal: signal })
      .then((r) => r.mensagens),
  staleTime: 30_000,
});

/**
 * O que depende de mim: mensagens não lidas que me citam e fatos de ata que eu posso confirmar.
 * Usado no Início e no selo da barra lateral (o cache das consultas é o mesmo).
 */
export function useEsperam(): { itens: ItemEspera[]; carregando: boolean } {
  const { nome, logado } = useSessao();
  const { data: salas, isPending } = useSalas(logado);
  const { data: agentes } = useAgentes(logado);
  const apelido = agentes?.find((a) => a.nome === nome)?.apelido;

  const citado = useMemo(() => (salas ?? []).filter((s) => (s.mencoes ?? 0) > 0), [salas]);
  // Fatos a confirmar nascem em ata: só canais que já tiveram reunião precisam ser consultados.
  const comReuniao = useMemo(() => {
    const pais = new Set((salas ?? []).flatMap((s) => (s.pai ? [s.pai] : [])));
    return (salas ?? []).filter((s) => pais.has(s.sala));
  }, [salas]);

  const previas = useQueries({ queries: citado.map(consultaPrevia), combine: (rs) => rs.map((r) => r.data) });
  const candidatos = useQueries({
    queries: comReuniao.map((s) => ({
      queryKey: ["candidatos", s.sala],
      queryFn: ({ signal }: { signal: AbortSignal }) => api<Fato[]>(`/fatos/candidatos?${new URLSearchParams({ sala: s.sala })}`, { sinal: signal }),
      staleTime: 60_000,
    })),
    combine: (rs) => rs.map((r) => r.data),
  });
  const reunioes = useQueries({
    queries: comReuniao.map((s, i) => ({
      queryKey: ["reunioes", s.sala],
      queryFn: ({ signal }: { signal: AbortSignal }) => api<Reuniao[]>(`/reunioes?${new URLSearchParams({ sala: s.sala })}`, { sinal: signal }),
      staleTime: 60_000,
      enabled: (candidatos[i]?.length ?? 0) > 0,
    })),
    combine: (rs) => rs.map((r) => r.data),
  });

  const itens = useMemo(() => {
    const mencao = new RegExp(`@(${[nome, apelido].filter((x): x is string => !!x).map(escapar).join("|")})(?![\\w-])`, "i");
    const mensagens = citado.flatMap((sala, i): ItemEspera[] =>
      (previas[i] ?? []).filter((m) => m.de !== nome).slice(-(sala.nao_lidas ?? 0))
        .filter((m) => m.de !== "relay" && (m.para === nome || mencao.test(m.texto)))
        .map((m) => ({ tipo: "mensagem", chave: `m${m.id}`, sala, mensagem: m, ms: instanteDe(m) })));
    // O servidor só deixa decidir quem participou da reunião de origem.
    const fatos = comReuniao.flatMap((sala, i): ItemEspera[] =>
      (candidatos[i] ?? []).filter((f) => {
        const r = reunioes[i]?.find((x) => String(x.id) === f.origem.id);
        return r && (r.criada_por === nome || r.participantes.includes(nome));
      }).map((f) => ({ tipo: "fato", chave: `f${f.id}`, sala, fato: f, ms: Date.parse(f.criado_em) })));
    return [...mensagens, ...fatos].sort((a, b) => b.ms - a.ms);
  }, [citado, comReuniao, previas, candidatos, reunioes, nome, apelido]);

  return { itens, carregando: isPending };
}
