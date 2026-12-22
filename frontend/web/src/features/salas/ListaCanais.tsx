import { Link } from "@tanstack/react-router";
import { CalendarClockIcon, HashIcon, LockIcon } from "lucide-react";
import { Skeleton } from "@/components/ui/skeleton";
import { useCasca } from "@/features/casca/contexto";
import { cn } from "@/lib/utils";
import type { Sala } from "@/shared/api/tipos";
import { textos } from "@/shared/lib/textos";
import { useSalasPorEspaco } from "./useSalas";

export const LINHA = "flex w-full items-center gap-2.5 rounded-lg px-2.5 text-left transition-colors hover:bg-muted group-data-[collapsible=icon]:size-8 group-data-[collapsible=icon]:justify-center group-data-[collapsible=icon]:px-0";
export const LINHA_ATIVA = "bg-accent font-semibold text-foreground hover:bg-accent [&>svg]:text-primary";

/** Número em acento: não lidas, ou `@n` quando alguma me cita. */
export function Selo({ rotulo, children }: { rotulo: string; children: string }) {
  return (
    <span key={children} aria-label={rotulo}
      className="grid h-5 min-w-5 flex-none place-items-center rounded-full bg-primary px-1.5 text-xs font-semibold text-primary-foreground tabular-nums group-data-[collapsible=icon]:hidden motion-safe:animate-[pop_150ms_var(--mov-curva)]">
      {children}
    </span>
  );
}

/** Canais do espaço aberto, uma linha cada. As reuniões ficam sob o canal de origem. `grande`: tela do celular. */
export function ListaCanais({ grande }: { grande?: boolean }) {
  const { sala, espaco } = useCasca();
  const { todas, grupos, isPending } = useSalasPorEspaco(sala);
  const salas = (grupos.find((g) => g.id === espaco?.id) ?? grupos[0])?.salas ?? [];
  const altura = grande ? "min-h-12 text-[15px]" : "min-h-9";
  // Reuniões abertas sempre; das encerradas, as 3 últimas.
  const reunioesDe = (pai: string): Sala[] => {
    const filhos = todas.filter((s) => s.pai === pai).sort((a, b) => (b.reuniao?.id ?? 0) - (a.reuniao?.id ?? 0));
    return [...filhos.filter((c) => c.reuniao?.estado !== "encerrada"), ...filhos.filter((c) => c.reuniao?.estado === "encerrada").slice(0, 3)];
  };
  if (isPending) return <div className="grid gap-1.5 px-2.5">{[70, 50, 60].map((w) => <Skeleton key={w} className="h-6" style={{ width: `${w}%` }} />)}</div>;
  return (
    <ul aria-label={textos.salas.lista} className="grid gap-0.5">
      {salas.map((s) => {
        const ativa = s.sala === sala;
        const novas = ativa ? 0 : s.nao_lidas ?? 0;
        const mencoes = ativa ? 0 : s.mencoes ?? 0;
        const titulo = s.titulo ?? s.sala;
        return (
          <li key={s.sala}>
            <Link to="/s/$sala" params={{ sala: s.sala }} search={{}} aria-current={ativa ? "page" : undefined} title={`#${titulo}`}
              className={cn(LINHA, altura, ativa ? LINHA_ATIVA : novas > 0 ? "font-semibold" : "text-muted-foreground")}>
              {s.tipo === "privado" ? <LockIcon aria-label={textos.espacos.privado} className="size-4.5 flex-none" /> : <HashIcon aria-hidden className="size-4.5 flex-none" />}
              <span className="min-w-0 flex-1 truncate group-data-[collapsible=icon]:hidden">{titulo}</span>
              {(mencoes > 0 || novas > 0) && <Selo rotulo={textos.salas.contagem(novas, mencoes)}>{mencoes > 0 ? `@${mencoes}` : novas > 99 ? "99+" : String(novas)}</Selo>}
            </Link>
            {reunioesDe(s.sala).length > 0 && (
              <ul aria-label={textos.reuniao.canais} className="mt-0.5 ml-5 grid gap-0.5 border-l pl-2 group-data-[collapsible=icon]:hidden">
                {reunioesDe(s.sala).map((c) => {
                  const viva = c.reuniao?.estado !== "encerrada";
                  return (
                    <li key={c.sala}>
                      <Link to="/s/$sala" params={{ sala: c.sala }} search={{}} aria-current={c.sala === sala ? "page" : undefined}
                        className={cn(LINHA, grande ? "min-h-11" : "min-h-8 text-[13px]", "gap-2 px-2", c.sala === sala ? LINHA_ATIVA : !viva && "text-muted-foreground")}>
                        <CalendarClockIcon aria-hidden className={cn("size-4 flex-none", viva && "text-primary")} />
                        <span className="min-w-0 flex-1 truncate">{c.reuniao?.titulo}</span>
                        {viva && <i aria-label={textos.reuniao.aoVivo} className="size-1.5 flex-none rounded-full bg-primary motion-safe:animate-pulse" />}
                      </Link>
                    </li>
                  );
                })}
              </ul>
            )}
          </li>
        );
      })}
    </ul>
  );
}
