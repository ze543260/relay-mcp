import { zodResolver } from "@hookform/resolvers/zod";
import { Link, useNavigate } from "@tanstack/react-router";
import { useEffect, useState } from "react";
import { useForm, type FieldError, type UseFormRegisterReturn } from "react-hook-form";
import { Button } from "@/components/ui/button";
import { Field, FieldDescription, FieldError as ErroCampo, FieldGroup, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { Skeleton } from "@/components/ui/skeleton";
import { aceitarConvite, tokenDoLink, useLimparLink, redefinirSenha, verConvite } from "@/features/auth/contas";
import { esquemaAceite, esquemaNovaSenha, type Aceite, type AceiteForm, type NovaSenha } from "@/features/auth/esquema";
import { useSessao } from "@/features/auth/sessao";
import { CAMPO, ErroGeral, TelaFora } from "@/features/auth/TelaFora";
import { ehAbort, ErroApi } from "@/shared/api/cliente";
import { traduzirErro } from "@/shared/api/erros";
import { ler } from "@/shared/lib/armazenamento";
import { textos } from "@/shared/lib/textos";

const tc = textos.conta;

const linkVencido = (e: unknown) => e instanceof ErroApi && e.codigo === "link_invalido";

function useIrParaSala() {
  const navegar = useNavigate();
  return () => void navegar({ to: "/s/$sala", params: { sala: ler("relay-sala") ?? "geral" }, replace: true });
}

function LinkSemValidade({ mensagem }: { mensagem?: string }) {
  return (
    <TelaFora titulo={tc.linkInvalidoTitulo} descricao={mensagem ?? tc.linkInvalido}>
      <Button variant="outline" className="h-11 w-full" render={<Link to="/entrar" search={{}} />}>{tc.voltarEntrar}</Button>
    </TelaFora>
  );
}

/** Campos de senha nova + repetição (as duas telas). */
function CamposSenha({ senha, confirmar, erros }: {
  senha: UseFormRegisterReturn;
  confirmar: UseFormRegisterReturn;
  erros: { senha?: FieldError; confirmar?: FieldError };
}) {
  return (
    <>
      <Field data-invalid={Boolean(erros.senha)}>
        <FieldLabel htmlFor="senha-nova">{tc.senhaNova}</FieldLabel>
        <Input id="senha-nova" type="password" {...senha} autoComplete="new-password"
          aria-invalid={Boolean(erros.senha)} className={CAMPO} />
        {erros.senha ? <ErroCampo errors={[erros.senha]} /> : <FieldDescription>{tc.senhaAjuda}</FieldDescription>}
      </Field>
      <Field data-invalid={Boolean(erros.confirmar)}>
        <FieldLabel htmlFor="senha-confirmar">{tc.confirmar}</FieldLabel>
        <Input id="senha-confirmar" type="password" {...confirmar} autoComplete="new-password"
          aria-invalid={Boolean(erros.confirmar)} className={CAMPO} />
        <ErroCampo errors={[erros.confirmar]} />
      </Field>
    </>
  );
}

type EstadoConvite =
  | { fase: "carregando" }
  | { fase: "invalido"; mensagem?: string }
  | { fase: "pronto"; email: string; nome: string | null };

export function RotaConvite() {
  const [token] = useState(tokenDoLink);
  useLimparLink();
  const [convite, setConvite] = useState<EstadoConvite>(() => (token ? { fase: "carregando" } : { fase: "invalido" }));
  const { logou } = useSessao();
  const irParaSala = useIrParaSala();
  const { register, handleSubmit, setError, formState: { errors, isSubmitting } } = useForm<AceiteForm, unknown, Aceite>({
    resolver: zodResolver(esquemaAceite),
    defaultValues: { nome: "", senha: "", confirmar: "" },
  });

  useEffect(() => {
    if (!token) return;
    const c = new AbortController();
    verConvite(token, c.signal)
      .then((r) => setConvite({ fase: "pronto", ...r }))
      .catch((e: unknown) => { if (!ehAbort(e)) setConvite({ fase: "invalido", mensagem: traduzirErro(e).mensagem }); });
    return () => c.abort();
  }, [token]);

  if (convite.fase === "invalido") return <LinkSemValidade mensagem={convite.mensagem} />;
  if (convite.fase === "carregando") {
    return (
      <TelaFora titulo={tc.conviteTitulo} descricao={tc.conviteCarregando}>
        <div className="grid gap-3" aria-busy="true"><Skeleton className="h-10" /><Skeleton className="h-10" /><Skeleton className="h-11" /></div>
      </TelaFora>
    );
  }

  const fixo = convite.nome;
  const aoEnviar = handleSubmit(async ({ nome, senha }) => {
    if (!fixo && !nome) {
      setError("nome", { message: textos.validacao.nomeObrigatorio }, { shouldFocus: true });
      return;
    }
    try {
      logou(await aceitarConvite(token, fixo ?? nome, senha));
      irParaSala();
    } catch (e) {
      if (linkVencido(e)) return setConvite({ fase: "invalido" });
      const { mensagem, campo } = traduzirErro(e);
      setError(campo === "nome" || campo === "senha" ? campo : "root", { message: mensagem }, { shouldFocus: true });
    }
  });

  return (
    <TelaFora titulo={tc.conviteTitulo}
      descricao={fixo ? tc.conviteVinculo(fixo, convite.email) : tc.conviteDescricao(convite.email)}>
      <form onSubmit={aoEnviar} noValidate>
        {/* O gerenciador de senhas guarda a conta pelo e-mail. */}
        <input type="email" name="email" value={convite.email} autoComplete="username" readOnly hidden />
        <FieldGroup>
          {!fixo && (
            <Field data-invalid={Boolean(errors.nome)}>
              <FieldLabel htmlFor="nome">{tc.nome}</FieldLabel>
              <Input id="nome" {...register("nome")} autoComplete="nickname" maxLength={32} autoFocus autoCapitalize="none"
                spellCheck={false} aria-invalid={Boolean(errors.nome)} className={`${CAMPO} font-mono`} />
              {errors.nome ? <ErroCampo errors={[errors.nome]} /> : <FieldDescription>{tc.nomeAjuda}</FieldDescription>}
            </Field>
          )}
          <CamposSenha senha={register("senha")} confirmar={register("confirmar")} erros={errors} />
          <ErroGeral mensagem={errors.root?.message} />
          <Button type="submit" size="lg" disabled={isSubmitting} className="h-11">{isSubmitting ? tc.criando : tc.criarConta}</Button>
        </FieldGroup>
      </form>
    </TelaFora>
  );
}

export function RotaRedefinir() {
  const [token] = useState(tokenDoLink);
  useLimparLink();
  const [invalido, setInvalido] = useState(!token);
  const { logou } = useSessao();
  const irParaSala = useIrParaSala();
  const { register, handleSubmit, setError, formState: { errors, isSubmitting } } = useForm<NovaSenha>({
    resolver: zodResolver(esquemaNovaSenha),
    defaultValues: { senha: "", confirmar: "" },
  });

  if (invalido) return <LinkSemValidade />;

  const aoEnviar = handleSubmit(async ({ senha }) => {
    try {
      logou(await redefinirSenha(token, senha));
      irParaSala();
    } catch (e) {
      if (linkVencido(e)) return setInvalido(true);
      const { mensagem, campo } = traduzirErro(e);
      setError(campo === "senha" ? "senha" : "root", { message: mensagem }, { shouldFocus: true });
    }
  });

  return (
    <TelaFora titulo={tc.redefinirTitulo} descricao={tc.redefinirDescricao}>
      <form onSubmit={aoEnviar} noValidate>
        <FieldGroup>
          <CamposSenha senha={register("senha")} confirmar={register("confirmar")} erros={errors} />
          <ErroGeral mensagem={errors.root?.message} />
          <Button type="submit" size="lg" disabled={isSubmitting} className="h-11">{isSubmitting ? tc.salvando : tc.salvarSenha}</Button>
        </FieldGroup>
      </form>
    </TelaFora>
  );
}
