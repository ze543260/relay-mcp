import { ChevronDownIcon, LayoutGridIcon, LoaderIcon, MessageSquareIcon, Minimize2Icon, MonitorUpIcon, PanelRightCloseIcon, UserPlusIcon } from "lucide-react";
import { type ReactNode, useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Sheet, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import { useSidebar } from "@/components/ui/sidebar";
import { cn } from "@/lib/utils";
import { gravar, ler } from "@/shared/lib/armazenamento";
import { haQuanto } from "@/shared/lib/formato";
import { Controles, OpcoesCelular } from "./Controles";
import { useChamada } from "./api";
import { type EstadoChamada, type PessoaNaChamada, useEstadoChamada } from "./estado";
import { type Fonte, fontesDe, Ladrilho } from "./Ladrilho";
import { textosChamada as t } from "./textos";
import { BotaoTranscricao, FaixaTranscricao } from "./Transcricao";
import { type ModoPalco, mudarVista, useVista } from "./vista";

const CHAVE_CONVERSA = "relay-palco-conversa";

/** Quem falou por último (sem contar eu): segura o destaque nas pausas, em vez de pular a cada silêncio. */
export function useUltimaVoz(pessoas: PessoaNaChamada[]): string | null {
  const [ultima, setUltima] = useState<string | null>(null);
  const falando = pessoas.filter((p) => p.falando && !p.eu).map((p) => p.identidade);
  const nova = falando[0];
  if (nova && ultima !== nova && !falando.includes(ultima ?? "")) setUltima(nova);
  return ultima;
}

/** "conectando", ou quantas pessoas e há quanto tempo. O início é a entrada mais antiga de quem ainda está (0 = ainda entrando). */
export function useStatusChamada(ch: EstadoChamada): string {
  const { data } = useChamada(ch.sala ?? "", ch.sala !== null);
  const [, tique] = useState(0);
  useEffect(() => {
    const id = setInterval(() => tique((n) => n + 1), 30_000);
    return () => clearInterval(id);
  }, []);
  if (ch.fase === "conectando") return t.conectando;
  if (ch.fase === "reconectando") return t.reconectando;
  const pessoas = t.pessoas(ch.pessoas.length);
  const desde = Math.min(...(data?.participantes ?? []).filter((p) => p.desde > 0).map((p) => p.desde * 1000));
  return Number.isFinite(desde) && Date.now() - desde >= 60_000 ? `${pessoas}, há ${haQuanto(desde)}` : pessoas;
}

/** Colunas que deixam os quadros mais próximos de 16:9 numa área larga. */
const colunas = (n: number) => (n <= 1 ? 1 : n <= 4 ? 2 : n <= 9 ? 3 : 4);

function Grade({ fontes, destacar }: { fontes: Fonte[]; destacar: (f: Fonte) => () => void }) {
  // Com uma ou duas pessoas, a minha imagem flutua num canto e as delas ficam com o espaço todo.
  const outras = fontes.filter((f) => !f.pessoa.eu);
  const eu = fontes.find((f) => f.pessoa.eu && f.tipo === "pessoa");
  const flutua = !!eu && outras.length > 0 && outras.length <= 2 && fontes.length === outras.length + 1;
  const naGrade = flutua ? outras : fontes;
  // Cada quadro ocupa duas colunas: assim a última linha, se incompleta, fica centralizada.
  const cols = colunas(naGrade.length);
  const sobra = naGrade.length % cols;
  return (
    <div className="relative hidden min-h-0 flex-1 md:block">
      <ul aria-label={t.quemEsta} className="grid h-full auto-rows-[minmax(9rem,1fr)] gap-2.5 overflow-y-auto" style={{ gridTemplateColumns: `repeat(${cols * 2}, minmax(0, 1fr))` }}>
        {naGrade.map((f, i) => (
          <Ladrilho key={f.chave} fonte={f} avatar={96} aoDestacar={destacar(f)} style={{ gridColumn: sobra > 0 && i === naGrade.length - sobra ? `${1 + cols - sobra} / span 2` : "span 2" }} />
        ))}
      </ul>
      {flutua && (
        <ul aria-label={t.voce} className="absolute right-3 bottom-3 w-[clamp(9rem,20%,14rem)]">
          <Ladrilho fonte={eu} avatar={48} className={cn("aspect-video bg-card shadow-lg", !eu.pessoa.falando && "border-borda-forte")} />
        </ul>
      )}
    </div>
  );
}

function Destaque({ fontes, principal, destacar }: { fontes: Fonte[]; principal: Fonte; destacar: (f: Fonte) => () => void }) {
  const resto = fontes.filter((f) => f !== principal);
  return (
    <div className="hidden min-h-0 flex-1 flex-col gap-2.5 md:flex">
      <ul aria-label={t.destaque} className="grid min-h-0 flex-1"><Ladrilho key={principal.chave} fonte={principal} avatar={120} className="border-borda" /></ul>
      {resto.length > 0 && (
        <ul aria-label={t.quemEsta} className="flex h-[clamp(6.5rem,17vh,10rem)] flex-none gap-2.5 overflow-x-auto">
          {resto.map((f) => <Ladrilho key={f.chave} fonte={f} avatar={52} className="min-w-44 flex-1" aoDestacar={destacar(f)} />)}
        </ul>
      )}
    </div>
  );
}

/** Celular: o destaque em cima e os outros em duas colunas, com rolagem. */
function Coluna({ fontes, principal, destacar }: { fontes: Fonte[]; principal: Fonte; destacar: (f: Fonte) => () => void }) {
  const resto = fontes.filter((f) => f !== principal);
  return (
    <ul aria-label={t.quemEsta} className="grid min-h-0 flex-1 auto-rows-[minmax(8.5rem,1fr)] grid-cols-2 gap-2 overflow-y-auto md:hidden">
      <Ladrilho key={principal.chave} fonte={principal} avatar={88} className="col-span-2" />
      {resto.map((f, i) => (
        <Ladrilho key={f.chave} fonte={f} avatar={56} aoDestacar={destacar(f)} className={cn(i === 0 && resto.length % 2 === 1 && "col-span-2")} />
      ))}
    </ul>
  );
}

function SeletorModo({ modo }: { modo: ModoPalco }) {
  return (
    <div role="group" aria-label={t.disposicao} className="hidden rounded-xl bg-muted p-1 md:flex">
      {([["palco", MonitorUpIcon, t.palco], ["grade", LayoutGridIcon, t.grade]] as const).map(([id, Icone, rotulo]) => (
        <button key={id} type="button" aria-pressed={modo === id} onClick={() => mudarVista({ modo: id, foco: null })}
          className={cn("inline-flex min-h-8 items-center gap-2 rounded-lg px-3 text-[13px] transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring",
            modo === id ? "bg-card font-semibold shadow-xs" : "font-medium text-muted-foreground hover:text-foreground")}>
          <Icone aria-hidden className="size-4" />{rotulo}
        </button>
      ))}
    </div>
  );
}

/**
 * A chamada ocupando o canal: telas e pessoas no centro, controles embaixo e a conversa do canal ao lado.
 * `mostrarConversa` muda quando algo pede a conversa (um link para uma mensagem, uma resposta).
 */
export function Palco({ titulo, novas, aoLado, mostrarConversa, conversa }: {
  titulo: string; novas: number; aoLado: boolean; mostrarConversa: number | undefined; conversa: ReactNode;
}) {
  const ch = useEstadoChamada();
  const vista = useVista();
  const status = useStatusChamada(ch);
  const voz = useUltimaVoz(ch.pessoas);
  const [conversaFixa, setConversaFixa] = useState(() => ler(CHAVE_CONVERSA) !== "0");
  const [conversaPorCima, setConversaPorCima] = useState(false);
  const fixar = (v: boolean) => { gravar(CHAVE_CONVERSA, v ? "1" : "0"); setConversaFixa(v); };
  const abrirConversa = () => (aoLado ? fixar(true) : setConversaPorCima(true));
  useEffect(() => {
    if (mostrarConversa === undefined) return;
    if (aoLado) setConversaFixa(true);
    else setConversaPorCima(true);
  }, [mostrarConversa, aoLado]);

  useEffect(() => {
    mudarVista({ visivel: true });
    return () => mudarVista({ visivel: false });
  }, []);
  // A barra lateral vira trilho enquanto o palco está aberto, e volta como estava.
  const { open, setOpen } = useSidebar();
  const barra = useRef({ open, setOpen });
  useEffect(() => { barra.current.setOpen = setOpen; }, [setOpen]);
  useEffect(() => {
    const { current: b } = barra;
    b.setOpen(false);
    return () => b.setOpen(b.open);
  }, []);

  const fontes = fontesDe(ch);
  const telaDeAlguem = fontes.find((f) => f.tipo === "tela" && !f.pessoa.eu);
  const modo: ModoPalco = vista.modo ?? (telaDeAlguem ? "palco" : "grade");
  const principal = fontes.find((f) => f.chave === vista.foco) ?? telaDeAlguem ?? fontes.find((f) => f.chave === `pessoa:${voz}`)
    ?? fontes.find((f) => f.tipo === "pessoa") ?? fontes[0];
  const destacar = (f: Fonte) => () => mudarVista({ modo: "palco", foco: f.chave });
  const sozinho = ch.pessoas.length === 1;

  return (
    <div className="flex min-h-0 flex-1">
      <section aria-label={t.regiao} className="flex min-w-0 flex-1 flex-col gap-2 px-2 pt-[env(safe-area-inset-top)] pb-[calc(0.5rem+env(safe-area-inset-bottom))] md:gap-3 md:px-5 md:pt-3 md:pb-4">
        <header className="flex min-h-14 flex-none items-center gap-1 md:min-h-12 md:gap-2">
          <Button variant="ghost" size="icon" className="size-11 text-muted-foreground md:hidden" aria-label={t.minimizar} onClick={() => mudarVista({ aberta: false })}>
            <ChevronDownIcon className="size-5" />
          </Button>
          <div className="min-w-0 flex-1">
            <h1 className="truncate text-[17px] leading-6 font-semibold md:text-lg">{t.em(titulo)}</h1>
            <p aria-live="polite" className="truncate text-[13px] text-muted-foreground md:text-sm">{status}</p>
          </div>
          <span className="flex md:hidden"><BotaoTranscricao compacto /><OpcoesCelular /></span>
          <SeletorModo modo={modo} />
          {!(aoLado && conversaFixa) && (
            <Button variant="outline" className="hidden h-10 md:inline-flex" onClick={abrirConversa}>
              <MessageSquareIcon /> {t.curtos.conversa}
              {novas > 0 && <span aria-label={t.conversaNovas(novas)} className="grid h-5 min-w-5 place-items-center rounded-full bg-primary px-1.5 text-xs font-semibold text-primary-foreground tabular-nums">{novas}</span>}
            </Button>
          )}
          <Button variant="outline" className="hidden h-10 md:inline-flex" onClick={() => mudarVista({ aberta: false })}><Minimize2Icon /> {t.minimizar}</Button>
        </header>
        <FaixaTranscricao />
        {!principal ? (
          <p className="grid flex-1 place-items-center text-muted-foreground"><span className="flex items-center gap-2"><LoaderIcon aria-hidden className="size-4 animate-spin" />{t.conectando}</span></p>
        ) : (
          <>
            {modo === "grade" ? <Grade fontes={fontes} destacar={destacar} /> : <Destaque fontes={fontes} principal={principal} destacar={destacar} />}
            <Coluna fontes={fontes} principal={principal} destacar={destacar} />
          </>
        )}
        {sozinho && <p className="flex flex-none items-center justify-center gap-2 text-center text-[13px] text-muted-foreground"><UserPlusIcon aria-hidden className="size-4 flex-none" />{t.sozinho(titulo)}</p>}
        <Controles ch={ch} sala={ch.sala ?? ""} novas={novas} abrirConversa={abrirConversa} />
      </section>
      {aoLado && conversaFixa && (
        <aside aria-label={t.conversa} className="flex w-[clamp(21rem,24vw,24rem)] flex-none flex-col border-l bg-card">
          <div className="flex min-h-15 flex-none items-center justify-between border-b pr-2.5 pl-5">
            <h2 className="font-semibold">{t.conversa}</h2>
            <Button variant="ghost" size="icon" className="size-9 text-muted-foreground" aria-label={t.esconderConversa} title={t.esconderConversa} onClick={() => fixar(false)}><PanelRightCloseIcon className="size-4.5" /></Button>
          </div>
          {conversa}
        </aside>
      )}
      <Sheet open={!aoLado && conversaPorCima} onOpenChange={setConversaPorCima}>
        <SheetContent side="right" className="w-full gap-0 bg-card pt-[env(safe-area-inset-top)] pb-[env(safe-area-inset-bottom)] data-[side=right]:w-full md:data-[side=right]:w-[24rem]">
          <SheetHeader className="border-b"><SheetTitle className="text-base">{t.conversa}</SheetTitle></SheetHeader>
          {conversa}
        </SheetContent>
      </Sheet>
    </div>
  );
}
