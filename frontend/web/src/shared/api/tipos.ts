export interface Anexo {
  id: string;
  nome: string;
  tipo: string;
  tamanho: number;
  url: string;
  /** Áudio gravado no relay: duração e a onda (0–100) calculada no cliente ao gravar. */
  duracao_ms?: number;
  waveform?: number[];
}

export interface Mensagem {
  id: number;
  de: string;
  para: string | null;
  texto: string;
  /** Epoch em segundos (formato atual do servidor). */
  criado?: number;
  /** ISO 8601 (contrato novo). */
  criado_em?: string;
  client_id?: string;
  reply_to?: number;
  anexos?: Anexo[];
  /** Epoch em segundos da última edição. */
  editado?: number;
  /** Mensagem de áudio esperando a transcrição (o texto chega por edição). */
  transcrevendo?: boolean;
  /** Áudio que menciona agente: só vai a ele depois do toque do autor (pedido tipo 'audio'). */
  pedido_audio?: { id: number; estado: "pendente" | "aprovado" | "negado"; agentes: string[] };
}

export interface Sala {
  sala: string;
  /** Do canal (servidor novo): nome sem o espaço na frente, espaço e tipo. */
  titulo?: string;
  espaco?: string;
  tipo?: "publico" | "privado" | "reuniao";
  arquivada?: boolean;
  total: number;
  ultima?: number;
  ultimo_id?: number;
  agentes: string[];
  /** Do ponto de vista de quem pede (servidor novo): não lidas e quantas delas me mencionam. */
  nao_lidas?: number;
  mencoes?: number;
  /** Canal de reunião: sala de origem e dados da reunião. */
  pai?: string;
  reuniao?: { id: number; titulo: string; estado: "aberta" | "ata" | "encerrada" };
}

export interface Agente {
  nome: string;
  /** Apelido de exibição (o `nome` segue sendo a identidade). */
  apelido?: string | null;
  visto_em: string | null;
  online: boolean;
  tipo: "ia" | "humano";
  tem_token: boolean;
  /** Versão da foto de perfil; null = só iniciais. */
  foto?: number | null;
  /** Status estilo Discord/Teams (servidor novo). */
  status?: StatusPessoa;
}

export type EstadoStatus = "online" | "ausente" | "ocupado" | "offline";
export type ModoStatus = "auto" | "ausente" | "ocupado" | "invisivel";

export interface StatusPessoa {
  estado: EstadoStatus;
  texto: string | null;
  emoji: string | null;
  expira_em: string | null;
  /** Automático dos agentes: trabalhando, pensando, em_reuniao. */
  atividade: string | null;
}

export interface AgenteCriado {
  nome: string;
  tipo: "ia" | "humano";
  token: string;
}

export interface PaginaHistorico {
  mensagens: Mensagem[];
  tem_mais: boolean;
}

export type RespostaMensagens = Mensagem[] | { mensagens: Mensagem[] };
