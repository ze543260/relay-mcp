import { ExternalLinkIcon, LoaderIcon, MessagesSquareIcon, TicketIcon } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { textos } from "@/shared/lib/textos";
import { ticketDaSala, ticketsNoTexto, useConfigJira, useIrParaSalaTicket, useTicket, type Ticket } from "./api";

const t = textos.jira;

// Categoria fixa do Jira → cor do selo (os nomes de status são livres em cada fluxo).
const COR_STATUS: Record<Ticket["categoria"], string> = {
  new: "bg-muted text-muted-foreground",
  indeterminate: "bg-primary/12 text-primary",
  done: "bg-ok/15 text-ok",
  "": "bg-muted text-muted-foreground",
};

function Selo({ ticket }: { ticket: Ticket }) {
  return (
    <span className={cn("inline-flex h-5 flex-none items-center rounded-full px-2 text-[11px] font-medium whitespace-nowrap", COR_STATUS[ticket.categoria])}>
      {ticket.status}
    </span>
  );
}

const detalhes = (tk: Ticket) => [tk.tipo, tk.prioridade, tk.responsavel || t.semResponsavel].filter(Boolean).join(" · ");

/** Um ticket citado na mensagem. Some (fica só o texto/link) se não existe, é de outro projeto ou o Jira falhou. */
function CartaoTicket({ chave }: { chave: string }) {
  const { data: tk, isPending, isError } = useTicket(chave);
  const { ir, abrindo } = useIrParaSalaTicket();
  if (isError) return null;
  if (isPending || !tk) {
    return <div aria-hidden className="h-[52px] w-full max-w-[460px] animate-pulse rounded-lg border bg-superficie/60" />;
  }
  return (
    <div className="flex w-full max-w-[460px] items-center gap-1 rounded-lg border bg-superficie/60 pr-1.5">
      <a href={tk.url} target="_blank" rel="noopener noreferrer" aria-label={t.abrir(tk.chave, tk.titulo, tk.status)}
        className="flex min-w-0 flex-1 items-center gap-3 rounded-l-lg px-3 py-2 text-left transition-colors hover:bg-muted focus-visible:outline-2 focus-visible:outline-ring">
        <TicketIcon aria-hidden className="size-4 flex-none text-primary" />
        <span className="min-w-0 flex-1">
          <span className="flex items-center gap-2 text-[13px]">
            <span className="flex-none font-mono text-[12px] whitespace-nowrap text-muted-foreground">{tk.chave}</span>
            <span className="truncate font-medium text-foreground">{tk.titulo}</span>
          </span>
          <span className="block truncate text-[11.5px] text-muted-foreground">{detalhes(tk)}</span>
        </span>
        <Selo ticket={tk} />
      </a>
      <Button size="icon-sm" variant="ghost" aria-label={t.abrirSala(tk.chave)} title={t.abrirSala(tk.chave)}
        disabled={abrindo === tk.chave} onClick={() => ir(tk.chave)}>
        {abrindo === tk.chave ? <LoaderIcon className="animate-spin" /> : <MessagesSquareIcon />}
      </Button>
    </div>
  );
}

/** Cartões dos tickets citados numa mensagem (até 3). Nada aparece com a integração desligada. */
export function TicketsDaMensagem({ texto, alinharFim }: { texto: string; alinharFim?: boolean }) {
  const { data: cfg } = useConfigJira();
  const chaves = ticketsNoTexto(texto, cfg);
  if (chaves.length === 0) return null;
  return (
    <div className={cn("mt-1.5 flex w-full flex-col gap-1.5", alinharFim && "items-end")}>
      {chaves.map((c) => <CartaoTicket key={c} chave={c} />)}
    </div>
  );
}

/** Faixa no topo da sala de um ticket (`dev-123`): o ticket que a sala discute, com link. */
export function FaixaTicket({ sala }: { sala: string }) {
  const { data: cfg } = useConfigJira();
  const chave = ticketDaSala(sala, cfg);
  const { data: tk } = useTicket(chave);
  if (!tk) return null;
  return (
    <div role="region" aria-label={t.faixa(tk.chave)} className="flex items-center gap-2 border-b bg-superficie/60 px-4 py-2 text-[13px]">
      <TicketIcon aria-hidden className="size-4 flex-none text-primary" />
      <span className="flex-none font-mono text-[12px] whitespace-nowrap text-muted-foreground">{tk.chave}</span>
      <span className="min-w-0 flex-1 truncate font-medium">{tk.titulo}</span>
      <span className="hidden text-[12px] text-muted-foreground md:inline">{tk.responsavel || t.semResponsavel}</span>
      <Selo ticket={tk} />
      <a href={tk.url} target="_blank" rel="noopener noreferrer" aria-label={t.abrirNoJira(tk.chave)} title={t.abrirNoJira(tk.chave)}
        className="-m-1 grid size-8 flex-none place-items-center rounded-md text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring">
        <ExternalLinkIcon className="size-4" />
      </a>
    </div>
  );
}
