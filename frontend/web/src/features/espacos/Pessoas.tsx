import { CheckIcon, CopyIcon, UsersIcon, XIcon } from "lucide-react";
import { useState, type FormEvent } from "react";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { textos } from "@/shared/lib/textos";
import {
  useCancelarConviteEspaco, useConvidarParaEspaco, useConvitesEspaco, useMembrosEspaco, useMudarPapel, useTirarDoEspaco,
  type Espaco, type PapelEspaco,
} from "./api";

const t = textos.espacos;
const PAPEIS: PapelEspaco[] = ["membro", "admin", "convidado"];
const falhou = (e: unknown) => avisar("erro", traduzirErro(e).mensagem);

export function Pessoas({ espaco, eu }: { espaco: Espaco; eu: string }) {
  const admin = espaco.papel === "admin";
  const { data: membros = [] } = useMembrosEspaco(espaco.id);
  const convites = useConvitesEspaco(espaco.id, admin);
  const convidar = useConvidarParaEspaco();
  const cancelar = useCancelarConviteEspaco();
  const mudar = useMudarPapel();
  const tirar = useTirarDoEspaco();
  const [email, setEmail] = useState("");
  const [papel, setPapel] = useState<PapelEspaco>("membro");
  const [erro, setErro] = useState<string | null>(null);
  const [link, setLink] = useState<{ email: string; url: string } | null>(null);
  const [copiado, setCopiado] = useState(false);
  const [tirando, setTirando] = useState<string | null>(null);

  const enviar = (e: FormEvent) => {
    e.preventDefault();
    setErro(null);
    setLink(null);
    convidar.mutate({ email: email.trim(), espaco: espaco.id, papel }, {
      onSuccess: (r) => {
        setEmail("");
        setCopiado(false);
        if (r.link) setLink({ email: r.email, url: r.link });
        else avisar("sucesso", r.ja_tinha_conta ? t.entrouDireto(r.email) : textos.config.convidado(r.email));
      },
      onError: (x) => setErro(traduzirErro(x).mensagem),
    });
  };

  const copiar = async () => {
    if (!link) return;
    try {
      await navigator.clipboard.writeText(link.url);
      setCopiado(true);
    } catch {
      avisar("erro", textos.conversa.naoCopiou);
    }
  };

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2"><UsersIcon className="size-4" /> {t.pessoas}</CardTitle>
        <CardDescription>{t.pessoasDescricao}</CardDescription>
      </CardHeader>
      <CardContent className="grid gap-5">
        {admin && (
          <form onSubmit={enviar} className="grid gap-3" noValidate>
            <div className="grid gap-3 sm:grid-cols-[1fr_auto_auto]">
              <Input type="email" autoComplete="off" aria-label={textos.config.email} placeholder={textos.conta.emailPlaceholder} value={email}
                onChange={(e) => setEmail(e.target.value)} className="h-10" aria-invalid={Boolean(erro)} aria-describedby={erro ? "erro-convite" : undefined} />
              <NativeSelect aria-label={t.papel} value={papel} onChange={(e) => setPapel(e.target.value as PapelEspaco)} className="[&>select]:h-10">
                {PAPEIS.map((p) => <option key={p} value={p}>{t.papeis[p]}</option>)}
              </NativeSelect>
              <Button type="submit" className="h-10" disabled={!email.trim() || convidar.isPending}>{t.convidar}</Button>
            </div>
            <p className="text-xs text-muted-foreground">{t.papeisAjuda[papel]}</p>
            {erro && <p id="erro-convite" role="alert" className="text-sm text-destructive">{erro}</p>}
          </form>
        )}
        {link && (
          <div role="status" className="grid gap-2 rounded-lg border bg-muted p-3 text-sm">
            <p>{t.mandeLink(link.email)}</p>
            <code className="font-mono text-xs break-all select-all">{link.url}</code>
            <Button size="sm" variant="outline" className="justify-self-start" onClick={() => void copiar()}>
              {copiado ? <><CheckIcon /> {t.copiado}</> : <><CopyIcon /> {t.copiarLink}</>}
            </Button>
          </div>
        )}
        {convites.data && convites.data.length > 0 && (
          <section aria-labelledby="pendentes-espaco" className="grid gap-2">
            <h3 id="pendentes-espaco" className="text-sm font-medium">{textos.config.pendentes}</h3>
            <ul className="divide-y rounded-lg border">
              {convites.data.map((c) => (
                <li key={c.id} className="flex min-h-11 items-center gap-2 px-3 text-sm">
                  <span className="min-w-0 flex-1 truncate">{c.email}</span>
                  <Badge variant="outline" className="font-normal">{t.papeis[c.papel ?? "membro"]}</Badge>
                  <Button variant="ghost" size="icon-sm" className="size-10 md:size-8" aria-label={`${textos.config.cancelarConvite}: ${c.email}`}
                    onClick={() => cancelar.mutate(c.id, { onError: falhou })}><XIcon /></Button>
                </li>
              ))}
            </ul>
          </section>
        )}
        <ul className="divide-y rounded-lg border">
          {membros.map((m) => (
            <li key={m.nome} className="flex min-h-12 items-center gap-2 px-3 text-sm">
              <span className="min-w-0 flex-1 truncate font-medium">{m.nome}</span>
              {admin && m.nome !== eu ? (
                <>
                  <NativeSelect aria-label={t.papelDe(m.nome)} value={m.papel} disabled={mudar.isPending}
                    onChange={(e) => mudar.mutate({ espaco: espaco.id, nome: m.nome, papel: e.target.value as PapelEspaco }, { onError: falhou })}>
                    {PAPEIS.map((p) => <option key={p} value={p}>{t.papeis[p]}</option>)}
                  </NativeSelect>
                  <Button variant="ghost" size="icon-sm" className="size-10 md:size-8" aria-label={t.tirar(m.nome)} onClick={() => setTirando(m.nome)}><XIcon /></Button>
                </>
              ) : <Badge variant="outline" className="font-normal">{t.papeis[m.papel]}</Badge>}
            </li>
          ))}
        </ul>
      </CardContent>

      <AlertDialog open={tirando !== null} onOpenChange={(a) => { if (!a) setTirando(null); }}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t.tirarTitulo(tirando ?? "", espaco.nome)}</AlertDialogTitle>
            <AlertDialogDescription>{t.tirarDescricao}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{textos.conversa.cancelar}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" onClick={() => {
              if (tirando) tirar.mutate({ espaco: espaco.id, nome: tirando }, { onError: falhou });
            }}>{t.tirarDoEspaco}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </Card>
  );
}
