import { cn } from "cn"

interface Opcao<T extends string> {
  valor: T
  rotulo: string
  /** Contagem ao lado do rótulo; 0 ou ausente esconde. */
  contagem?: number
}

interface Props<T extends string> {
  rotulo: string
  opcoes: readonly Opcao<T>[]
  valor: T
  aoMudar: (v: T) => void
  className?: string
}

/** Filtro de escolha única em pílulas (Atividade, Busca). Rola na horizontal no celular. */
function FiltroChips<T extends string>({ rotulo, opcoes, valor, aoMudar, className }: Props<T>) {
  return (
    <div role="radiogroup" aria-label={rotulo} className={cn("-mx-4 flex gap-1.5 overflow-x-auto px-4 pb-1 md:mx-0 md:flex-wrap md:px-0", className)}>
      {opcoes.map((o) => {
        const ativo = o.valor === valor
        return (
          <button key={o.valor} type="button" role="radio" aria-checked={ativo} onClick={() => aoMudar(o.valor)}
            className={cn(
              "inline-flex min-h-11 flex-none items-center gap-1.5 rounded-full border px-3.5 text-sm font-medium whitespace-nowrap transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/50 md:min-h-8",
              ativo ? "border-primary bg-primary text-primary-foreground" : "bg-card text-muted-foreground hover:border-foreground/20 hover:text-foreground",
            )}>
            {o.rotulo}
            {!!o.contagem && (
              <span className={cn("min-w-5 rounded-full px-1.5 text-center text-xs tabular-nums", ativo ? "bg-primary-foreground/20" : "bg-muted text-foreground")}>
                {o.contagem}
              </span>
            )}
          </button>
        )
      })}
    </div>
  )
}

export { FiltroChips }
export type { Opcao as OpcaoFiltro }
