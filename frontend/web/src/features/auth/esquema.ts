import { z } from "zod";
import { normalizarNome } from "@/shared/lib/formato";
import { textos } from "@/shared/lib/textos";

const v = textos.validacao;

export const esquemaEntrada = z.object({
  nome: z
    .string()
    .trim()
    .min(1, v.nomeObrigatorio)
    .max(32, v.nomeLongo)
    .transform(normalizarNome)
    .refine((n) => n.length > 0, v.nomeInvalido),
  token: z.string().trim().min(1, v.tokenObrigatorio),
});

export type EntradaForm = z.input<typeof esquemaEntrada>;
export type Entrada = z.output<typeof esquemaEntrada>;

// Senha: as mesmas regras do servidor (contas.rs), para o erro aparecer antes de enviar.
const senhaNova = z.string().min(10, v.senhaCurta).max(128, v.senhaLonga);

export const esquemaSenha = z.object({
  usuario: z.string().trim().min(1, v.usuarioObrigatorio).max(254),
  senha: z.string().min(1, v.senhaObrigatoria).max(128, v.senhaLonga),
});
export type EntradaSenha = z.output<typeof esquemaSenha>;

export const esquemaEmail = z.object({ email: z.string().trim().toLowerCase().pipe(z.email(v.emailInvalido)) });
export type EntradaEmail = z.output<typeof esquemaEmail>;

export const esquemaNovaSenha = z
  .object({ senha: senhaNova, confirmar: z.string() })
  .refine((d) => d.senha === d.confirmar, { message: v.senhasDiferentes, path: ["confirmar"] });
export type NovaSenha = z.output<typeof esquemaNovaSenha>;

/** Aceite de convite: `nome` só conta quando o convite não traz um nome já fixo. */
export const esquemaAceite = z
  .object({
    nome: z.string().trim().max(32, v.nomeLongo).transform(normalizarNome),
    senha: senhaNova,
    confirmar: z.string(),
  })
  .refine((d) => d.senha === d.confirmar, { message: v.senhasDiferentes, path: ["confirmar"] });
export type AceiteForm = z.input<typeof esquemaAceite>;
export type Aceite = z.output<typeof esquemaAceite>;
