import { CheckIcon, CopyIcon } from "lucide-react";
import { useState, type FormEvent } from "react";
import { Button } from "@/components/ui/button";
import { DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { normalizarNome } from "@/shared/lib/formato";
import { textos } from "@/shared/lib/textos";
import { ACESSOS, comandoMcp, useConvidarParaEspaco, useCriarMeuAgente, type Acesso, type Espaco, type PapelEspaco } from "./api";

const t = textos.espacos;
const PAPEIS: PapelEspaco[] = ["membro", "admin", "convidado"];
const CAMPO = "h-11 font-normal md:h-10";

function BotaoCopiar({ texto, rotulo }: { texto: string; rotulo: string }) {
  const [copiado, setCopiado] = useState(false);
  const copiar = async () => {
    try {
      await navigator.clipboard.writeText(texto);
      setCopiado(true);
    } catch {
      avisar("erro", textos.conversa.naoCopiou);
    }
  };
  return <Button className="h-11 md:h-10" onClick={() => void copiar()}>{copiado ? <><CheckIcon /> {t.copiado}</> : <><CopyIcon /> {rotulo}</>}</Button>;
}

/** Cada pessoa liga o próprio Claude: cria o token e copia o comando, que só aparece uma vez. */
export function ConectarAgente({ espaco, eu, fechar }: { espaco: Espaco; eu: string; fechar: () => void }) {
  const criar = useCriarMeuAgente();
  const [nome, setNome] = useState("");
  const [acesso, setAcesso] = useState<Acesso>("total");
  const [erro, setErro] = useState<string | null>(null);
  const [criado, setCriado] = useState<{ nome: string; token: string } | null>(null);

  if (criado) {
    const comando = comandoMcp(window.location.origin, espaco.id, criado.nome, criado.token);
    return (
      <>
        <DialogHeader>
          <DialogTitle>{t.conectarTitulo(criado.nome)}</DialogTitle>
          <DialogDescription>{t.conectarDescricao}</DialogDescription>
        </DialogHeader>
        <pre className="max-h-64 overflow-auto rounded-lg border bg-muted p-3 font-mono text-xs break-all whitespace-pre-wrap select-all">{comando}</pre>
        <DialogFooter>
          <Button variant="outline" className="h-11 md:h-10" onClick={fechar}>{textos.gente.pronto}</Button>
          <BotaoCopiar texto={comando} rotulo={t.copiarComando} />
        </DialogFooter>
      </>
    );
  }
  const enviar = (e: FormEvent) => {
    e.preventDefault();
    const limpo = normalizarNome(nome || `claude-${eu}`);
    if (!limpo) return setErro(textos.validacao.nomeInvalido);
    setErro(null);
    criar.mutate({ espaco: espaco.id, nome: limpo, acesso }, { onSuccess: setCriado, onError: (x) => setErro(traduzirErro(x).mensagem) });
  };
  return (
    <>
      <DialogHeader>
        <DialogTitle>{t.conectar}</DialogTitle>
        <DialogDescription>{t.agentesDescricao}</DialogDescription>
      </DialogHeader>
      <form onSubmit={enviar} className="grid gap-4" noValidate>
        <label className="grid gap-1.5 font-medium">{t.nomeAgente}
          <Input placeholder={`claude-${eu}`} value={nome} onChange={(e) => setNome(e.target.value)} className={CAMPO}
            aria-invalid={Boolean(erro)} aria-describedby={erro ? "erro-agente" : undefined} />
        </label>
        <label className="grid gap-1.5 font-medium">{t.acesso}
          <NativeSelect value={acesso} onChange={(e) => setAcesso(e.target.value as Acesso)} className="w-full font-normal [&>select]:h-11 md:[&>select]:h-10">
            {(Object.keys(ACESSOS) as Acesso[]).map((a) => <option key={a} value={a}>{t.acessos[a]}</option>)}
          </NativeSelect>
          <span className="text-[13px] font-normal text-muted-foreground">{t.acessosAjuda[acesso]}</span>
        </label>
        {erro && <p id="erro-agente" role="alert" className="text-destructive">{erro}</p>}
        <DialogFooter><Button type="submit" className="h-11 md:h-10" disabled={criar.isPending}>{t.conectar}</Button></DialogFooter>
      </form>
    </>
  );
}

/** Convite por e-mail. Sem SMTP no servidor, mostra o link para a pessoa mandar. */
export function ConvidarPessoa({ espaco, fechar }: { espaco: Espaco; fechar: () => void }) {
  const convidar = useConvidarParaEspaco();
  const [email, setEmail] = useState("");
  const [papel, setPapel] = useState<PapelEspaco>("membro");
  const [erro, setErro] = useState<string | null>(null);
  const [link, setLink] = useState<{ email: string; url: string } | null>(null);

  if (link) {
    return (
      <>
        <DialogHeader>
          <DialogTitle>{t.copiarLink}</DialogTitle>
          <DialogDescription>{t.mandeLink(link.email)}</DialogDescription>
        </DialogHeader>
        <code className="rounded-lg border bg-muted p-3 font-mono text-xs break-all select-all">{link.url}</code>
        <DialogFooter>
          <Button variant="outline" className="h-11 md:h-10" onClick={fechar}>{textos.gente.pronto}</Button>
          <BotaoCopiar texto={link.url} rotulo={t.copiarLink} />
        </DialogFooter>
      </>
    );
  }
  const enviar = (e: FormEvent) => {
    e.preventDefault();
    setErro(null);
    convidar.mutate({ email: email.trim(), espaco: espaco.id, papel }, {
      onSuccess: (r) => {
        if (r.link) return setLink({ email: r.email, url: r.link });
        avisar("sucesso", r.ja_tinha_conta ? t.entrouDireto(r.email) : textos.config.convidado(r.email));
        fechar();
      },
      onError: (x) => setErro(traduzirErro(x).mensagem),
    });
  };
  return (
    <>
      <DialogHeader>
        <DialogTitle>{textos.config.convidarTitulo}</DialogTitle>
        <DialogDescription>{textos.gente.convidarAjuda(espaco.nome)}</DialogDescription>
      </DialogHeader>
      <form onSubmit={enviar} className="grid gap-4" noValidate>
        <label className="grid gap-1.5 font-medium">{textos.config.email}
          <Input type="email" autoComplete="off" placeholder={textos.conta.emailPlaceholder} value={email} onChange={(e) => setEmail(e.target.value)}
            className={CAMPO} aria-invalid={Boolean(erro)} aria-describedby={erro ? "erro-convite" : undefined} />
        </label>
        <label className="grid gap-1.5 font-medium">{t.papel}
          <NativeSelect value={papel} onChange={(e) => setPapel(e.target.value as PapelEspaco)} className="w-full font-normal [&>select]:h-11 md:[&>select]:h-10">
            {PAPEIS.map((p) => <option key={p} value={p}>{t.papeis[p]}</option>)}
          </NativeSelect>
          <span className="text-[13px] font-normal text-muted-foreground">{t.papeisAjuda[papel]}</span>
        </label>
        {erro && <p id="erro-convite" role="alert" className="text-destructive">{erro}</p>}
        <DialogFooter><Button type="submit" className="h-11 md:h-10" disabled={!email.trim() || convidar.isPending}>{t.convidar}</Button></DialogFooter>
      </form>
    </>
  );
}
