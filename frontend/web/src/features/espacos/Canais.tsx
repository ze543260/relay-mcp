import { Link } from "@tanstack/react-router";
import { ArchiveIcon, ArchiveRestoreIcon, HashIcon, LockIcon, SettingsIcon, XIcon } from "lucide-react";
import { useState, type FormEvent } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";
import { Checkbox } from "@/components/ui/checkbox";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { normalizarNome } from "@/shared/lib/formato";
import { textos } from "@/shared/lib/textos";
import {
  useAlterarCanal, useCanais, useCriarCanal, useMembrosCanal, useMembrosEspaco, usePorNoCanal, useTirarDoCanal,
  type Canal, type Espaco, type PapelCanal,
} from "./api";

const t = textos.espacos;
const falhou = (e: unknown) => avisar("erro", traduzirErro(e).mensagem);

export function Canais({ espaco }: { espaco: Espaco }) {
  const { data, isPending } = useCanais();
  const criar = useCriarCanal();
  const alterar = useAlterarCanal();
  const [nome, setNome] = useState("");
  const [topico, setTopico] = useState("");
  const [privado, setPrivado] = useState(false);
  const [erro, setErro] = useState<string | null>(null);
  const [aberto, setAberto] = useState<string | null>(null);
  const [verArquivados, setVerArquivados] = useState(false);

  const todos = (data ?? []).filter((c) => c.espaco === espaco.id && c.tipo !== "reuniao");
  const arquivados = todos.filter((c) => c.arquivado_em);
  const lista = verArquivados ? todos : todos.filter((c) => !c.arquivado_em);
  const canalAberto = todos.find((c) => c.nome === aberto);
  const podeGerir = (c: Canal) => c.meu_papel === "dono" || espaco.papel === "admin";

  const enviar = (e: FormEvent) => {
    e.preventDefault();
    const limpo = normalizarNome(nome);
    if (!limpo) return setErro(textos.validacao.nomeObrigatorio);
    setErro(null);
    criar.mutate({ nome: limpo, espaco: espaco.id, tipo: privado ? "privado" : "publico", topico: topico.trim() }, {
      onSuccess: () => { setNome(""); setTopico(""); setPrivado(false); },
      onError: (x) => setErro(traduzirErro(x).mensagem),
    });
  };

  return (
    <Card>
      <CardHeader>
        <CardTitle className="flex items-center gap-2"><HashIcon className="size-4" /> {t.canais}</CardTitle>
        <CardDescription>{t.canaisDescricao}</CardDescription>
      </CardHeader>
      <CardContent className="grid gap-5">
        {espaco.papel !== "convidado" && (
          <form onSubmit={enviar} className="grid gap-3" noValidate>
            <div className="grid gap-3 sm:grid-cols-[1fr_1.5fr_auto]">
              <Input aria-label={t.nomeCanal} placeholder={t.nomeCanal} value={nome} onChange={(e) => setNome(e.target.value)}
                className="h-10 font-mono" aria-invalid={Boolean(erro)} aria-describedby={erro ? "erro-canal" : undefined} />
              <Input aria-label={t.topico} placeholder={t.topico} value={topico} maxLength={300} onChange={(e) => setTopico(e.target.value)} className="h-10" />
              <Button type="submit" disabled={criar.isPending} className="h-10">{t.criarCanal}</Button>
            </div>
            <label className="flex min-h-8 items-center gap-2 text-sm">
              <Checkbox checked={privado} onCheckedChange={(v) => setPrivado(v)} /> {t.privadoAjuda}
            </label>
            {erro && <p id="erro-canal" role="alert" className="text-sm text-destructive">{erro}</p>}
          </form>
        )}

        {!isPending && lista.length === 0 && <p className="text-sm text-muted-foreground">{t.semCanais}</p>}
        {lista.length > 0 && (
          <ul className="divide-y rounded-lg border">
            {lista.map((c) => (
              <li key={c.nome} className="flex min-h-12 items-center gap-2 px-3 py-1.5 text-sm">
                {c.tipo === "privado" ? <LockIcon aria-label={t.privado} className="size-4 flex-none text-muted-foreground" />
                  : <HashIcon aria-hidden className="size-4 flex-none text-muted-foreground" />}
                <span className="min-w-0 flex-1">
                  {c.legivel
                    ? <Link to="/s/$sala" params={{ sala: c.nome }} className="font-medium underline-offset-4 hover:underline">{c.titulo}</Link>
                    : <span className="font-medium">{c.titulo}</span>}
                  <span className="block truncate text-xs text-muted-foreground">
                    {c.legivel ? c.topico : t.semAcesso(c.dono)}
                  </span>
                </span>
                {c.arquivado_em && <Badge variant="outline">{t.arquivado}</Badge>}
                {c.legivel && podeGerir(c) && (
                  <Button variant="ghost" size="icon-sm" className="size-10 md:size-8" aria-label={t.configurar(c.titulo)} onClick={() => setAberto(c.nome)}>
                    <SettingsIcon />
                  </Button>
                )}
                {podeGerir(c) && (
                  <Button variant="ghost" size="icon-sm" className="size-10 md:size-8" disabled={alterar.isPending}
                    aria-label={c.arquivado_em ? t.desarquivar(c.titulo) : t.arquivar(c.titulo)}
                    title={c.arquivado_em ? t.desarquivar(c.titulo) : t.arquivar(c.titulo)}
                    onClick={() => alterar.mutate({ nome: c.nome, arquivado: !c.arquivado_em }, { onError: falhou })}>
                    {c.arquivado_em ? <ArchiveRestoreIcon /> : <ArchiveIcon />}
                  </Button>
                )}
              </li>
            ))}
          </ul>
        )}
        {arquivados.length > 0 && (
          <Button variant="ghost" size="sm" className="justify-self-start" onClick={() => setVerArquivados((v) => !v)}>
            {verArquivados ? t.esconderArquivados : t.verArquivados(arquivados.length)}
          </Button>
        )}
      </CardContent>

      <Dialog open={canalAberto !== undefined} onOpenChange={(a) => { if (!a) setAberto(null); }}>
        <DialogContent className="sm:max-w-md">
          {canalAberto && <DetalheCanal key={canalAberto.nome} canal={canalAberto} admin={espaco.papel === "admin"} />}
        </DialogContent>
      </Dialog>
    </Card>
  );
}

function DetalheCanal({ canal, admin }: { canal: Canal; admin: boolean }) {
  const { data: membros = [] } = useMembrosCanal(canal.nome);
  const { data: doEspaco = [] } = useMembrosEspaco(canal.espaco);
  const alterar = useAlterarCanal();
  const por = usePorNoCanal();
  const tirar = useTirarDoCanal();
  const [topico, setTopico] = useState(canal.topico ?? "");
  const [novo, setNovo] = useState("");
  const [papel, setPapel] = useState<PapelCanal>("membro");
  const dentro = new Set(membros.map((m) => m.nome));
  const fora = doEspaco.filter((m) => !dentro.has(m.nome));
  // Em canal privado só o dono põe e tira gente (nem o admin do espaço).
  const gere = canal.meu_papel === "dono" || (admin && canal.tipo !== "privado");

  return (
    <>
      <DialogHeader>
        <DialogTitle>#{canal.titulo}</DialogTitle>
        <DialogDescription>{canal.tipo === "privado" ? t.membrosPrivado : t.membrosPublico}</DialogDescription>
      </DialogHeader>
      <form className="flex gap-2" onSubmit={(e) => {
        e.preventDefault();
        alterar.mutate({ nome: canal.nome, topico: topico.trim() }, { onSuccess: () => avisar("sucesso", t.topicoSalvo), onError: falhou });
      }}>
        <Input aria-label={t.topico} placeholder={t.topico} value={topico} maxLength={300} onChange={(e) => setTopico(e.target.value)} className="h-10" />
        <Button type="submit" variant="outline" className="h-10" disabled={alterar.isPending || topico.trim() === (canal.topico ?? "")}>{t.salvar}</Button>
      </form>
      {gere && (
        <form className="flex gap-2" onSubmit={(e) => {
          e.preventDefault();
          if (novo) por.mutate({ canal: canal.nome, nome: novo, papel }, { onSuccess: () => setNovo(""), onError: falhou });
        }}>
          <NativeSelect aria-label={t.pessoa} value={novo} onChange={(e) => setNovo(e.target.value)} className="flex-1 [&>select]:h-10">
            <option value="">{t.escolherPessoa}</option>
            {fora.map((m) => <option key={m.nome} value={m.nome}>{m.nome}</option>)}
          </NativeSelect>
          <NativeSelect aria-label={t.papel} value={papel} onChange={(e) => setPapel(e.target.value as PapelCanal)} className="[&>select]:h-10">
            {(["membro", "leitor", "dono"] as const).map((p) => <option key={p} value={p}>{t.papeisCanal[p]}</option>)}
          </NativeSelect>
          <Button type="submit" className="h-10" disabled={!novo || por.isPending}>{t.adicionar}</Button>
        </form>
      )}
      <ul className="max-h-64 divide-y overflow-y-auto rounded-lg border">
        {membros.map((m) => (
          <li key={m.nome} className="flex min-h-11 items-center gap-2 px-3 text-sm">
            <span className="min-w-0 flex-1 truncate">{m.nome}</span>
            <Badge variant="outline" className="font-normal">{t.papeisCanal[m.papel]}</Badge>
            {gere && (
              <Button variant="ghost" size="icon-sm" className="size-10 md:size-8" aria-label={t.tirar(m.nome)}
                onClick={() => tirar.mutate({ canal: canal.nome, nome: m.nome }, { onError: falhou })}><XIcon /></Button>
            )}
          </li>
        ))}
      </ul>
    </>
  );
}
