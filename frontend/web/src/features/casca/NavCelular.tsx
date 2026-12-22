import { Link, useRouterState } from "@tanstack/react-router";
import { HashIcon, HouseIcon, SearchIcon, SquareCheckIcon } from "lucide-react";
import { cn } from "@/lib/utils";
import { textos } from "@/shared/lib/textos";
import { useEsperam } from "@/features/inicio/useEsperam";
import { useCasca } from "./contexto";

const t = textos.casca;
const ITEM = "flex min-h-14 flex-1 flex-col items-center justify-center gap-1 text-xs transition-colors";
const cor = (ativo: boolean) => (ativo ? "font-semibold text-primary" : "font-medium text-muted-foreground");

/** Navegação de baixo no celular. Dentro de um canal ela some: a conversa usa a tela inteira e tem o "voltar". */
export function NavCelular() {
  const { abrirPaleta } = useCasca();
  const { itens } = useEsperam();
  const { caminho, ver } = useRouterState({ select: (s) => ({ caminho: s.location.pathname, ver: (s.location.search as { ver?: string }).ver }) });
  const em = (v?: string) => caminho === "/" && ver === v;
  return (
    <nav aria-label={t.principal} className="flex flex-none border-t bg-card px-2 pb-[env(safe-area-inset-bottom)] md:hidden">
      <Link to="/" search={{}} aria-current={em() ? "page" : undefined} className={cn(ITEM, cor(em()))}>
        <span className="relative">
          <HouseIcon className="size-5.5" aria-hidden />
          {itens.length > 0 && <span aria-label={t.esperam(itens.length)}
            className="absolute -top-1 left-3.5 grid h-4 min-w-4 place-items-center rounded-full bg-primary px-1 text-[10px] font-semibold text-primary-foreground">{itens.length}</span>}
        </span>
        {t.inicio}
      </Link>
      <Link to="/" search={{ ver: "canais" }} aria-current={em("canais") ? "page" : undefined} className={cn(ITEM, cor(em("canais")))}>
        <HashIcon className="size-5.5" aria-hidden />{t.canais}
      </Link>
      <Link to="/" search={{ ver: "tarefas" }} aria-current={em("tarefas") ? "page" : undefined} className={cn(ITEM, cor(em("tarefas")))}>
        <SquareCheckIcon className="size-5.5" aria-hidden />{t.tarefasCurto}
      </Link>
      <button type="button" onClick={abrirPaleta} className={cn(ITEM, cor(false))}>
        <SearchIcon className="size-5.5" aria-hidden />{textos.paleta.abrir}
      </button>
    </nav>
  );
}
