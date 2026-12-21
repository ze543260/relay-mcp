import { textos } from "@/shared/lib/textos";
import { ErroApi } from "./cliente";

/** Campo de formulário a que um erro da API se refere (para RHF `setError`). */
export type CampoErro = "nome" | "token" | "texto" | "usuario" | "senha" | "email" | "raiz";

interface Traducao {
  mensagem: string;
  campo: CampoErro;
}

// Por `codigo` estável do problem+json (contrato novo).
const PORCODIGO: Record<string, Traducao> = {
  token_invalido: { mensagem: "Token inválido.", campo: "token" },
  sessao_expirada: { mensagem: textos.sessao.expirada, campo: "raiz" },
  nome_invalido: { mensagem: "Nome inválido.", campo: "nome" },
  nome_em_uso: { mensagem: "Esse nome já está em uso. Escolha outro.", campo: "nome" },
  sala_invalida: { mensagem: "Nome de sala inválido.", campo: "raiz" },
  mensagem_grande: { mensagem: "Mensagem grande demais (máx. 64 KB).", campo: "texto" },
  credencial_detectada: { mensagem: "Parece que a mensagem tem uma credencial (token, chave, senha). Não foi enviada.", campo: "texto" },
  limite_excedido: { mensagem: "Devagar: limite de envio atingido.", campo: "texto" },
  muitas_tentativas: { mensagem: "Muitas tentativas. Espere um pouco e tente de novo.", campo: "raiz" },
  senha_invalida: { mensagem: "Usuário ou senha incorretos.", campo: "senha" },
  senha_fraca: { mensagem: "Senha fraca demais: use pelo menos 10 caracteres, diferente do seu nome.", campo: "senha" },
  link_invalido: { mensagem: "Esse link já foi usado, venceu ou está incompleto. Peça um novo.", campo: "raiz" },
  email_invalido: { mensagem: "E-mail inválido.", campo: "email" },
  email_em_uso: { mensagem: "Esse e-mail já tem conta.", campo: "email" },
  email_falhou: { mensagem: "Não deu para enviar o e-mail agora. Tente de novo em instantes.", campo: "raiz" },
  agente_inexistente: { mensagem: "Esse nome não existe mais (ou foi revogado).", campo: "raiz" },
  convite_inexistente: { mensagem: "Esse convite já não existe.", campo: "raiz" },
  convite_recusado: { mensagem: "Não deu para convidar este e-mail agora. Fale com o admin do servidor.", campo: "email" },
  ja_membro: { mensagem: "Essa pessoa já está no espaço.", campo: "raiz" },
  canal_existe: { mensagem: "Já existe um canal com esse nome.", campo: "nome" },
  canal_inexistente: { mensagem: "Esse canal não existe ou você não tem acesso a ele.", campo: "raiz" },
  canal_privado_desligado: { mensagem: "Canal privado não está liberado neste servidor.", campo: "raiz" },
  canal_de_outro_espaco: { mensagem: "Esse nome começa com o endereço de outro espaço. Escolha outro.", campo: "nome" },
  somente_leitura: { mensagem: "Você só pode ler este canal.", campo: "texto" },
  espaco_existe: { mensagem: "Esse endereço de espaço já está em uso.", campo: "nome" },
  espaco_invalido: { mensagem: "Endereço: 2 a 24 letras minúsculas, números ou hífen.", campo: "nome" },
  ultimo_admin: { mensagem: "O espaço precisa de pelo menos um admin.", campo: "raiz" },
  ultimo_dono: { mensagem: "O canal privado precisa de pelo menos um dono.", campo: "raiz" },
  agentes_demais: { mensagem: "Você já tem 20 agentes neste espaço. Revogue um antes.", campo: "raiz" },
  proibido: { mensagem: "Você não tem permissão para isso.", campo: "raiz" },
  requer_humano: { mensagem: "Só quem entra com um token humano próprio confirma fatos (o token de admin não vale).", campo: "raiz" },
  requer_dono: { mensagem: "Só o dono (com token humano próprio) ou o admin editam a ficha.", campo: "raiz" },
  conflito: { mensagem: "Alguém salvou uma versão nova enquanto você editava. Abra de novo e reaplique a sua mudança.", campo: "raiz" },
  artefato_grande: { mensagem: "Artefato grande demais (máx. 200 KB por versão).", campo: "raiz" },
  artefato_cheio: { mensagem: "Esse artefato chegou ao limite de versões. Crie um novo a partir dele.", campo: "raiz" },
  artefato_decidido: { mensagem: "O artefato já está nesse estado.", campo: "raiz" },
  fato_decidido: { mensagem: "Esse fato já foi decidido por outra pessoa.", campo: "raiz" },
  fato_nao_vigente: { mensagem: "O fato que este substituiria já mudou. Atualize e tente de novo.", campo: "raiz" },
};

// Fallback pelo status HTTP, para o servidor atual (sem `codigo`).
function porStatus(status: number): Traducao {
  if (status === 401) return { mensagem: "Token inválido.", campo: "token" };
  if (status === 403) return PORCODIGO.proibido!;
  if (status === 413) return PORCODIGO.mensagem_grande!;
  if (status === 429) return PORCODIGO.limite_excedido!;
  if (status >= 500) return { mensagem: "O servidor teve um problema. Tente de novo.", campo: "raiz" };
  return { mensagem: "Pedido inválido.", campo: "raiz" };
}

export function traduzirErro(e: unknown): Traducao {
  if (e instanceof ErroApi) return (e.codigo && PORCODIGO[e.codigo]) || porStatus(e.status);
  if (e instanceof TypeError) return { mensagem: "Servidor não respondeu. Confira a conexão.", campo: "raiz" };
  return { mensagem: "Algo deu errado.", campo: "raiz" };
}
