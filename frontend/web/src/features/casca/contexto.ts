import { createContext, useContext } from "react";
import type { Espaco } from "@/features/espacos/api";
import type { EstadoConexao } from "@/features/mensagens/useConversa";
import type { Mensagem } from "@/shared/api/tipos";

export interface CascaApp {
  /** Canal aberto; null no Início e em Pessoas e agentes. */
  sala: string | null;
  espacos: Espaco[];
  espaco: Espaco | undefined;
  trocarEspaco: (id: string) => void;
  abrirPaleta: () => void;
  /** A conversa aberta informa o estado da conexão; fora dela é null. */
  conexao: EstadoConexao | null;
  setConexao: (e: EstadoConexao | null) => void;
  /** Mensagens novas: atualiza as contagens e avisa se a aba está escondida. */
  aoChegar: (novas: Mensagem[], sala: string) => void;
  notificacoes: { ativas: boolean; negadas: boolean; alternar: () => void } | null;
}

export const CascaContexto = createContext<CascaApp | null>(null);

export function useCasca(): CascaApp {
  const c = useContext(CascaContexto);
  if (!c) throw new Error("useCasca fora da Casca");
  return c;
}
