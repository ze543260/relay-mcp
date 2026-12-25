import { Link, useNavigate } from "@tanstack/react-router";
import { CheckIcon, ChevronRightIcon, FileTextIcon, HistoryIcon, LinkIcon, MessagesSquareIcon, PencilIcon } from "lucide-react";
import { lazy, Suspense, useMemo, useRef, useState, type MouseEvent } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Skeleton } from "@/components/ui/skeleton";
import { Textarea } from "@/components/ui/textarea";
import { useArtefato, useMexerArtefato, type Artefato, type ArtefatoComConteudo } from "@/features/artefatos/api";
import { AvatarPessoa } from "@/features/identidade/AvatarPessoa";
import { cn } from "@/lib/utils";
import type { Sala } from "@/shared/api/tipos";
import { avisar } from "@/shared/lib/avisar";
import { haQuanto } from "@/shared/lib/formato";
import { textos } from "@/shared/lib/textos";
import { MAX_ANALISE, useConteudos } from "./api";
import { comLinks, hrefPagina, linksDe, mesmoTitulo, semTituloRepetido, sumario, type Indice } from "./paginas";

const Markdown = lazy(() => import("@/shared/markdown/Markdown"));
const PainelArtefato = lazy(() => import("@/features/artefatos/PainelArtefato"));

const t = textos.paginas;

interface Props {
  id: number;
  todas: readonly Artefato[];
  indice: Indice;
  salas: readonly Sala[];
  espacoDe: (sala: string) => string | null;
  admin: boolean;
}

/** Corpo em Markdown com os [[links]] resolvidos; clique num link interno navega sem recarregar. */
function Corpo({ conteudo, titulo, indice, refCorpo }: { conteudo: string; titulo: string; indice: Indice; refCorpo: React.RefObject<HTMLDivElement | null> }) {
  const navegar = useNavigate();
  const texto = useMemo(() => comLinks(semTituloRepetido(conteudo, titulo), indice), [conteudo, titulo, indice]);
  const aoClicar = (e: MouseEvent<HTMLDivElement>) => {
    if (e.defaultPrevented || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    const href = (e.target as HTMLElement).closest("a")?.getAttribute("href");
    const id = href?.startsWith("/paginas?id=") ? Number(href.slice("/paginas?id=".length)) : NaN;
    if (!Number.isInteger(id) || id <= 0) return;
    e.preventDefault();
    void navegar({ to: "/paginas", search: { id } });
  };
  return (
    // O clique é delegado aos links do Markdown, que já são focáveis e acionáveis pelo teclado.
    <div ref={refCorpo} onClick={aoClicar} className="texto documento [overflow-wrap:anywhere]">
      <Suspense fallback={<pre className="whitespace-pre-wrap">{conteudo}</pre>}><Markdown texto={texto} /></Suspense>
    </div>
  );
}

function Editor({ pagina, fechar }: { pagina: ArtefatoComConteudo; fechar: () => void }) {
  const { salvar } = useMexerArtefato();
  const [conteudo, setConteudo] = useState(pagina.conteudo);
  const [resumo, setResumo] = useState("");
  const [previa, setPrevia] = useState(false);
  const mudou = conteudo.trim().length > 0 && conteudo !== pagina.conteudo;
  return (
    <div className="grid gap-3">
      <div role="tablist" aria-label={t.editor.conteudo} className="flex gap-1">
        {([[false, t.editor.escrever], [true, t.editor.previa]] as const).map(([v, rotulo]) => (
          <button key={rotulo} type="button" role="tab" aria-selected={previa === v} onClick={() => setPrevia(v)}
            className={cn("min-h-9 rounded-lg px-3 text-sm font-medium transition-colors", previa === v ? "bg-muted text-foreground" : "text-muted-foreground hover:text-foreground")}>
            {rotulo}
          </button>
        ))}
      </div>
      {previa ? (
        <div className="min-h-80 rounded-xl border p-5">
          <div className="texto documento"><Suspense fallback={null}><Markdown texto={conteudo} /></Suspense></div>
        </div>
      ) : (
        <Textarea autoFocus value={conteudo} onChange={(e) => setConteudo(e.target.value)} rows={22} aria-label={t.editor.conteudo}
          aria-describedby="dica-editor" className="font-mono text-[13px] leading-6" />
      )}
      <p id="dica-editor" className="text-xs text-muted-foreground">{t.editor.dica}</p>
      <div className="flex flex-wrap items-center gap-2">
        <Input value={resumo} onChange={(e) => setResumo(e.target.value)} maxLength={200} placeholder={t.editor.resumoPlaceholder} aria-label={t.editor.resumo}
          className="h-9 min-w-0 flex-[1_1_240px]" />
        <Button variant="ghost" onClick={fechar}>{t.editor.cancelar}</Button>
        <Button disabled={!mudou || salvar.isPending}
          onClick={() => salvar.mutate({ id: pagina.id, conteudo, base: pagina.versao, resumo }, { onSuccess: fechar })}>
          {t.editor.salvar(pagina.versao + 1)}
        </Button>
      </div>
    </div>
  );
}

function ListaLigacoes({ titulo, paginas, vazio }: { titulo: string; paginas: Artefato[]; vazio?: string }) {
  if (!paginas.length && !vazio) return null;
  return (
    <section>
      <h2 className="mb-2 text-[13px] font-semibold text-muted-foreground">{titulo}</h2>
      {paginas.length === 0 ? <p className="text-xs leading-5 text-muted-foreground">{vazio}</p> : (
        <ul className="grid gap-0.5">
          {paginas.map((p) => (
            <li key={p.id}>
              <Link to="/paginas" search={{ id: p.id }} className="flex min-h-8 items-center gap-2 rounded-md px-1.5 text-sm text-muted-foreground transition-colors hover:bg-muted hover:text-foreground">
                <FileTextIcon aria-hidden className="size-3.5 flex-none" /><span className="truncate">{p.titulo}</span>
              </Link>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/** Página aberta: trilha, título, metadados, ações, corpo e (no largo) sumário e ligações ao lado. */
export function PaginaVista({ id, todas, indice, salas, espacoDe, admin }: Props) {
  const { data: p, isPending, isError } = useArtefato(id);
  const { decidir } = useMexerArtefato();
  const [editando, setEditando] = useState(false);
  const [historico, setHistorico] = useState(false);
  const refCorpo = useRef<HTMLDivElement>(null);
  const conteudos = useConteudos(todas, !editando);

  const secoes = useMemo(() => (p ? sumario(p.conteudo) : []), [p]);
  const ligaPara = useMemo(() => (p ? linksDe(p.conteudo, indice, p.id).flatMap((x) => indice.porId.get(x) ?? []) : []), [p, indice]);
  const mencionadaEm = useMemo(() => todas.slice(0, MAX_ANALISE).filter((outra, i) => {
    const c = conteudos[i];
    return outra.id !== id && !!c && linksDe(c.conteudo, indice).includes(id);
  }), [todas, conteudos, indice, id]);
  const analisadas = conteudos.filter(Boolean).length;

  if (isPending) return <div className="grid gap-3"><Skeleton className="h-5 w-48" /><Skeleton className="h-10 w-2/3" /><Skeleton className="h-96" /></div>;
  if (isError || !p) {
    return (
      <div className="grid justify-items-start gap-3 py-10">
        <p className="text-muted-foreground">{t.naoEncontrada}</p>
        <Button variant="outline" nativeButton={false} render={<Link to="/paginas" search={{}} />}>{t.voltar}</Button>
      </div>
    );
  }

  const sala = salas.find((s) => s.sala === p.sala);
  const canal = sala?.titulo ?? p.sala;
  const espaco = espacoDe(p.sala);
  const autor = p.autor_versao ?? p.criado_por;
  const copiarLink = async () => {
    try {
      await navigator.clipboard.writeText(new URL(hrefPagina(p.id), location.origin).toString());
      avisar("sucesso", t.linkCopiado);
    } catch {
      avisar("erro", t.naoCopiou);
    }
  };
  const irParaSecao = (texto: string) => {
    const alvo = [...(refCorpo.current?.querySelectorAll("h2, h3") ?? [])].find((h) => mesmoTitulo(h.textContent ?? "", texto));
    alvo?.scrollIntoView({ behavior: "smooth", block: "start" });
  };

  return (
    <div className="grid grid-cols-[minmax(0,1fr)] gap-x-10 xl:grid-cols-[minmax(0,1fr)_220px]">
      <article className="min-w-0">
        <nav aria-label={t.trilha} className="mb-3 flex flex-wrap items-center gap-1 text-[13px] text-muted-foreground">
          <Link to="/paginas" search={{}} className="rounded-sm hover:text-foreground hover:underline">{t.titulo}</Link>
          {espaco && <><ChevronRightIcon aria-hidden className="size-3.5" /><span>{espaco}</span></>}
          <ChevronRightIcon aria-hidden className="size-3.5" />
          <Link to="/s/$sala" params={{ sala: p.sala }} search={{}} className="rounded-sm hover:text-foreground hover:underline">#{canal}</Link>
        </nav>
        <header className="grid gap-3 border-b pb-4">
          <h1 className="text-[28px] leading-9 font-semibold tracking-[-0.015em] [overflow-wrap:anywhere] md:text-[32px] md:leading-10">{p.titulo}</h1>
          <div className="flex flex-wrap items-center gap-x-3 gap-y-2 text-sm text-muted-foreground">
            <span className="flex items-center gap-2"><AvatarPessoa nome={autor} tamanho={22} />{t.meta(p.versao, autor, haQuanto(Date.parse(p.atualizado_em)))}</span>
            <Badge variant={p.estado === "aprovado" ? "default" : "outline"}>{p.estado === "aprovado" ? t.aprovada : t.rascunho}</Badge>
          </div>
          {!editando && (
            <div className="flex flex-wrap gap-2">
              <Button size="sm" variant="outline" onClick={() => setEditando(true)}><PencilIcon />{t.editar}</Button>
              {p.estado === "rascunho" && (
                <Button size="sm" variant="outline" disabled={decidir.isPending} title={admin ? textos.artefatos.soHumano : undefined}
                  onClick={() => decidir.mutate({ id: p.id, acao: "aprovar" })}><CheckIcon />{t.aprovar}</Button>
              )}
              <Button size="sm" variant="ghost" onClick={() => setHistorico(true)}><HistoryIcon />{t.historico}</Button>
              <Button size="sm" variant="ghost" onClick={() => void copiarLink()}><LinkIcon />{t.copiarLink}</Button>
              <Button size="sm" variant="ghost" nativeButton={false}
                render={<Link to="/s/$sala" params={{ sala: p.sala }} search={p.msg_id ? { msg: p.msg_id } : {}} />}>
                <MessagesSquareIcon />{t.abrirCanal}
              </Button>
            </div>
          )}
        </header>
        <div className="pt-6">
          {editando ? <Editor key={p.versao} pagina={p} fechar={() => setEditando(false)} /> : <Corpo conteudo={p.conteudo} titulo={p.titulo} indice={indice} refCorpo={refCorpo} />}
        </div>
      </article>
      {!editando && (
        <aside className="mt-10 grid content-start gap-6 border-t pt-6 xl:sticky xl:top-0 xl:mt-0 xl:max-h-[calc(100dvh-4rem)] xl:overflow-y-auto xl:border-t-0 xl:pt-1">
          {secoes.length > 1 && (
            <section className="hidden xl:block">
              <h2 className="mb-2 text-[13px] font-semibold text-muted-foreground">{t.nestaPagina}</h2>
              <ul className="grid gap-0.5 border-l">
                {secoes.map((s, i) => (
                  <li key={`${i}-${s.texto}`}>
                    <button type="button" onClick={() => irParaSecao(s.texto)}
                      className={cn("-ml-px block w-full border-l border-transparent py-1 text-left text-[13px] text-muted-foreground transition-colors hover:border-foreground hover:text-foreground", s.nivel === 2 ? "pl-3" : "pl-6")}>
                      {s.texto}
                    </button>
                  </li>
                ))}
              </ul>
            </section>
          )}
          <ListaLigacoes titulo={t.mencionadaEm} paginas={mencionadaEm} vazio={t.semMencoes} />
          <ListaLigacoes titulo={t.ligaPara} paginas={ligaPara} />
          {todas.length > 0 && <p className="text-xs text-muted-foreground">{t.analisadas(analisadas, todas.length)}</p>}
        </aside>
      )}
      {historico && (
        <Suspense fallback={null}>
          <PainelArtefato id={p.id} admin={admin} fechar={() => setHistorico(false)} />
        </Suspense>
      )}
    </div>
  );
}
