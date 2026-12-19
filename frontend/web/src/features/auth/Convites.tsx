import { zodResolver } from "@hookform/resolvers/zod";
import { MailIcon, XIcon } from "lucide-react";
import { useForm } from "react-hook-form";
import { z } from "zod";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Checkbox } from "@/components/ui/checkbox";
import { Field, FieldError, FieldGroup, FieldLabel } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { textos } from "@/shared/lib/textos";
import { useCancelarConvite, useConvidar, useConvites } from "./contas";

const t = textos.config;

const esquema = z.object({
  email: z.string().trim().toLowerCase().pipe(z.email(textos.validacao.emailInvalido)),
  /** "" = pessoa nova; senão, o nome que ganha senha. */
  nome: z.string(),
  admin: z.boolean(),
});
type Form = z.output<typeof esquema>;

const dataCurta = (seg: number) =>
  new Date(seg * 1000).toLocaleDateString("pt-BR", { day: "2-digit", month: "short" });

/** Convidar por e-mail e ver os convites pendentes. `semSenha`: humanos que ainda entram só por token. */
export function Convites({ semSenha }: { semSenha: string[] }) {
  const convites = useConvites(true);
  const convidar = useConvidar();
  const cancelar = useCancelarConvite();
  const { register, handleSubmit, setError, reset, watch, setValue, formState: { errors, isSubmitting } } = useForm<Form>({
    resolver: zodResolver(esquema),
    defaultValues: { email: "", nome: "", admin: false },
  });
  const admin = watch("admin");

  const aoEnviar = handleSubmit(async ({ email, nome, admin }) => {
    try {
      await convidar.mutateAsync({ email, nome: nome || null, admin });
      avisar("sucesso", t.convidado(email));
      reset();
    } catch (e) {
      const { mensagem, campo } = traduzirErro(e);
      setError(campo === "email" ? "email" : "root", { message: mensagem });
    }
  });

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2"><MailIcon className="size-4" /> {t.convidarTitulo}</CardTitle>
        <CardDescription>{t.convidarDescricao}</CardDescription>
      </CardHeader>
      <CardContent className="grid gap-6">
        <form onSubmit={aoEnviar} noValidate>
          <FieldGroup className="gap-4">
            <div className="grid gap-4 sm:grid-cols-2">
              <Field data-invalid={Boolean(errors.email)}>
                <FieldLabel htmlFor="convite-email">{t.email}</FieldLabel>
                <Input id="convite-email" type="email" autoComplete="off" {...register("email")} placeholder={textos.conta.emailPlaceholder}
                  className="h-10" aria-invalid={Boolean(errors.email)} />
                <FieldError errors={[errors.email]} />
              </Field>
              <Field>
                <FieldLabel htmlFor="convite-nome">{t.paraQuem}</FieldLabel>
                <NativeSelect id="convite-nome" {...register("nome")} className="[&>select]:h-10">
                  <option value="">{t.contaNova}</option>
                  {semSenha.map((n) => <option key={n} value={n}>{t.darSenhaA(n)}</option>)}
                </NativeSelect>
              </Field>
            </div>
            <div className="flex flex-wrap items-center justify-between gap-3">
              <label className="flex items-center gap-2 text-sm">
                <Checkbox checked={admin} onCheckedChange={(v) => setValue("admin", v)} />
                {t.convidarAdmin}
              </label>
              <Button type="submit" disabled={isSubmitting} className="h-10">{isSubmitting ? t.convidando : t.convidar}</Button>
            </div>
            {errors.root && <p role="alert" className="text-sm text-destructive">{errors.root.message}</p>}
          </FieldGroup>
        </form>

        {convites.isError && <p className="text-sm text-muted-foreground">{t.convitesErro}</p>}
        {convites.data && convites.data.length > 0 && (
          <section aria-labelledby="convites-pendentes" className="grid gap-2">
            <h3 id="convites-pendentes" className="text-sm font-medium">{t.pendentes}</h3>
            <ul className="divide-y rounded-lg border">
              {convites.data.map((c) => (
                <li key={c.id} className="flex items-center gap-3 px-3 py-2 text-sm">
                  <span className="min-w-0 flex-1 truncate">{c.email}</span>
                  {c.nome && <Badge variant="outline" className="font-mono font-normal">{c.nome}</Badge>}
                  {c.admin && <Badge variant="secondary">admin</Badge>}
                  <span className="hidden text-xs text-muted-foreground sm:inline">{t.venceEm(dataCurta(c.expira))}</span>
                  <Button variant="ghost" size="icon-sm" aria-label={`${t.cancelarConvite}: ${c.email}`}
                    onClick={() => cancelar.mutate(c.id, { onError: (e) => avisar("erro", traduzirErro(e).mensagem) })}>
                    <XIcon />
                  </Button>
                </li>
              ))}
            </ul>
          </section>
        )}
      </CardContent>
    </Card>
  );
}
