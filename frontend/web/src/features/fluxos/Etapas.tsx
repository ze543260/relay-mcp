import { CheckIcon, CircleSlashIcon, LoaderCircleIcon, XIcon } from "lucide-react";
import { cn } from "@/lib/utils";
import { textos } from "@/shared/lib/textos";
import type { EstadoPedido, Etapa } from "./api";
import { ROTULOS, type TipoNo } from "./grafo";

const t = textos.fluxos;

/** Andamento de um pedido, etapa por etapa, na ordem em que cada nó rodou pela primeira vez. */
export function Etapas({ etapas, estado }: { etapas: Etapa[]; estado: EstadoPedido }) {
  return (
    <ol className="grid gap-1" aria-live="polite">
      {etapas.map((e) => {
        // O executor parou sem contar o fim desta etapa.
        const situacao = e.state === "rodando" && estado !== "aceito" ? "interrompida" : e.state;
        const Icone = { rodando: LoaderCircleIcon, ok: CheckIcon, falhou: XIcon, interrompida: CircleSlashIcon }[situacao];
        return (
          <li key={e.node} className="flex items-start gap-2 text-sm">
            <Icone role="img" aria-label={t.situacoes[situacao]} className={cn("mt-0.5 size-4 flex-none",
              situacao === "ok" ? "text-primary" : situacao === "falhou" ? "text-destructive" : "text-muted-foreground",
              situacao === "rodando" && "motion-safe:animate-spin")} />
            <span className="grid min-w-0 flex-1">
              <span className="[overflow-wrap:anywhere]">
                {e.label || e.node}
                <span className="text-xs text-muted-foreground"> · {ROTULOS[e.type as TipoNo] ?? e.type}{e.round > 1 && ` · ${t.vez(e.round)}`}</span>
              </span>
              {e.note && <span className="text-xs text-muted-foreground [overflow-wrap:anywhere]">{e.note}</span>}
            </span>
            {e.duration_s !== null && <span className="flex-none text-xs text-muted-foreground tabular-nums">{t.duracao(e.duration_s)}</span>}
          </li>
        );
      })}
    </ol>
  );
}
