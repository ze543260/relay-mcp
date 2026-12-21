import { BotIcon, CheckIcon, CopyIcon } from "lucide-react";
import { useState, type FormEvent } from "react";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { normalizarNome } from "@/shared/lib/formato";
import { textos } from "@/shared/lib/textos";
import {
  ACESSOS, acessoDe, comandoMcp, useCriarMeuAgente, useMeusAgentes, useMudarAcesso, useRevogarMeuAgente, type Acesso, type Espaco,
} from "./api";

const t = textos.espacos;
const OPCOES = Object.keys(ACESSOS) as Acesso[];
const falhou = (e: unknown) => avisar("erro", traduzirErro(e).mensagem);

/** Cada pessoa liga o próprio Claude: cria o token, copia o comando e revoga quando quiser. */
export function MeusAgentes({ espaco, eu }: { espaco: Espaco; eu: string }) {
  const { data: agentes = [] } = useMeusAgentes(espaco.id, true);
  const criar = useCriarMeuAgente();
  const mudar = useMudarAcesso();
  const revogar = useRevogarMeuAgente();
  const [nome, setNome] = useState("");
  const [acesso, setAcesso] = useState<Acesso>("total");
  const [erro, setErro] = useState<string | null>(null);
  const [criado, setCriado] = useState<{ nome: string; token: string } | null>(null);
  const [copiado, setCopiado] = useState(false);
  const [revogando, setRevogando] = useState<string | null>(null);
  const comando = criado ? comandoMcp(window.location.origin, espaco.id, criado.nome, criado.token) : "";

  const enviar = (e: FormEvent) => {
    e.preventDefault();
    const limpo = normalizarNome(nome);
    if (!limpo) return setErro(textos.validacao.nomeObrigatorio);
    setErro(null);
    criar.mutate({ espaco: espaco.id, nome: limpo, acesso }, {
      onSuccess: (a) => { setCriado(a); setCopiado(false); setNome(""); },
      onError: (x) => setErro(traduzirErro(x).mensagem),
    });
  };

  const copiar = async () => {
    try {
      await navigator.clipboard.writeText(comando);
      setCopiado(true);
    } catch {
      avisar("erro", textos.conversa.naoCopiou);
    }
  };

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2"><BotIcon className="size-4" /> {t.agentes}</CardTitle>
        <CardDescription>{t.agentesDescricao}</CardDescription>
      </CardHeader>
      <CardContent className="grid gap-5">
        <form onSubmit={enviar} className="grid gap-3" noValidate>
          <div className="grid gap-3 sm:grid-cols-[1fr_auto_auto]">
            <Input aria-label={t.nomeAgente} placeholder={`claude-${eu}`} value={nome} onChange={(e) => setNome(e.target.value)}
              className="h-10 font-mono" aria-invalid={Boolean(erro)} aria-describedby={erro ? "erro-agente" : undefined} />
            <NativeSelect aria-label={t.acesso} value={acesso} onChange={(e) => setAcesso(e.target.value as Acesso)} className="[&>select]:h-10">
              {OPCOES.map((a) => <option key={a} value={a}>{t.acessos[a]}</option>)}
            </NativeSelect>
            <Button type="submit" className="h-10" disabled={criar.isPending}>{t.conectar}</Button>
          </div>
          <p className="text-xs text-muted-foreground">{t.acessosAjuda[acesso]}</p>
          {erro && <p id="erro-agente" role="alert" className="text-sm text-destructive">{erro}</p>}
        </form>
        {agentes.length > 0 && (
          <ul className="divide-y rounded-lg border">
            {agentes.map((a) => (
              <li key={a.nome} className="flex min-h-12 items-center gap-2 px-3 text-sm">
                <span className="min-w-0 flex-1 truncate font-medium">{a.nome}</span>
                <NativeSelect aria-label={t.acessoDe(a.nome)} value={acessoDe(a.escopos)} disabled={mudar.isPending}
                  onChange={(e) => mudar.mutate({ nome: a.nome, acesso: e.target.value as Acesso }, { onError: falhou })}>
                  {OPCOES.map((x) => <option key={x} value={x}>{t.acessos[x]}</option>)}
                </NativeSelect>
                <Button variant="ghost" size="sm" className="text-destructive" onClick={() => setRevogando(a.nome)}>{textos.config.revogar}</Button>
              </li>
            ))}
          </ul>
        )}
      </CardContent>

      <Dialog open={criado !== null} onOpenChange={(a) => { if (!a) setCriado(null); }}>
        <DialogContent className="sm:max-w-xl">
          <DialogHeader>
            <DialogTitle>{t.conectarTitulo(criado?.nome ?? "")}</DialogTitle>
            <DialogDescription>{t.conectarDescricao}</DialogDescription>
          </DialogHeader>
          <pre className="max-h-64 overflow-auto rounded-lg border bg-muted p-3 font-mono text-xs whitespace-pre-wrap break-all select-all">{comando}</pre>
          <DialogFooter>
            <Button onClick={() => void copiar()}>{copiado ? <><CheckIcon /> {t.copiado}</> : <><CopyIcon /> {t.copiarComando}</>}</Button>
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <AlertDialog open={revogando !== null} onOpenChange={(a) => { if (!a) setRevogando(null); }}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{textos.config.revogarTitulo(revogando ?? "")}</AlertDialogTitle>
            <AlertDialogDescription>{t.revogarDescricao}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{textos.conversa.cancelar}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" onClick={() => {
              if (revogando) revogar.mutate({ espaco: espaco.id, nome: revogando }, { onError: falhou });
            }}>{textos.config.revogar}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </Card>
  );
}
