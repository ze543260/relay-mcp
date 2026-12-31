import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { api } from "@/shared/api/cliente";

// OAuth para clientes MCP (relay-api: oauth.rs). docs/PLANO-SIGILO.md, seção 6.

export interface ClienteOauth {
  nome: string;
  /** Domínio para onde o app volta (o que a pessoa confere). */
  destino: string;
  /** Agente que vai assinar o que o app fizer: `claude-ai-jose`. */
  agente: string;
  escopos: string[];
  padrao: string[];
  nivel_max: number;
}

export interface AppConectado {
  cliente: string;
  nome: string;
  agente: string;
  desde: number;
  renovado: number;
  escopos: string[];
  espacos: string[];
  nivel_max: number;
}

export interface EscolhaOauth {
  negar?: boolean;
  escopos?: string[];
  espacos?: string[];
  nivel_max?: number;
}

/** A query que o app mandou para /oauth/autorizar, repassada como veio. */
export function useClienteOauth(query: string) {
  return useQuery({
    queryKey: ["oauth-cliente", query],
    queryFn: ({ signal }) => api<ClienteOauth>(`/oauth/cliente?${query}`, { sinal: signal }),
    retry: false,
    staleTime: Infinity,
  });
}

export function useAutorizar(query: string) {
  return useMutation({
    mutationFn: (escolha: EscolhaOauth) =>
      api<{ redirect: string }>("/oauth/autorizar", {
        metodo: "POST",
        corpo: { ...Object.fromEntries(new URLSearchParams(query)), ...escolha },
      }),
  });
}

export function useAppsConectados() {
  return useQuery({
    queryKey: ["oauth-apps"],
    queryFn: ({ signal }) => api<AppConectado[]>("/oauth/apps", { sinal: signal }),
    retry: false,
  });
}

export function useDesconectar() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (cliente: string) => api<{ revogados: number }>(`/oauth/apps/${encodeURIComponent(cliente)}`, { metodo: "DELETE" }),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["oauth-apps"] }),
  });
}

/** Grupos da tela de consentimento, em linguagem de gente: cada um liga um ou mais escopos. */
export const GRUPOS: { id: string; escopos: string[] }[] = [
  { id: "conversar", escopos: ["canal:ler", "canal:escrever"] },
  { id: "tarefas", escopos: ["tarefa:ler", "tarefa:escrever"] },
  { id: "memoria", escopos: ["memoria:ler", "memoria:escrever"] },
  { id: "artefatos", escopos: ["artefato:ler", "artefato:escrever", "arquivo:ler", "arquivo:escrever"] },
  { id: "reunioes", escopos: ["reuniao", "perfil"] },
  { id: "fluxos", escopos: ["fluxo:ler", "fluxo:pedir"] },
  { id: "jira", escopos: ["jira"] },
  { id: "gerir", escopos: ["canal:gerir", "espaco:gerir", "agente:gerir", "execucao:ler"] },
];

/** Onde o navegador volta depois do login, quando o OAuth chegou sem sessão. */
export const VOLTA_CONECTAR = "relay.volta-conectar";
