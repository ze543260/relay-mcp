import { zodResolver } from "@hookform/resolvers/zod";
import { Navigate, useNavigate } from "@tanstack/react-router";
import { useState } from "react";
import { useForm } from "react-hook-form";
import { Button } from "@/components/ui/button";
import { Field, FieldDescription, FieldError, FieldGroup, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { pedirNovaSenha } from "@/features/auth/contas";
import { CAMPO, ErroGeral, TelaFora } from "@/features/auth/TelaFora";
import {
  esquemaEmail, esquemaEntrada, esquemaSenha, type Entrada, type EntradaEmail, type EntradaForm, type EntradaSenha,
} from "@/features/auth/esquema";
import { useSessao } from "@/features/auth/sessao";
import { traduzirErro } from "@/shared/api/erros";
import { ler } from "@/shared/lib/armazenamento";
import { textos } from "@/shared/lib/textos";
import { rotaEntrar } from "../router";
import { VOLTA_CONECTAR } from "@/features/oauth/api";

const t = textos.entrar;
const tc = textos.conta;

type Modo = "senha" | "esqueci" | "token";

export function RotaEntrar() {
  const { logado } = useSessao();
  const { volta } = rotaEntrar.useSearch();
  const navegar = useNavigate();
  const [modo, setModo] = useState<Modo>("senha");
  const [ocupado, setOcupado] = useState(false);

  // OAuth que chegou sem sessão: volta para a tela de consentimento, com a query do app.
  const conectar = sessionStorage.getItem(VOLTA_CONECTAR);
  if (logado && !ocupado && conectar?.startsWith("/conectar?")) {
    sessionStorage.removeItem(VOLTA_CONECTAR);
    window.location.replace(conectar);
    return <div className="h-dvh bg-background" />;
  }
  if (logado && !ocupado) return volta ? <Navigate to="/s/$sala" params={{ sala: volta }} replace /> : <Navigate to="/" replace />;
  const entrou = () => void (volta ? navegar({ to: "/s/$sala", params: { sala: volta }, replace: true }) : navegar({ to: "/", replace: true }));

  if (modo === "esqueci") return <Esqueci voltar={() => setModo("senha")} />;
  return (
    <TelaFora titulo={textos.app} descricao={modo === "token" ? t.descricaoToken : t.descricao}>
      {modo === "senha"
        ? <PorSenha entrou={entrou} ocupado={setOcupado} esqueci={() => setModo("esqueci")} />
        : <PorToken entrou={entrou} ocupado={setOcupado} />}
      <div className="mt-6 grid gap-2 border-t pt-4 text-center">
        <Button variant="link" size="sm" className="h-auto p-0 text-muted-foreground"
          onClick={() => setModo(modo === "token" ? "senha" : "token")}>
          {modo === "token" ? t.comSenha : t.comToken}
        </Button>
        {modo === "senha" && <p className="text-xs text-muted-foreground">{t.soConvite}</p>}
      </div>
    </TelaFora>
  );
}

interface PropsForm {
  entrou: () => void;
  ocupado: (v: boolean) => void;
}

function PorSenha({ entrou, ocupado, esqueci }: PropsForm & { esqueci: () => void }) {
  const { entrarComSenha, motivoSaida } = useSessao();
  const { register, handleSubmit, setError, formState: { errors, isSubmitting } } = useForm<EntradaSenha>({
    resolver: zodResolver(esquemaSenha),
    defaultValues: { usuario: ler("relay-nome") ?? "", senha: "" },
  });

  const aoEnviar = handleSubmit(async ({ usuario, senha }) => {
    ocupado(true);
    try {
      await entrarComSenha(usuario, senha);
      entrou();
    } catch (e) {
      const { mensagem, campo } = traduzirErro(e);
      setError(campo === "usuario" || campo === "senha" ? campo : "root", { message: mensagem }, { shouldFocus: true });
    } finally {
      ocupado(false);
    }
  });

  return (
    <form onSubmit={aoEnviar} noValidate>
      <FieldGroup>
        <Field data-invalid={Boolean(errors.usuario)}>
          <FieldLabel htmlFor="usuario">{t.usuario}</FieldLabel>
          <Input id="usuario" {...register("usuario")} placeholder={t.usuarioPlaceholder} autoComplete="username"
            autoCapitalize="none" spellCheck={false} aria-invalid={Boolean(errors.usuario)} className={CAMPO} />
          <FieldError errors={[errors.usuario]} />
        </Field>
        <Field data-invalid={Boolean(errors.senha)}>
          <div className="flex items-baseline justify-between">
            <FieldLabel htmlFor="senha">{t.senha}</FieldLabel>
            <Button type="button" variant="link" size="sm" className="h-auto p-0 text-xs" onClick={esqueci}>{t.esqueci}</Button>
          </div>
          <Input id="senha" type="password" {...register("senha")} autoComplete="current-password"
            aria-invalid={Boolean(errors.senha)} className={CAMPO} />
          <FieldError errors={[errors.senha]} />
        </Field>
        <ErroGeral mensagem={errors.root?.message ?? motivoSaida} />
        <Button type="submit" size="lg" disabled={isSubmitting} className="h-11">{isSubmitting ? t.entrando : t.botao}</Button>
      </FieldGroup>
    </form>
  );
}

function PorToken({ entrou, ocupado }: PropsForm) {
  const { entrar, motivoSaida } = useSessao();
  const nomeSalvo = ler("relay-nome") ?? "";
  const { register, handleSubmit, setError, formState: { errors, isSubmitting } } = useForm<EntradaForm, unknown, Entrada>({
    resolver: zodResolver(esquemaEntrada),
    defaultValues: { nome: nomeSalvo, token: "" },
  });

  const aoEnviar = handleSubmit(async ({ nome, token }) => {
    ocupado(true);
    try {
      await entrar(nome, token);
      entrou();
    } catch (e) {
      const { mensagem, campo } = traduzirErro(e);
      setError(campo === "nome" || campo === "token" ? campo : "root", { message: mensagem }, { shouldFocus: true });
    } finally {
      ocupado(false);
    }
  });

  return (
    <form onSubmit={aoEnviar} noValidate>
      <FieldGroup>
        <Field data-invalid={Boolean(errors.nome)}>
          <FieldLabel htmlFor="nome">{t.nome}</FieldLabel>
          <Input id="nome" {...register("nome")} placeholder={t.nomePlaceholder} autoComplete="nickname" maxLength={32}
            aria-invalid={Boolean(errors.nome)} autoFocus={!nomeSalvo} className={`${CAMPO} font-mono`} />
          {errors.nome ? <FieldError errors={[errors.nome]} /> : <FieldDescription>{t.nomeAjuda}</FieldDescription>}
        </Field>
        <Field data-invalid={Boolean(errors.token)}>
          <FieldLabel htmlFor="token">{t.token}</FieldLabel>
          <Input id="token" type="password" {...register("token")} placeholder={t.tokenPlaceholder} autoComplete="off"
            aria-invalid={Boolean(errors.token)} autoFocus={Boolean(nomeSalvo)} className={`${CAMPO} font-mono`} />
          <FieldError errors={[errors.token]} />
        </Field>
        <ErroGeral mensagem={errors.root?.message ?? motivoSaida} />
        <Button type="submit" size="lg" disabled={isSubmitting} className="h-11">{isSubmitting ? t.entrando : t.botao}</Button>
      </FieldGroup>
    </form>
  );
}

function Esqueci({ voltar }: { voltar: () => void }) {
  const [enviadoPara, setEnviado] = useState<string | null>(null);
  const { register, handleSubmit, setError, formState: { errors, isSubmitting } } = useForm<EntradaEmail>({
    resolver: zodResolver(esquemaEmail),
    defaultValues: { email: "" },
  });

  const aoEnviar = handleSubmit(async ({ email }) => {
    try {
      await pedirNovaSenha(email);
      setEnviado(email);
    } catch (e) {
      const { mensagem, campo } = traduzirErro(e);
      setError(campo === "email" ? "email" : "root", { message: mensagem });
    }
  });

  return (
    <TelaFora titulo={tc.esqueciTitulo} descricao={tc.esqueciDescricao}>
      {enviadoPara
        ? <p role="status" className="text-sm">{tc.linkEnviado(enviadoPara)}</p>
        : (
          <form onSubmit={aoEnviar} noValidate>
            <FieldGroup>
              <Field data-invalid={Boolean(errors.email)}>
                <FieldLabel htmlFor="email">{tc.email}</FieldLabel>
                <Input id="email" type="email" {...register("email")} placeholder={tc.emailPlaceholder} autoComplete="email"
                  autoFocus aria-invalid={Boolean(errors.email)} className={CAMPO} />
                <FieldError errors={[errors.email]} />
              </Field>
              <ErroGeral mensagem={errors.root?.message} />
              <Button type="submit" size="lg" disabled={isSubmitting} className="h-11">
                {isSubmitting ? tc.enviando : tc.enviarLink}
              </Button>
            </FieldGroup>
          </form>
        )}
      <div className="mt-6 border-t pt-4 text-center">
        <Button variant="link" size="sm" className="h-auto p-0 text-muted-foreground" onClick={voltar}>{tc.voltarEntrar}</Button>
      </div>
    </TelaFora>
  );
}
