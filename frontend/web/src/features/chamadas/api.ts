import { useQuery } from "@tanstack/react-query";
import { api, ErroApi } from "@/shared/api/cliente";

// Sem LiveKit configurado no servidor, /chamadas responde 404 "rota" e a UI some.

export interface ParticipanteChamada {
  nome: string;
  /** Segundos desde a época. */
  desde: number;
  microfone_aberto: boolean;
  compartilhando_tela: boolean;
}

export interface Chamada {
  sala: string;
  ativa: boolean;
  participantes: ParticipanteChamada[];
  /** Para onde o áudio vai se alguém ligar a transcrição (ex.: "Google Colab"); ausente se não sai do servidor. */
  transcricao_externa?: string;
}

export interface Entrada {
  /** Absoluta (wss://…) ou relativa ao relay (/lk). */
  url: string;
  token: string;
  sala: string;
  identidade: string;
  nome_exibicao: string;
}

const caminho = (sala: string) => `/chamadas/${encodeURIComponent(sala)}`;

export const semServicoDeChamadas = (e: unknown): boolean => e instanceof ErroApi && e.status === 404 && e.codigo === "rota";

export function useChamada(sala: string, ativo = true) {
  return useQuery({
    queryKey: ["chamada", sala],
    enabled: ativo,
    queryFn: ({ signal }) => api<Chamada>(caminho(sala), { sinal: signal }),
    // Quem está na chamada muda devagar; o aviso de início chega pela conversa (SSE).
    refetchInterval: (q) => (semServicoDeChamadas(q.state.error) ? false : 10_000),
    staleTime: 5_000,
    retry: (n, e) => !semServicoDeChamadas(e) && n < 2,
  });
}

export const pedirEntrada = (sala: string) => api<Entrada>(`${caminho(sala)}/entrar`, { metodo: "POST", corpo: {} });

/** Liga/desliga a transcrição da chamada (só quem está nela). A faixa muda para todos pelos metadados da sala. */
export const alternarTranscricao = (sala: string, ligar: boolean) =>
  api<void>(`${caminho(sala)}/transcricao`, { metodo: "POST", corpo: { ligar } });

/** Chama (ou dispensa) um agente para acompanhar a chamada pela transcrição ao vivo. Liga a transcrição se preciso. */
export const acompanharChamada = (sala: string, agente: string, ligar: boolean) =>
  api<void>(`${caminho(sala)}/acompanhar`, { metodo: "POST", corpo: { agente, ligar } });

/** URL do LiveKit para o cliente: relativa vira ws(s):// no mesmo host do relay. */
export function urlLiveKit(url: string, local: Pick<Location, "protocol" | "host"> = window.location): string {
  if (/^wss?:\/\//.test(url)) return url;
  return `${local.protocol === "https:" ? "wss:" : "ws:"}//${local.host}${url.startsWith("/") ? url : `/${url}`}`;
}
