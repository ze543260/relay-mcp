import { cn } from "@/lib/utils";

/** A onda do áudio em barras. `progresso` (0–1) pinta o que já tocou. */
export function Onda({ barras, progresso, className }: { barras: number[]; progresso?: number; className?: string }) {
  const lista = barras.length ? barras : Array.from({ length: 30 }, () => 0);
  const ate = progresso === undefined ? lista.length : Math.round(progresso * lista.length);
  return (
    <span aria-hidden className={cn("flex items-center gap-[2px]", className)}>
      {lista.map((v, i) => (
        <span key={i} style={{ height: `${Math.max(8, v)}%` }}
          className={cn("min-w-[2px] flex-1 rounded-full transition-colors", i < ate ? "bg-primary" : "bg-muted-foreground/40")} />
      ))}
    </span>
  );
}
