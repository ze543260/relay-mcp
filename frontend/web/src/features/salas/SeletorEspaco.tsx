import { Link } from "@tanstack/react-router";
import { CheckIcon, ChevronsUpDownIcon, HashIcon, PlusIcon } from "lucide-react";
import { useState } from "react";
import { Dialog, DialogContent } from "@/components/ui/dialog";
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel, DropdownMenuSeparator, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { useSessao } from "@/features/auth/sessao";
import { useCasca } from "@/features/casca/contexto";
import { useMembrosEspaco } from "@/features/espacos/api";
import { NovoEspaco } from "@/features/espacos/NovoEspaco";
import { useIdentidades } from "@/features/identidade/identidade";
import type { EstadoConexao } from "@/features/mensagens/useConversa";
import { cn } from "@/lib/utils";
import { textos } from "@/shared/lib/textos";
import { useSalasPorEspaco } from "./useSalas";

const t = textos.casca;

export function textoConexao(e: EstadoConexao): string {
  const c = textos.conexao;
  switch (e.tipo) {
    case "carregando": return c.carregando;
    case "ao-vivo": return c.aoVivo;
    case "reconectando": return c.reconectando(e.emSegundos);
    case "sem-acesso": return c.semAcesso;
  }
}

/** Topo da lateral: espaço aberto, quantos somos e a troca de espaço. A conexão só aparece quando cai. */
export function SeletorEspaco({ className }: { className?: string }) {
  const { admin } = useSessao();
  const { sala, espacos, espaco, trocarEspaco, conexao } = useCasca();
  const { data: membros } = useMembrosEspaco(espaco?.id);
  const { grupos } = useSalasPorEspaco(sala);
  const identidade = useIdentidades();
  const [criando, setCriando] = useState(false);
  const nome = espaco?.nome ?? "Relay";
  const agentes = (membros ?? []).filter((m) => identidade(m.nome).ia).length;
  const caiu = conexao?.tipo === "reconectando" || conexao?.tipo === "sem-acesso";
  const outros = grupos.some((g) => g.id !== espaco?.id && g.id !== "todas" && g.salas.some((s) => (s.nao_lidas ?? 0) > 0));
  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger aria-label={t.trocarEspaco(nome)}
          className={cn("flex min-h-11 w-full items-center gap-2.5 rounded-lg px-2 text-left transition-colors hover:bg-muted data-popup-open:bg-muted group-data-[collapsible=icon]:min-h-8 group-data-[collapsible=icon]:px-0", className)}>
          <span aria-hidden className="relative grid size-8 flex-none place-items-center rounded-lg bg-primary font-bold text-primary-foreground">
            {nome.slice(0, 1).toUpperCase()}
            {outros && <span className="absolute -top-1 -right-1 size-3 rounded-full border-2 border-sidebar bg-primary" />}
          </span>
          <span className="grid min-w-0 flex-1 leading-tight group-data-[collapsible=icon]:hidden">
            <span className="truncate text-[15px] font-semibold">{nome}</span>
            <span aria-live="polite" className={cn("truncate text-xs text-muted-foreground", caiu && "text-destructive")}>
              {caiu ? textoConexao(conexao) : membros ? t.contagem(membros.length - agentes, agentes) : " "}
            </span>
          </span>
          {conexao && !caiu && <span className="sr-only">{textoConexao(conexao)}</span>}
          {outros && <span className="sr-only">{t.outrosNaoLidos}</span>}
          <ChevronsUpDownIcon aria-hidden className="size-4 flex-none text-muted-foreground group-data-[collapsible=icon]:hidden" />
        </DropdownMenuTrigger>
        <DropdownMenuContent side="bottom" align="start" className="min-w-60">
          <DropdownMenuGroup>
            <DropdownMenuLabel className="text-xs text-muted-foreground">{t.espacos}</DropdownMenuLabel>
            {espacos.map((e) => {
              const novas = (grupos.find((g) => g.id === e.id)?.salas ?? []).reduce((n, s) => n + (s.nao_lidas ?? 0), 0);
              return (
                <DropdownMenuItem key={e.id} aria-current={e.id === espaco?.id ? "true" : undefined} onClick={() => { if (e.id !== espaco?.id) trocarEspaco(e.id); }}>
                  <span aria-hidden className="grid size-6 flex-none place-items-center rounded-md bg-secondary text-xs font-bold text-primary">{e.nome.slice(0, 1).toUpperCase()}</span>
                  <span className="min-w-0 flex-1 truncate">{e.nome}</span>
                  {e.id === espaco?.id ? <CheckIcon className="text-primary" /> : novas > 0 && <span className="text-xs font-semibold text-primary">{textos.inicio.novas(novas)}</span>}
                </DropdownMenuItem>
              );
            })}
          </DropdownMenuGroup>
          <DropdownMenuSeparator />
          <DropdownMenuItem render={<Link to="/gerir" search={{ ver: "canais" }} />}><HashIcon /> {t.gerirCanais}</DropdownMenuItem>
          {admin && <DropdownMenuItem onClick={() => setCriando(true)}><PlusIcon /> {textos.espacos.novo}</DropdownMenuItem>}
        </DropdownMenuContent>
      </DropdownMenu>
      <Dialog open={criando} onOpenChange={setCriando}>
        <DialogContent><NovoEspaco aoCriar={(id) => { trocarEspaco(id); setCriando(false); }} /></DialogContent>
      </Dialog>
    </>
  );
}
