import { useQueries } from "@tanstack/react-query";
import { Link } from "@tanstack/react-router";
import { HashIcon, LockIcon } from "lucide-react";
import type { ReactNode } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { useAgentes } from "@/features/agentes/useAgentes";
import { useSessao } from "@/features/auth/sessao";
import { useCasca } from "@/features/casca/contexto";
import { FaixaChamada } from "@/features/chamadas/Chamada";
import type { Status } from "@/features/equipe/api";
import { formatarPrazo } from "@/features/equipe/prazo";
import { AvatarPessoa } from "@/features/identidade/AvatarPessoa";
import { useIdentidades } from "@/features/identidade/identidade";
import { consultaPrevia, useEsperam, type ItemEspera } from "@/features/inicio/useEsperam";
import { useDecidirFato } from "@/features/memoria/api";
import { usePilha, type ItemPilha } from "@/features/perfil/Pilha";
import { fazendoO } from "@/features/presenca/status";
import { ListaCanais } from "@/features/salas/ListaCanais";
import { MenuUsuario } from "@/features/salas/MenuUsuario";
import { SeletorEspaco } from "@/features/salas/SeletorEspaco";
import { useSalas, useSalasPorEspaco } from "@/features/salas/useSalas";
import { cn } from "@/lib/utils";
import { api } from "@/shared/api/cliente";
import { haQuanto, resumo } from "@/shared/lib/formato";
import { textos } from "@/shared/lib/textos";
import { rotaInicio } from "../router";

const t = textos.inicio;
const tc = textos.casca;
const LINHA = "flex min-h-11 items-center gap-3 border-t py-3 transition-colors hover:text-primary";
const fmtDia = new Intl.DateTimeFormat("pt-BR", { weekday: "long", day: "numeric", month: "long" });
const hoje = (): string => { const d = fmtDia.format(new Date()); return d.charAt(0).toUpperCase() + d.slice(1).replace("-feira", ""); };

function Secao({ titulo, acao, className, children }: { titulo: string; acao?: ReactNode; className?: string; children: ReactNode }) {
  return (
    <section className={cn("min-w-0", className)}>
      <div className="mb-2.5 flex items-baseline justify-between gap-3"><h2 className="text-base font-semibold">{titulo}</h2>{acao}</div>
      {children}
    </section>
  );
}

const Vazio = ({ children }: { children: string }) => <p className="border-t py-3 text-muted-foreground">{children}</p>;

/** Início, Tarefas e (no celular) Canais: o mesmo endereço, com `?ver=`. */
export function RotaInicio() {
  const { ver } = rotaInicio.useSearch();
  const { nome } = useSessao();
  const { espaco } = useCasca();
  const titulo = ver === "tarefas" ? tc.tarefas : ver === "canais" ? tc.canais : tc.inicio;
  return (
    <>
      <FaixaChamada salaAtual="" />
      <main className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto grid w-full max-w-[1180px] grid-cols-[minmax(0,1fr)] gap-6 px-4 pt-[calc(1.25rem+env(safe-area-inset-top))] pb-8 md:gap-8 md:px-10 md:pt-8 md:pb-12">
          <header className="flex items-center gap-3">
            <div className="min-w-0 flex-1">
              <h1 className="text-[26px] leading-8 font-semibold tracking-[-0.01em]">{titulo}</h1>
              <p className="truncate text-[15px] text-muted-foreground"><span className="md:hidden">{espaco?.nome ?? hoje()}</span><span className="hidden md:inline">{hoje()}</span></p>
            </div>
            <div className="md:hidden">
              <MenuUsuario lado="bottom" gatilho={<button type="button" aria-label={tc.conta} className="grid size-11 place-items-center rounded-lg" />}>
                <AvatarPessoa nome={nome} tamanho={40} />
              </MenuUsuario>
            </div>
          </header>
          {ver === "tarefas" ? <MinhasTarefas /> : ver === "canais" ? (
            <div className="grid gap-4"><SeletorEspaco className="-mx-2 w-[calc(100%+1rem)]" /><nav aria-label={tc.canais} className="-mx-2.5"><ListaCanais grande /></nav></div>
          ) : <Painel />}
        </div>
      </main>
    </>
  );
}

function Painel() {
  return (
    <>
      <EsperamVoce />
      <div className="grid gap-x-12 gap-y-7 grid-cols-[minmax(0,1fr)] lg:grid-cols-[minmax(0,3fr)_minmax(0,2fr)]">
        <div className="grid min-w-0 content-start gap-7 md:gap-8"><AgentesTrabalhando /><SuasTarefas /></div>
        <Novidades />
      </div>
    </>
  );
}

function CartaoEspera({ item }: { item: ItemEspera }) {
  const decidir = useDecidirFato(item.sala.sala);
  const canal = item.sala.titulo ?? item.sala.sala;
  const quando = haQuanto(item.ms);
  const autor = item.tipo === "mensagem" ? item.mensagem.de : item.fato.autor;
  const params = { sala: item.sala.sala };
  return (
    <li className="flex flex-wrap items-center gap-x-3.5 gap-y-3 rounded-xl border bg-card p-4">
      <AvatarPessoa nome={autor} tamanho={40} />
      <div className="min-w-0 flex-[1_1_220px]">
        {item.tipo === "mensagem" ? (
          <>
            <p className="line-clamp-2 text-base leading-[22px] font-semibold [overflow-wrap:anywhere]">{resumo(item.mensagem.texto, 180)}</p>
            <p className="truncate text-muted-foreground">{t.em(autor, canal, quando)}</p>
          </>
        ) : (
          <>
            <p className="line-clamp-2 text-base leading-[22px] font-semibold [overflow-wrap:anywhere]">{t.guardar(`${item.fato.sujeito} ${item.fato.predicado} ${item.fato.objeto}`)}</p>
            <p className="truncate text-muted-foreground">{t.propos(autor, canal, quando)}</p>
          </>
        )}
      </div>
      <div className="flex w-full flex-wrap gap-2 sm:w-auto">
        {item.tipo === "mensagem" ? (
          <>
            <Button className="h-11 px-3.5 sm:order-2 md:h-9" render={<Link to="/s/$sala" params={params} search={{ msg: item.mensagem.id, responder: item.mensagem.id }} />} nativeButton={false}>{t.responder}</Button>
            <Button variant="outline" className="h-11 px-3.5 sm:order-1 md:h-9" render={<Link to="/s/$sala" params={params} search={{ msg: item.mensagem.id }} />} nativeButton={false}>{t.ver}</Button>
          </>
        ) : (
          <>
            <Button className="h-11 px-3.5 sm:order-2 md:h-9" disabled={decidir.isPending} onClick={() => decidir.mutate({ id: item.fato.id, acao: "confirmar" })}>{t.confirmar}</Button>
            <Button variant="outline" className="h-11 px-3.5 sm:order-1 md:h-9" disabled={decidir.isPending} onClick={() => decidir.mutate({ id: item.fato.id, acao: "rejeitar" })}>{t.recusar}</Button>
          </>
        )}
      </div>
    </li>
  );
}

function EsperamVoce() {
  const { itens, carregando } = useEsperam();
  return (
    <Secao titulo={t.esperam}>
      {carregando ? <Skeleton className="h-19 rounded-xl" />
        : itens.length === 0 ? <Vazio>{t.nadaEspera}</Vazio>
        : <ul className="grid grid-cols-[minmax(0,1fr)] gap-2.5">{itens.map((x) => <CartaoEspera key={x.chave} item={x} />)}</ul>}
    </Secao>
  );
}

const MAX_TRABALHANDO = 8;

/** Agentes no ar com uma tarefa em "fazendo"; sem tarefa, só os que dizem estar trabalhando. */
function AgentesTrabalhando() {
  const { data: agentes, isPending } = useAgentes();
  const { data: salas } = useSalas();
  const identidade = useIdentidades();
  const online = (agentes ?? []).filter((a) => a.online && identidade(a.nome).ia).slice(0, MAX_TRABALHANDO);
  const pilhas = useQueries({
    queries: online.map((a) => ({
      queryKey: ["pilha", a.nome],
      queryFn: ({ signal }: { signal: AbortSignal }) => api<{ agente: string; itens: ItemPilha[] }>(`/pilha?${new URLSearchParams({ agente: a.nome })}`, { sinal: signal }),
      staleTime: 30_000,
    })),
    combine: (rs) => rs.map((r) => r.data?.itens),
  });
  const linhas = online.flatMap((a, i) => {
    const tarefa = pilhas[i]?.find((x) => x.status === "fazendo");
    return tarefa || a.status?.atividade ? [{ a, tarefa }] : [];
  });
  const canal = (s: string) => salas?.find((x) => x.sala === s)?.titulo ?? s;
  return (
    <Secao titulo={t.trabalhando}>
      {isPending ? <Skeleton className="h-14" /> : linhas.length === 0 ? <Vazio>{t.ninguemTrabalha}</Vazio> : (
        <ul>
          {linhas.map(({ a, tarefa }) => {
            const corpo = (
              <>
                <AvatarPessoa nome={a.nome} tamanho={32} />
                <span className="grid min-w-0 flex-1">
                  <span className="truncate font-medium">{tarefa?.titulo ?? t.semTarefa}</span>
                  <span className="truncate text-[13px] text-muted-foreground">{a.apelido ?? a.nome}{tarefa ? `, #${canal(tarefa.sala)}` : `, ${fazendoO(a)}`}</span>
                </span>
                {tarefa && <span className="flex-none text-[13px] text-muted-foreground tabular-nums">{haQuanto(Date.parse(tarefa.atualizado_em))}</span>}
              </>
            );
            return (
              <li key={a.nome}>
                {tarefa ? <Link to="/s/$sala" params={{ sala: tarefa.sala }} search={{ aba: "quadro", tarefa: tarefa.id }} className={LINHA}>{corpo}</Link>
                  : <div className={cn(LINHA, "hover:text-inherit")}>{corpo}</div>}
              </li>
            );
          })}
        </ul>
      )}
    </Secao>
  );
}

function Novidades() {
  const { espaco } = useCasca();
  const { grupos, isPending } = useSalasPorEspaco(null);
  const salas = ((grupos.find((g) => g.id === espaco?.id) ?? grupos[0])?.salas ?? [])
    .filter((s) => s.total > 0)
    .sort((a, b) => Number((b.nao_lidas ?? 0) > 0) - Number((a.nao_lidas ?? 0) > 0) || (b.ultimo_id ?? 0) - (a.ultimo_id ?? 0))
    .slice(0, 6);
  const previas = useQueries({ queries: salas.map(consultaPrevia), combine: (rs) => rs.map((r) => r.data?.at(-1)) });
  return (
    <Secao titulo={t.novidades}>
      {isPending ? <Skeleton className="h-14" /> : salas.length === 0 ? <Vazio>{t.semCanais}</Vazio> : (
        <ul>
          {salas.map((s, i) => {
            const m = previas[i];
            const novas = s.nao_lidas ?? 0;
            const Icone = s.tipo === "privado" ? LockIcon : HashIcon;
            return (
              <li key={s.sala}>
                <Link to="/s/$sala" params={{ sala: s.sala }} search={{}} className={LINHA}>
                  <Icone aria-hidden className="size-4.5 flex-none text-muted-foreground" />
                  <span className="grid min-w-0 flex-1">
                    <span className={cn("truncate", novas > 0 ? "font-semibold" : "font-medium")}>{s.titulo ?? s.sala}</span>
                    <span className="truncate text-[13px] text-muted-foreground">{m ? `${m.de === "relay" ? "" : `${m.de}: `}${resumo(m.texto, 90)}` : " "}</span>
                  </span>
                  <span className={cn("flex-none text-[13px]", novas > 0 ? "font-semibold text-primary" : "text-muted-foreground")}>
                    {s.mencoes ? t.mencoes(s.mencoes) : novas > 0 ? t.novas(novas) : t.lida}
                  </span>
                </Link>
              </li>
            );
          })}
        </ul>
      )}
    </Secao>
  );
}

function LinhaTarefa({ x, comStatus }: { x: ItemPilha; comStatus?: boolean }) {
  const { data: salas } = useSalas();
  const prazo = x.prazo ? formatarPrazo(x.prazo, false) : null;
  return (
    <Link to="/s/$sala" params={{ sala: x.sala }} search={{ aba: "quadro", tarefa: x.id }} className={LINHA}>
      <span className="grid min-w-0 flex-1">
        <span className="truncate font-medium">{x.titulo}</span>
        <span className="truncate text-[13px] text-muted-foreground">#{salas?.find((s) => s.sala === x.sala)?.titulo ?? x.sala}{comStatus ? `, ${textos.equipe.colunas[x.status].toLowerCase()}` : ""}</span>
      </span>
      {(x.prioridade === "urgente" || x.prioridade === "alta") && <Badge variant="outline" className={cn(x.prioridade === "urgente" && "border-destructive/50 text-destructive")}>{textos.equipe.prioridades[x.prioridade]}</Badge>}
      {prazo && <span className={cn("flex-none text-[13px]", prazo.vencida ? "font-semibold text-destructive" : "text-muted-foreground")}>{prazo.texto}</span>}
    </Link>
  );
}

function SuasTarefas() {
  const { nome } = useSessao();
  const { data } = usePilha(nome || null);
  const itens = data?.itens ?? [];
  if (!itens.length) return null;
  return (
    <Secao titulo={t.suasTarefas} acao={<Link to="/" search={{ ver: "tarefas" }} className="text-[13px] font-medium text-primary underline-offset-2 hover:underline">{t.verTodas}</Link>}>
      <ul>{itens.slice(0, 4).map((x) => <li key={x.id}><LinhaTarefa x={x} comStatus /></li>)}</ul>
    </Secao>
  );
}

const ORDEM: readonly Status[] = ["fazendo", "revisao", "a_fazer"];

function MinhasTarefas() {
  const { nome } = useSessao();
  const { data, isPending } = usePilha(nome || null);
  const itens = data?.itens ?? [];
  if (isPending) return <Skeleton className="h-40" />;
  if (!itens.length) return <Vazio>{t.semTarefas}</Vazio>;
  return (
    <div className="grid max-w-[760px] gap-7">
      {ORDEM.map((s) => {
        const dela = itens.filter((x) => x.status === s);
        return dela.length > 0 && (
          <Secao key={s} titulo={textos.equipe.colunas[s]}><ul>{dela.map((x) => <li key={x.id}><LinhaTarefa x={x} /></li>)}</ul></Secao>
        );
      })}
    </div>
  );
}
