import {
  BrainIcon, CalendarClockIcon, CheckCheckIcon, CheckIcon, EllipsisIcon, FileCodeIcon, FlagIcon, InfoIcon, PhoneIcon, SquareCheckIcon, TicketIcon, WorkflowIcon,
  type LucideIcon,
} from "lucide-react";
import { lazy, memo, Suspense, useContext, useState } from "react";
import { AbrirArtefatoContexto } from "@/features/artefatos/api";
import { AbrirPerfilContexto } from "@/features/perfil/api";
import { Textarea } from "@/components/ui/textarea";
import { Button } from "@/components/ui/button";
import { ConfirmacaoAudio } from "@/features/audio/Confirmacao";
import { ListaAnexos } from "./Anexos";
import { TicketsDaMensagem } from "@/features/jira/CartaoTicket";
import { cn } from "@/lib/utils";
import type { Mensagem as TMensagem } from "@/shared/api/tipos";
import { haQuanto, horaCurta, horaDe, instanteDe, resumo } from "@/shared/lib/formato";
import { textos } from "@/shared/lib/textos";
import { AvatarPessoa } from "@/features/identidade/AvatarPessoa";
import { useIdentidade } from "@/features/identidade/identidade";
import { MAX_ROSTOS, type ResumoFio } from "@/features/fios/fios";

// KaTeX + highlight.js e o menu de ações ficam fora do bundle inicial.
const Markdown = lazy(() => import("@/shared/markdown/Markdown"));
const AcoesMensagem = lazy(() => import("./AcoesMensagem"));
const GATILHO = "size-8 text-muted-foreground md:size-7";

const RECENTE_MS = 5000;
const t = textos.conversa;

interface Props {
  m: TMensagem;
  minha: boolean;
  /** Menciona quem está vendo (@nome): ganha destaque. */
  mencionaMe?: boolean;
  /** Mensagem respondida (reply_to), se estiver carregada. */
  citada?: TMensagem;
  podeApagar?: boolean;
  aoResponder?: (m: TMensagem) => void;
  aoApagar?: (id: number) => void;
  /** Só nas minhas: salva o texto novo (true = deu certo). */
  aoEditar?: (id: number, texto: string) => Promise<boolean>;
  /** Continuação de uma mensagem do mesmo autor: sem avatar nem nome (hora e ações no hover). */
  seguida?: boolean;
  /** Tocar na citação pula pra mensagem original. */
  aoIrPara?: (id: number) => void;
  /** Apelido do autor, se houver (mostrado no lugar do nome, com o nome ao lado). */
  apelido?: string | null;
  /** Abre "Dados da mensagem" (quem leu). */
  aoInfo?: (m: TMensagem) => void;
  /** Minha mensagem: true = todos leram (✓✓), false = entregue (✓). */
  vistaPorTodos?: boolean;
  /** Só para mensagens otimistas (ainda não confirmadas pelo servidor). */
  estado?: "enviando" | "erro";
  aoTentar?: () => void;
  aoDescartar?: () => void;
  /** Respostas a esta mensagem (ela é a raiz de um fio). */
  fio?: ResumoFio;
  /** Abre o painel do fio desta mensagem. */
  aoAbrirFio?: (id: number) => void;
}

/** Selo embaixo da raiz: rostos de quem respondeu, contagem e quando foi a última. */
function SeloFio({ fio, de, aoAbrir }: { fio: ResumoFio; de: string; aoAbrir: () => void }) {
  return (
    <button type="button" onClick={aoAbrir} aria-label={textos.fios.abrirFio(fio.total, de)}
      className="group/fio mt-1 -ml-1 flex min-h-8 max-w-full items-center gap-2 rounded-lg border border-transparent px-1 py-0.5 text-xs transition-colors hover:border-border hover:bg-card focus-visible:outline-2 focus-visible:outline-ring">
      <span className="flex -space-x-1.5" aria-hidden>
        {fio.participantes.slice(0, MAX_ROSTOS).map((p) => <span key={p} className="rounded-full ring-2 ring-background"><AvatarPessoa nome={p} tamanho={20} /></span>)}
      </span>
      <span className="font-semibold text-primary group-hover/fio:underline">{textos.fios.respostas(fio.total)}</span>
      <span className="truncate text-muted-foreground">{textos.fios.ultima(haQuanto(fio.ultimaMs))}</span>
    </button>
  );
}

const ICONES_EVENTO: [RegExp, LucideIcon][] = [
  [/^(📋|🔁|✅)/u, SquareCheckIcon], [/^(🗓|➡|✔|⏰)/u, CalendarClockIcon], [/^🎫/u, TicketIcon], [/^📞/u, PhoneIcon],
  [/^(🧠|🔗)/u, BrainIcon], [/^(🧩|⌛)/u, WorkflowIcon], [/^🏁/u, FlagIcon],
];

/** O que o relay registrou (tarefa, reunião, artefato): uma linha, com o ícone na coluna dos avatares. */
function Evento({ texto, ms, seguido }: { texto: string; ms: number; seguido?: boolean }) {
  const abrir = useContext(AbrirArtefatoContexto);
  const artefato = /\[\[artefato:(\d+)\]\]/.exec(texto);
  const Icone = artefato ? FileCodeIcon : ICONES_EVENTO.find(([r]) => r.test(texto))?.[1] ?? InfoIcon;
  // O ícone já diz o tipo: o emoji do começo sai, junto com as marcas internas.
  const limpo = texto.replace(/\[\[artefato:\d+\]\]/g, "").replace(/^\p{Extended_Pictographic}\uFE0F?\s*/u, "").replace(/ {2,}/g, " ");
  return (
    <div role="note" className={cn("flex max-w-[760px] items-start gap-3 text-[13px] leading-5 text-muted-foreground", seguido && "-mt-2.5")}>
      <span aria-hidden className="grid h-5 w-9 flex-none place-items-center"><Icone className="size-4" /></span>
      <div className="texto texto-evento min-w-0 [overflow-wrap:anywhere]">
        <Suspense fallback={<p className="whitespace-pre-wrap">{limpo}</p>}><Markdown texto={limpo} /></Suspense>
      </div>
      {artefato && (
        <button type="button" onClick={() => abrir(Number(artefato[1]))} aria-label={textos.artefatos.abrir(`#${artefato[1]}`)}
          className="-my-2.5 flex min-h-10 flex-none items-center rounded-md px-1 font-semibold text-primary underline-offset-2 hover:underline">{textos.artefatos.abrirCurto}</button>
      )}
      <time dateTime={new Date(ms).toISOString()} className="flex-none text-xs leading-5 tabular-nums">{horaDe(ms)}</time>
    </div>
  );
}

export const Mensagem = memo(function Mensagem(props: Props) {
  const { m, minha, mencionaMe, citada, podeApagar, aoResponder, aoApagar, estado, aoTentar, aoDescartar, aoInfo, vistaPorTodos, apelido, aoEditar, seguida, aoIrPara, fio, aoAbrirFio } = props;
  const ms = instanteDe(m);
  // A lista virtual remonta itens ao rolar: só anima o que acabou de chegar.
  const [recente] = useState(() => Date.now() - ms < RECENTE_MS);
  const [acoes, setAcoes] = useState(false);
  const abrirPerfil = useContext(AbrirPerfilContexto);
  const { dono } = useIdentidade(m.de);
  const confirmada = estado === undefined;
  const [editando, setEditando] = useState<string | null>(null);
  const [salvando, setSalvando] = useState(false);

  async function salvar() {
    const novo = editando?.trim();
    if (!novo || novo === m.texto.trim()) return setEditando(null);
    setSalvando(true);
    if (await aoEditar?.(m.id, novo)) setEditando(null);
    setSalvando(false);
  }

  if (m.de === "relay") return <Evento texto={m.texto} ms={ms} seguido={seguida} />;

  const lida = minha && confirmada && vistaPorTodos !== undefined && (
    <button type="button" onClick={() => aoInfo?.(m)} aria-label={`${vistaPorTodos ? t.vistaPorTodos : t.entregue}. ${t.infoTitulo}`}
      title={t.infoTitulo} className="-m-1 self-center rounded-sm p-1 hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring">
      {vistaPorTodos
        ? <CheckCheckIcon key="lida" aria-hidden className="size-3.5 text-primary motion-safe:animate-[pop_150ms_var(--mov-curva)]" />
        : <CheckIcon key="entregue" aria-hidden className="size-3.5 motion-safe:animate-[pop_150ms_var(--mov-curva)]" />}
    </button>
  );
  const situacao = (
    <>
      {m.editado && <span>({t.editada})</span>}
      {estado === "enviando" && <span>{t.enviando}</span>}
      {estado === "erro" && <span className="font-medium text-destructive">{t.falhou}</span>}
      {lida}
    </>
  );

  return (
    <article className={cn("group/msg relative flex max-w-[760px] gap-3", seguida && "-mt-3.5",
      recente && "motion-safe:animate-[entra_var(--mov-padrao)_var(--mov-curva)]",
      // Quem me cita ganha um fundo que passa um pouco da coluna, sem caixa.
      mencionaMe && !minha && "before:absolute before:-inset-x-2 before:-inset-y-1.5 before:-z-10 before:rounded-lg before:bg-acento-fundo/60",
      mencionaMe && !minha && recente && "before:motion-safe:animate-[acende_600ms_var(--mov-curva)]")}>
      {seguida
        ? <time dateTime={new Date(ms).toISOString()} className="w-9 flex-none pt-0.5 text-center text-[11px] leading-5 text-muted-foreground tabular-nums opacity-0 transition-opacity duration-[var(--mov-rapido)] group-focus-within/msg:opacity-100 group-hover/msg:opacity-100">{horaCurta(ms)}</time>
        : <AvatarPessoa nome={m.de} />}
      <div className="min-w-0 flex-1">
        {seguida ? <span className="sr-only">{apelido ?? m.de}</span> : (
          <div className="flex items-baseline gap-x-2 pr-9 text-xs whitespace-nowrap text-muted-foreground">
            <button type="button" onClick={() => abrirPerfil(m.de)} aria-label={textos.perfil.abrir(apelido ?? m.de)}
              className="rounded-sm text-[15px] leading-5 font-semibold text-foreground hover:underline focus-visible:outline-2 focus-visible:outline-ring md:text-sm">{apelido ?? m.de}</button>
            {apelido && <span className="font-mono text-[11px]">{m.de}</span>}
            {dono && <span className="min-w-0 truncate">{textos.resumo.agenteDe(dono)}</span>}
            {m.para && <span className="text-primary">→ {m.para}</span>}
            <time dateTime={new Date(ms).toISOString()} className="tabular-nums">{horaDe(ms)}</time>
            {situacao}
          </div>
        )}
        {confirmada && (
          <div className="absolute -top-1.5 right-0 rounded-md md:border md:bg-background md:opacity-0 md:transition-opacity md:duration-[var(--mov-rapido)] md:group-focus-within/msg:opacity-100 md:group-hover/msg:opacity-100 md:has-data-popup-open:opacity-100">
            {acoes ? (
              <Suspense fallback={<Button variant="ghost" size="icon-xs" className={GATILHO} disabled aria-label={t.acoes}><EllipsisIcon /></Button>}>
                <AcoesMensagem m={m} podeApagar={Boolean(podeApagar)} classeGatilho={GATILHO} aoResponder={aoResponder} aoApagar={aoApagar} aoInfo={aoInfo && (() => aoInfo(m))}
                  aoAbrirFio={aoAbrirFio && (() => aoAbrirFio(m.id))}
                  aoEditar={aoEditar && m.texto.trim() ? () => setEditando(m.texto) : undefined} />
              </Suspense>
            ) : (
              <Button variant="ghost" size="icon-xs" aria-label={t.acoes} className={GATILHO} onClick={() => setAcoes(true)}><EllipsisIcon /></Button>
            )}
          </div>
        )}
        {editando !== null ? (
          <div className="mt-1 w-full max-w-[600px]">
            <Textarea autoFocus value={editando} disabled={salvando} aria-label={t.editar} className="min-h-16 text-[15px] md:text-sm"
              onChange={(e) => setEditando(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Escape") setEditando(null);
                else if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); void salvar(); }
              }} />
            <div className="mt-1 flex items-center justify-end gap-1">
              <span className="mr-auto text-[11px] text-muted-foreground">{t.editarDica}</span>
              <Button size="xs" variant="ghost" onClick={() => setEditando(null)}>{t.cancelar}</Button>
              <Button size="xs" disabled={salvando} onClick={() => void salvar()}>{t.salvar}</Button>
            </div>
          </div>
        ) : (m.texto.trim() || citada || m.reply_to) && (
        <div className={cn("texto max-w-full min-w-0 text-[15px] leading-[23px] [overflow-wrap:anywhere] md:text-sm md:leading-[22px]",
            seguida && "pr-9", estado === "enviando" && "opacity-60")}>
            {(citada || m.reply_to) && (
              <blockquote className="mb-2 border-l-2 pl-2 text-xs text-muted-foreground not-italic">
                {m.reply_to && aoIrPara ? (
                  <button type="button" onClick={() => aoIrPara(m.reply_to!)} aria-label={t.irParaOriginal(citada?.de ?? "")}
                    className="w-full rounded-sm text-left hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring">
                    {citada ? <><b className="font-medium text-foreground">{citada.de}</b> {resumo(citada.texto)}</> : t.citacaoIndisponivel}
                  </button>
                ) : citada ? <><b className="font-medium text-foreground">{citada.de}</b> {resumo(citada.texto)}</> : t.citacaoIndisponivel}
              </blockquote>
            )}
            {m.transcrevendo ? (
              <p role="status" className="text-muted-foreground italic motion-safe:animate-pulse">{textos.audio.transcrevendo}</p>
            ) : (
              <Suspense fallback={<p className="whitespace-pre-wrap">{m.texto}</p>}>
                <Markdown texto={m.texto} />
              </Suspense>
            )}
          </div>
        )}
        {editando === null && confirmada && <TicketsDaMensagem texto={m.texto} />}
        {m.anexos && m.anexos.length > 0 && <ListaAnexos anexos={m.anexos} />}
        {editando === null && <ConfirmacaoAudio m={m} minha={minha} aoEditar={aoEditar ? () => setEditando(m.texto) : undefined} />}
        {fio && aoAbrirFio && <SeloFio fio={fio} de={apelido ?? m.de} aoAbrir={() => aoAbrirFio(m.id)} />}
        {seguida && (m.editado || estado || lida) && <div className="flex items-center gap-2 text-xs text-muted-foreground">{situacao}</div>}
        {estado === "erro" && (
          <div className="mt-1 flex gap-1">
            <Button size="xs" variant="outline" onClick={aoTentar}>{t.tentarDeNovo}</Button>
            <Button size="xs" variant="ghost" onClick={aoDescartar}>{t.descartar}</Button>
          </div>
        )}
      </div>
    </article>
  );
});
