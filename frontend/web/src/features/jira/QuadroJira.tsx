import { ChevronLeftIcon, ChevronRightIcon, ExternalLinkIcon, FlagIcon, LoaderIcon, MessagesSquareIcon, RefreshCwIcon, SearchIcon, XIcon } from "lucide-react";
import { lazy, Suspense, useMemo, useState, type DragEvent } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import { Progress } from "@/components/ui/progress";
import { Skeleton } from "@/components/ui/skeleton";
import { cn } from "@/lib/utils";
import { ler, gravar } from "@/shared/lib/armazenamento";
import { corDe, siglaDe } from "@/shared/lib/formato";
import { textos } from "@/shared/lib/textos";
import { useConfigJira, useIrParaSalaTicket, useMoverTicket, useQuadroJira, type ColunaJira, type Ticket } from "./api";

const QuadroRelay = lazy(() => import("@/features/equipe/Quadro"));

const t = textos.jira.quadro;
const POR_COLUNA = 30;  // "Concluído" costuma ter quase o sprint todo: mostra aos poucos
const FONTE = "relay.quadro.fonte";
const ARRASTO = "application/x-relay-ticket";

type Fonte = "jira" | "relay";

function Responsavel({ nome }: { nome: string }) {
  if (!nome) return <span className="text-[11.5px] text-muted-foreground">{t.semResponsavel}</span>;
  return (
    <span className="flex min-w-0 items-center gap-1.5 text-[11.5px] text-muted-foreground">
      <span aria-hidden className="grid size-5 flex-none place-items-center rounded-md text-[8.5px] font-semibold text-white" style={{ background: corDe(nome) }}>
        {siglaDe(nome)}
      </span>
      <span className="truncate">{nome}</span>
    </span>
  );
}

function CartaoJira({ ticket, anterior, proxima, mover, irSala, abrindoSala }: {
  ticket: Ticket; anterior?: ColunaJira; proxima?: ColunaJira;
  mover: (coluna: string) => void; irSala: () => void; abrindoSala: boolean;
}) {
  const [arrastando, setArrastando] = useState(false);
  return (
    <article draggable
      onDragStart={(e) => { e.dataTransfer.setData(ARRASTO, ticket.chave); e.dataTransfer.effectAllowed = "move"; setArrastando(true); }}
      onDragEnd={() => setArrastando(false)}
      className={cn("group/cartao grid min-w-0 cursor-grab gap-2 rounded-[var(--raio-xl)] border bg-card p-3 shadow-xs transition-colors hover:border-ring/40 active:cursor-grabbing",
        arrastando && "opacity-50")}>
      <div className="flex items-start gap-2">
        <span className="flex-none pt-px font-mono text-xs whitespace-nowrap text-muted-foreground">{ticket.chave}</span>
        <a href={ticket.url} target="_blank" rel="noopener noreferrer" draggable={false}
          className="min-w-0 flex-1 rounded-sm text-sm leading-snug font-medium [overflow-wrap:break-word] hyphens-auto hover:underline focus-visible:outline-2 focus-visible:outline-ring">
          {ticket.titulo}
        </a>
      </div>
      <div className="flex flex-wrap items-center gap-x-2 gap-y-1 text-[11.5px] text-muted-foreground">
        {ticket.tipo && <span>{ticket.tipo}</span>}
        {ticket.prioridade && <span>· {ticket.prioridade}</span>}
      </div>
      <div className="flex items-center gap-1">
        <Responsavel nome={ticket.responsavel} />
        <span className="ml-auto flex flex-none">
          <Button variant="ghost" size="icon-xs" aria-label={textos.jira.abrirSala(ticket.chave)} title={textos.jira.abrirSala(ticket.chave)}
            disabled={abrindoSala} onClick={irSala}>
            {abrindoSala ? <LoaderIcon className="animate-spin" /> : <MessagesSquareIcon />}
          </Button>
          <Button variant="ghost" size="icon-xs" disabled={!anterior} aria-label={anterior ? t.voltar(ticket.chave, anterior.nome) : undefined}
            title={anterior?.nome} onClick={() => anterior && mover(anterior.id)}><ChevronLeftIcon /></Button>
          <Button variant="ghost" size="icon-xs" disabled={!proxima} aria-label={proxima ? t.avancar(ticket.chave, proxima.nome) : undefined}
            title={proxima?.nome} onClick={() => proxima && mover(proxima.id)}><ChevronRightIcon /></Button>
        </span>
      </div>
    </article>
  );
}

function Coluna({ coluna, anterior, proxima, mover, irSala, abrindo }: {
  coluna: ColunaJira & { total: number }; anterior?: ColunaJira; proxima?: ColunaJira;
  mover: (chave: string, coluna: string) => void; irSala: (chave: string) => void; abrindo: string | null;
}) {
  const [limite, setLimite] = useState(POR_COLUNA);
  const [alvo, setAlvo] = useState(false);
  const soltar = (e: DragEvent) => {
    e.preventDefault();
    setAlvo(false);
    const chave = e.dataTransfer.getData(ARRASTO);
    if (chave && !coluna.tickets.some((x) => x.chave === chave)) mover(chave, coluna.id);
  };
  const resto = coluna.tickets.length - limite;
  return (
    <section aria-label={coluna.nome}
      onDragOver={(e) => { if (e.dataTransfer.types.includes(ARRASTO)) { e.preventDefault(); setAlvo(true); } }}
      onDragLeave={(e) => { if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setAlvo(false); }}
      onDrop={soltar}
      className={cn("flex w-[82vw] max-w-72 min-w-0 flex-none snap-start flex-col gap-2 rounded-[var(--raio-xl)] bg-superficie/70 p-2 transition-shadow md:w-64 xl:w-auto xl:max-w-none",
        alvo && "ring-2 ring-primary/60")}>
      <header className="flex items-center gap-2 px-1 pt-1">
        <h3 className="truncate text-xs font-semibold tracking-widest text-muted-foreground uppercase">{coluna.nome}</h3>
        <Badge variant="secondary" className="ml-auto">{coluna.tickets.length}</Badge>
      </header>
      <div className="grid min-h-0 gap-2 overflow-x-hidden overflow-y-auto">
        {coluna.tickets.slice(0, limite).map((x) => (
          <CartaoJira key={x.chave} ticket={x} anterior={anterior} proxima={proxima}
            mover={(c) => mover(x.chave, c)} irSala={() => irSala(x.chave)} abrindoSala={abrindo === x.chave} />
        ))}
        {resto > 0 && (
          <Button variant="ghost" size="sm" onClick={() => setLimite((n) => n + POR_COLUNA)}>{t.maisN(Math.min(resto, POR_COLUNA))}</Button>
        )}
        {coluna.tickets.length === 0 && <p className="px-1 py-4 text-center text-xs text-muted-foreground">{t.vazia}</p>}
      </div>
    </section>
  );
}

/** O Quadro com a integração ligada: o board do sprint ativo do Jira. Mover um cartão muda o status lá. */
function QuadroJira() {
  const { data: q, isPending, isError, refetch, isFetching } = useQuadroJira(true);
  const mover = useMoverTicket();
  const { ir: irSala, abrindo } = useIrParaSalaTicket();
  const [busca, setBusca] = useState("");
  const [responsavel, setResponsavel] = useState("");
  const [tipo, setTipo] = useState("");
  const filtrando = Boolean(busca.trim() || responsavel || tipo);

  const todos = useMemo(() => q?.colunas.flatMap((c) => c.tickets) ?? [], [q]);
  const responsaveis = useMemo(() => [...new Set(todos.map((x) => x.responsavel))].sort((a, b) => (a || "~").localeCompare(b || "~")), [todos]);
  const tipos = useMemo(() => [...new Set(todos.map((x) => x.tipo).filter(Boolean))].sort(), [todos]);
  const colunas = useMemo(() => {
    const termo = busca.trim().toLowerCase();
    return (q?.colunas ?? []).map((c) => ({ ...c, total: c.tickets.length, tickets: c.tickets.filter((x) =>
      (!responsavel || (responsavel === "-" ? !x.responsavel : x.responsavel === responsavel))
      && (!tipo || x.tipo === tipo)
      && (!termo || `${x.chave} ${x.titulo}`.toLowerCase().includes(termo))) }));
  }, [q, busca, responsavel, tipo]);

  const feitos = q?.colunas.filter((c) => c.categoria === "done").reduce((n, c) => n + c.tickets.length, 0) ?? 0;
  const [agora] = useState(() => Date.now());
  const fim = q?.sprint?.fim ? new Date(q.sprint.fim) : null;
  const fimTexto = fim?.toLocaleDateString("pt-BR");
  const atrasado = fim !== null && fim.getTime() < agora;

  if (isError && !q) {
    return (
      <div className="grid flex-1 place-items-center p-6 text-center text-sm text-muted-foreground">
        <div className="grid gap-3">{t.erro}<Button variant="outline" size="sm" onClick={() => void refetch()}>{t.tentar}</Button></div>
      </div>
    );
  }

  return (
    <>
      <div className="flex flex-wrap items-center gap-3 border-b px-4 py-3 md:px-6">
        <FlagIcon className="size-4 text-primary" aria-hidden />
        {isPending ? <Skeleton className="h-8 flex-1" /> : q?.sprint ? (
          <div className="grid min-w-0 flex-1 gap-1">
            <div className="flex flex-wrap items-baseline gap-x-2 text-sm">
              <b className="truncate font-semibold">{q.sprint.nome}</b>
              <span className="text-xs text-muted-foreground tabular-nums">{t.progresso(feitos, todos.length)}</span>
              {fimTexto && (
                <span className={cn("text-xs", atrasado ? "text-destructive" : "text-muted-foreground")}>
                  {atrasado ? t.atrasado(fimTexto) : t.ate(fimTexto)}
                </span>
              )}
            </div>
            <Progress value={todos.length ? (100 * feitos) / todos.length : 0} className="h-1.5" aria-label={t.progressoSprint} />
          </div>
        ) : <span className="flex-1 text-sm text-muted-foreground">{t.semSprint}</span>}
        <Button size="icon-sm" variant="ghost" aria-label={t.atualizar} title={t.atualizar} disabled={isFetching} onClick={() => void refetch()}>
          <RefreshCwIcon className={cn(isFetching && "animate-spin")} />
        </Button>
        {q && (
          <a href={`${q.site}/secure/RapidBoard.jspa?rapidView=${q.board}`} target="_blank" rel="noopener noreferrer"
            aria-label={t.abrirBoard} title={t.abrirBoard}
            className="grid size-8 place-items-center rounded-md text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring">
            <ExternalLinkIcon className="size-4" />
          </a>
        )}
      </div>

      <div role="search" aria-label={t.filtros} className="flex flex-wrap items-center gap-2 border-b px-4 py-2 md:px-6">
        <div className="relative min-w-40 flex-1 sm:max-w-64">
          <SearchIcon aria-hidden className="pointer-events-none absolute top-1/2 left-2 size-3.5 -translate-y-1/2 text-muted-foreground" />
          <Input type="search" value={busca} onChange={(e) => setBusca(e.target.value)} placeholder={t.buscar} aria-label={t.buscar}
            className="h-8 bg-card pl-7 text-xs" />
        </div>
        <NativeSelect className="rounded-lg bg-card" value={responsavel} aria-label={t.todosResponsaveis} onChange={(e) => setResponsavel(e.target.value)}>
          <option value="">{t.todosResponsaveis}</option>
          {responsaveis.map((r) => <option key={r || "-"} value={r || "-"}>{r || t.semResponsavel}</option>)}
        </NativeSelect>
        {tipos.length > 1 && (
          <NativeSelect className="rounded-lg bg-card" value={tipo} aria-label={t.todosTipos} onChange={(e) => setTipo(e.target.value)}>
            <option value="">{t.todosTipos}</option>
            {tipos.map((x) => <option key={x} value={x}>{x}</option>)}
          </NativeSelect>
        )}
        {filtrando && (
          <Button variant="ghost" size="sm" onClick={() => { setBusca(""); setResponsavel(""); setTipo(""); }}><XIcon />{t.limpar}</Button>
        )}
        <span className="ml-auto hidden text-[11.5px] text-muted-foreground lg:inline">{t.arraste}</span>
      </div>

      <div className="flex min-h-0 flex-1 snap-x snap-mandatory gap-3 overflow-x-auto p-3 md:p-6 xl:grid xl:snap-none xl:auto-cols-fr xl:grid-flow-col">
        {isPending && [0, 1, 2, 3].map((i) => <Skeleton key={i} className="h-40 w-[82vw] max-w-72 flex-none md:w-64 xl:w-auto xl:max-w-none" />)}
        {colunas.map((c, i) => (
          <Coluna key={c.id} coluna={c} anterior={colunas[i - 1]} proxima={colunas[i + 1]}
            mover={(chave, coluna) => mover.mutate({ chave, coluna })} irSala={irSala} abrindo={abrindo ?? null} />
        ))}
      </div>
    </>
  );
}

/** Aba Quadro: com o Jira ligado mostra o board dele; as tarefas antigas do relay ficam a um clique. */
export default function Quadro(props: { sala: string; eu: string; admin: boolean; abrir?: number | null }) {
  const { data: cfg, isPending } = useConfigJira();
  // Vindo da busca (Ctrl+K) com uma tarefa do relay: mostra o quadro do relay.
  const [fonte, setFonte] = useState<Fonte>(() => (props.abrir ? "relay" : ler(FONTE) === "relay" ? "relay" : "jira"));
  const [pedida, setPedida] = useState(props.abrir);
  if (props.abrir !== pedida) { setPedida(props.abrir); if (props.abrir) setFonte("relay"); }
  const escolher = (f: Fonte) => { setFonte(f); gravar(FONTE, f); };

  if (isPending) return <div className="flex-1" />;
  if (!cfg?.ligado) return <Suspense fallback={<div className="flex-1" />}><QuadroRelay {...props} /></Suspense>;
  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div role="tablist" aria-label={t.fonte} className="flex gap-1 border-b px-4 pt-2 md:px-6">
        {(["jira", "relay"] as const).map((f) => (
          <button key={f} type="button" role="tab" aria-selected={fonte === f} onClick={() => escolher(f)}
            className={cn("-mb-px border-b-2 px-2 pb-1.5 text-[13px] transition-colors focus-visible:outline-2 focus-visible:outline-ring",
              fonte === f ? "border-primary font-medium text-foreground" : "border-transparent text-muted-foreground hover:text-foreground")}>
            {f === "jira" ? t.fonteJira : t.fonteRelay}
          </button>
        ))}
      </div>
      {fonte === "jira" ? <QuadroJira /> : <Suspense fallback={<div className="flex-1" />}><QuadroRelay {...props} /></Suspense>}
    </div>
  );
}
