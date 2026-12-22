import { useQueries } from "@tanstack/react-query";
import { createContext, useContext, useMemo, type ReactNode } from "react";
import { api } from "@/shared/api/cliente";
import { ehIa, indiceCor, semPrefixo } from "@/shared/lib/formato";
import { useEspacos, type Membro, type PapelEspaco } from "@/features/espacos/api";

export interface Identidade {
  ia: boolean;
  /** Quem responde pelo agente; null para gente e para agente sem dono conhecido. */
  dono: string | null;
  /** Token da cor da pessoa (o agente usa a do dono). */
  cor: string;
}

type Registro = Pick<Membro<PapelEspaco>, "tipo" | "dono">;
const Contexto = createContext<Map<string, Registro>>(new Map());

/** O dono vem da lista de membros do espaço. Sem ela (servidor antigo), vale o nome: `claude-ana` é de `ana`. */
export function identidadeDe(nome: string, registro?: Registro): Identidade {
  const ia = registro?.tipo ? registro.tipo === "ia" : ehIa(nome);
  const doNome = semPrefixo(nome);
  const dono = ia ? registro?.dono ?? (doNome !== nome ? doNome : null) : null;
  return { ia, dono, cor: `var(--agente-${indiceCor(dono ?? nome)})` };
}

export function ProvedorIdentidade({ ativo, children }: { ativo: boolean; children: ReactNode }) {
  const { data: espacos } = useEspacos(ativo);
  const listas = useQueries({
    queries: (espacos ?? []).map((x) => ({
      queryKey: ["espaco-membros", x.id],
      queryFn: ({ signal }: { signal: AbortSignal }) => api<Membro<PapelEspaco>[]>(`/espacos/${encodeURIComponent(x.id)}/membros`, { sinal: signal }),
      staleTime: 60_000,
    })),
    combine: (rs) => rs.map((r) => r.data),
  });
  const mapa = useMemo(() => new Map(listas.flatMap((l) => l ?? []).map((m) => [m.nome, m])), [listas]);
  return <Contexto.Provider value={mapa}>{children}</Contexto.Provider>;
}

export const useIdentidade = (nome: string): Identidade => identidadeDe(nome, useContext(Contexto).get(nome));

/** Para montar listas: devolve a função em vez de uma identidade só. */
export function useIdentidades(): (nome: string) => Identidade {
  const mapa = useContext(Contexto);
  return (nome) => identidadeDe(nome, mapa.get(nome));
}
