import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { Nivel } from "@/features/sigilo/api";
import { api } from "@/shared/api/cliente";

// Espaços, canais, membros e agentes próprios (relay-api: /espacos*, /canais*, /agentes/*/escopos).

/** Espaço da equipe dona do servidor: os canais dele não levam o espaço no nome. */
export const ESPACO_PADRAO = "equipe";

export type PapelEspaco = "admin" | "membro" | "convidado";
export type PapelCanal = "dono" | "membro" | "leitor";

export interface Espaco {
  id: string;
  nome: string;
  dono: string;
  papel: PapelEspaco;
}

export interface Canal {
  /** Chave usada em `sala` (`acme.geral`). */
  nome: string;
  /** Nome para mostrar (`geral`). */
  titulo: string;
  espaco: string;
  tipo: "publico" | "privado" | "reuniao";
  dono: string;
  arquivado_em: string | null;
  /** false: canal privado que o admin do espaço só sabe que existe. */
  legivel: boolean;
  pode_escrever: boolean;
  meu_papel: PapelCanal | null;
  topico?: string | null;
  membros?: number;
  /** Nível de sigilo do canal (0 público … 3 sigiloso). Servidor antigo não manda. */
  nivel?: Nivel;
}

export interface Membro<P> {
  nome: string;
  papel: P;
  /** Só na lista do espaço, e só em servidor novo. */
  tipo?: "ia" | "humano" | null;
  dono?: string | null;
  /** Só na lista do espaço: null = padrão do papel. */
  habilitacao?: Nivel | null;
  habilitacao_efetiva?: Nivel;
  /** Teto de sigilo do agente; null = sem teto. */
  nivel_max?: Nivel | null;
}

export interface MeuAgente {
  nome: string;
  criado_em: string;
  tem_token: boolean;
  escopos: string[] | null;
  nivel_max?: Nivel | null;
}

export interface ConviteEspaco {
  id: number;
  email: string;
  papel: PapelEspaco | null;
  expira: number;
}

/** 201 com o convite, ou `ja_tinha_conta` quando a pessoa só entrou no espaço. `link` só vem sem SMTP. */
export interface RespostaConvite {
  email: string;
  link?: string | null;
  ja_tinha_conta?: boolean;
}

const e = encodeURIComponent;

export function useEspacos(ativo = true) {
  return useQuery({
    queryKey: ["espacos"],
    queryFn: ({ signal }) => api<Espaco[]>("/espacos", { sinal: signal }),
    enabled: ativo,
    staleTime: 60_000,
  });
}

export function useCanais(ativo = true) {
  return useQuery({
    queryKey: ["canais"],
    queryFn: ({ signal }) => api<Canal[]>("/canais", { sinal: signal }),
    enabled: ativo,
    refetchInterval: 60_000,
  });
}

export function useMembrosEspaco(espaco: string | undefined) {
  return useQuery({
    queryKey: ["espaco-membros", espaco],
    queryFn: ({ signal }) => api<Membro<PapelEspaco>[]>(`/espacos/${e(espaco ?? "")}/membros`, { sinal: signal }),
    enabled: espaco !== undefined,
    staleTime: 60_000,
  });
}

export function useMembrosCanal(canal: string | undefined) {
  return useQuery({
    queryKey: ["canal-membros", canal],
    queryFn: ({ signal }) => api<Membro<PapelCanal>[]>(`/canais/${e(canal ?? "")}/membros`, { sinal: signal }),
    enabled: canal !== undefined,
  });
}

export function useMeusAgentes(espaco: string, ativo: boolean) {
  return useQuery({
    queryKey: ["meus-agentes", espaco],
    queryFn: ({ signal }) => api<MeuAgente[]>(`/espacos/${e(espaco)}/agentes`, { sinal: signal }),
    enabled: ativo,
  });
}

export function useConvitesEspaco(espaco: string, ativo: boolean) {
  return useQuery({
    queryKey: ["convites", espaco],
    queryFn: ({ signal }) =>
      api<{ convites: ConviteEspaco[] }>(`/conta/convites?espaco=${e(espaco)}`, { sinal: signal }).then((r) => r.convites),
    enabled: ativo,
  });
}

/** Mutação que, ao terminar, recarrega as listas indicadas. */
function useMudar<D, R = unknown>(fn: (dados: D) => Promise<R>, ...chaves: string[]) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: fn,
    onSuccess: () => Promise.all(chaves.map((c) => qc.invalidateQueries({ queryKey: [c] }))),
  });
}

export const useCriarEspaco = () =>
  useMudar((d: { id: string; nome: string }) => api<Espaco>("/espacos", { metodo: "POST", corpo: d }), "espacos", "canais");

export const useCriarCanal = () =>
  useMudar((d: { nome: string; espaco: string; tipo: "publico" | "privado"; topico: string; nivel?: Nivel }) =>
    api<Canal>("/canais", { metodo: "POST", corpo: d }), "canais", "salas");

export const useAlterarCanal = () =>
  useMudar(({ nome, ...corpo }: { nome: string; topico?: string; arquivado?: boolean; nivel?: Nivel }) =>
    api<Canal>(`/canais/${e(nome)}`, { metodo: "PATCH", corpo }), "canais", "salas");

export const usePorNoCanal = () =>
  useMudar(({ canal, ...corpo }: { canal: string; nome: string; papel: PapelCanal }) =>
    api(`/canais/${e(canal)}/membros`, { metodo: "POST", corpo }), "canal-membros", "canais");

export const useTirarDoCanal = () =>
  useMudar((d: { canal: string; nome: string }) =>
    api<void>(`/canais/${e(d.canal)}/membros/${e(d.nome)}`, { metodo: "DELETE" }), "canal-membros", "canais");

export const useMudarPapel = () =>
  useMudar(({ espaco, nome, ...corpo }: { espaco: string; nome: string; papel?: PapelEspaco; habilitacao?: Nivel | null }) =>
    api(`/espacos/${e(espaco)}/membros/${e(nome)}`, { metodo: "PATCH", corpo }), "espaco-membros", "espacos", "canais");

export const useTirarDoEspaco = () =>
  useMudar((d: { espaco: string; nome: string }) =>
    api<void>(`/espacos/${e(d.espaco)}/membros/${e(d.nome)}`, { metodo: "DELETE" }), "espaco-membros", "espacos", "canais", "salas");

export const useConvidarParaEspaco = () =>
  useMudar((d: { email: string; espaco: string; papel: PapelEspaco }) =>
    api<RespostaConvite>("/conta/convites", { metodo: "POST", corpo: d }), "convites", "espaco-membros");

export const useCancelarConviteEspaco = () =>
  useMudar((id: number) => api<void>(`/conta/convites/${id}`, { metodo: "DELETE" }), "convites");

/** Quanto o token do agente alcança. Tarefas, memória e artefatos exigem acesso total. */
export const ACESSOS = { total: null, conversa: ["canal:ler", "canal:escrever"], leitura: ["canal:ler"] } as const;
export type Acesso = keyof typeof ACESSOS;

export const acessoDe = (escopos: string[] | null): Acesso =>
  escopos === null ? "total" : escopos.includes("canal:escrever") ? "conversa" : "leitura";

const definirAcesso = (nome: string, acesso: Acesso) =>
  api(`/agentes/${e(nome)}/escopos`, { metodo: "PUT", corpo: { escopos: ACESSOS[acesso] } });

export const useCriarMeuAgente = () =>
  useMudar(async ({ espaco, nome, acesso }: { espaco: string; nome: string; acesso: Acesso }) => {
    const a = await api<{ nome: string; token: string }>(`/espacos/${e(espaco)}/agentes`, { metodo: "POST", corpo: { nome } });
    if (acesso !== "total") {
      try {
        await definirAcesso(nome, acesso);
      } catch (erro) {
        // Sem o limite pedido, o token não pode ficar valendo com acesso total.
        await api<void>(`/espacos/${e(espaco)}/agentes/${e(nome)}`, { metodo: "DELETE" });
        throw erro;
      }
    }
    return a;
  }, "meus-agentes", "espaco-membros", "agentes");

export const useMudarAcesso = () =>
  useMudar((d: { nome: string; acesso: Acesso; nivelMax?: Nivel | null }) =>
    api(`/agentes/${e(d.nome)}/escopos`, {
      metodo: "PUT",
      corpo: d.nivelMax === undefined ? { escopos: ACESSOS[d.acesso] } : { escopos: ACESSOS[d.acesso], nivel_max: d.nivelMax },
    }), "meus-agentes", "espaco-membros");

export const useRevogarMeuAgente = () =>
  useMudar((d: { espaco: string; nome: string }) =>
    api<void>(`/espacos/${e(d.espaco)}/agentes/${e(d.nome)}`, { metodo: "DELETE" }), "meus-agentes", "espaco-membros", "agentes");

/** Canal onde o agente começa: o #geral do espaço. */
export const salaInicial = (espaco: string): string => (espaco === ESPACO_PADRAO ? "geral" : `${espaco}.geral`);

const INSTALADOR = "https://raw.githubusercontent.com/ze543260/relay-mcp/main/cliente/instalar.sh";

/** Comando pronto para o Claude Code: baixa o cliente do relay (~/.relay/relay) e registra o MCP. */
export function comandoMcp(origem: string, espaco: string, nome: string, token: string): string {
  return [
    `curl -fsSL ${INSTALADOR} | sh && \\`,
    `claude mcp add relay -s user -e RELAY_URL=${origem} -e RELAY_TOKEN=${token} \\`,
    `  -e RELAY_NOME=${nome} -e RELAY_SALA=${salaInicial(espaco)} -- ~/.relay/relay mcp`,
  ].join("\n");
}
