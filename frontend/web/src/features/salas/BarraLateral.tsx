import { Link, useRouterState } from "@tanstack/react-router";
import { BellIcon, BookOpenIcon, HouseIcon, PlusIcon, SearchIcon, SquareCheckIcon, UsersIcon } from "lucide-react";
import { useContext, type ReactNode } from "react";
import { Sidebar, SidebarContent, SidebarFooter, SidebarHeader, SidebarRail } from "@/components/ui/sidebar";
import { useAgentes } from "@/features/agentes/useAgentes";
import { useSessao } from "@/features/auth/sessao";
import { useCasca } from "@/features/casca/contexto";
import { CartaoChamada } from "@/features/chamadas/Minimizada";
import { useMembrosEspaco } from "@/features/espacos/api";
import { AvatarPessoa } from "@/features/identidade/AvatarPessoa";
import { useIdentidades } from "@/features/identidade/identidade";
import { useEsperam } from "@/features/inicio/useEsperam";
import { AbrirPerfilContexto } from "@/features/perfil/api";
import { MeuStatus } from "@/features/presenca/MeuStatus";
import { fazendoO, textoStatus, useMeuStatus } from "@/features/presenca/status";
import { cn } from "@/lib/utils";
import { textos } from "@/shared/lib/textos";
import { LINHA, LINHA_ATIVA, ListaCanais, Selo } from "./ListaCanais";
import { MenuUsuario } from "./MenuUsuario";
import { SeletorEspaco } from "./SeletorEspaco";

const t = textos.casca;
const MAX_AGENTES = 5;

function Titulo({ children, acao }: { children: string; acao?: ReactNode }) {
  return (
    <div className="flex min-h-8 items-center justify-between pl-2.5 text-[13px] font-semibold text-muted-foreground group-data-[collapsible=icon]:hidden">
      <h2>{children}</h2>{acao}
    </div>
  );
}

function AgentesAgora() {
  const { espaco } = useCasca();
  const { data: agentes } = useAgentes();
  const { data: membros } = useMembrosEspaco(espaco?.id);
  const identidade = useIdentidades();
  const abrirPerfil = useContext(AbrirPerfilContexto);
  const doEspaco = membros && new Set(membros.map((m) => m.nome));
  const lista = (agentes ?? [])
    .filter((a) => a.online && identidade(a.nome).ia && (!doEspaco || doEspaco.has(a.nome)))
    .sort((a, b) => Number(!!b.status?.atividade) - Number(!!a.status?.atividade) || a.nome.localeCompare(b.nome))
    .slice(0, MAX_AGENTES);
  if (!lista.length) return null;
  return (
    <section className="group-data-[collapsible=icon]:hidden">
      <Titulo>{t.agentesAgora}</Titulo>
      <ul>
        {lista.map((a) => (
          <li key={a.nome}>
            <button type="button" onClick={() => abrirPerfil(a.nome)} aria-label={textos.perfil.abrir(a.apelido ?? a.nome)} className={cn(LINHA, "min-h-11")}>
              <AvatarPessoa nome={a.nome} tamanho={28} />
              <span className="grid min-w-0 flex-1">
                <span className="truncate leading-5 font-medium">{a.apelido ?? a.nome}</span>
                <span className="truncate text-xs text-muted-foreground">{fazendoO(a)}</span>
              </span>
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** Lateral do desktop. No celular o mesmo conteúdo vira telas (Início, Canais) com a navegação de baixo. */
export function BarraLateral() {
  const { nome } = useSessao();
  const { abrirPaleta } = useCasca();
  const { itens } = useEsperam();
  const { data: status } = useMeuStatus(Boolean(nome));
  const { caminho, ver } = useRouterState({ select: (s) => ({ caminho: s.location.pathname, ver: (s.location.search as { ver?: string }).ver }) });
  const classe = (ativo: boolean, forte = false) => cn(LINHA, "min-h-9", ativo ? LINHA_ATIVA : forte ? "font-semibold" : "text-muted-foreground");
  const icone = "size-4.5 flex-none";
  const texto = (x: string) => <span className="min-w-0 flex-1 truncate group-data-[collapsible=icon]:hidden">{x}</span>;
  const emInicio = caminho === "/" && ver !== "tarefas";
  const emTarefas = caminho === "/" && ver === "tarefas";
  const emPessoas = caminho === "/gerir" && ver !== "canais";
  const emAtividade = caminho === "/atividade";
  const emPaginas = caminho === "/paginas";
  return (
    <Sidebar collapsible="icon">
      <SidebarHeader className="px-3 pt-3.5 pb-2 group-data-[collapsible=icon]:px-2"><SeletorEspaco /></SidebarHeader>
      <SidebarContent className="gap-4 px-3 pb-3 group-data-[collapsible=icon]:px-2">
        <nav aria-label={t.principal} className="grid gap-0.5">
          <Link to="/" search={{}} title={t.inicio} aria-current={emInicio ? "page" : undefined} className={classe(emInicio, itens.length > 0)}>
            <HouseIcon aria-hidden className={icone} />{texto(t.inicio)}
            {itens.length > 0 && <Selo rotulo={t.esperam(itens.length)}>{String(itens.length)}</Selo>}
          </Link>
          <button type="button" onClick={abrirPaleta} title={`${textos.paleta.abrir} (${textos.paleta.atalho})`} className={cn(classe(false), "group/buscar")}>
            <SearchIcon aria-hidden className={icone} />{texto(textos.paleta.abrir)}
            <kbd className="font-mono text-[11px] opacity-0 transition-opacity group-hover/buscar:opacity-100 group-focus-visible/buscar:opacity-100 group-data-[collapsible=icon]:hidden">{textos.paleta.atalho}</kbd>
          </button>
          <Link to="/atividade" search={{}} title={t.atividade} aria-current={emAtividade ? "page" : undefined} className={classe(emAtividade)}>
            <BellIcon aria-hidden className={icone} />{texto(t.atividade)}
          </Link>
          <Link to="/paginas" search={{}} title={t.paginas} aria-current={emPaginas ? "page" : undefined} className={classe(emPaginas)}>
            <BookOpenIcon aria-hidden className={icone} />{texto(t.paginas)}
          </Link>
          <Link to="/" search={{ ver: "tarefas" }} title={t.tarefas} aria-current={emTarefas ? "page" : undefined} className={classe(emTarefas)}>
            <SquareCheckIcon aria-hidden className={icone} />{texto(t.tarefas)}
          </Link>
          <Link to="/gerir" search={{}} title={t.pessoas} aria-current={emPessoas ? "page" : undefined} className={classe(emPessoas)}>
            <UsersIcon aria-hidden className={icone} />{texto(t.pessoas)}
          </Link>
        </nav>
        <section>
          <Titulo acao={
            <Link to="/gerir" search={{ ver: "canais" }} aria-label={t.novoCanal} title={t.novoCanal}
              className="grid size-8 place-items-center rounded-lg transition-colors hover:bg-muted hover:text-foreground"><PlusIcon aria-hidden className="size-4.5" /></Link>
          }>{t.canais}</Titulo>
          <ListaCanais />
        </section>
        <AgentesAgora />
      </SidebarContent>
      <CartaoChamada />
      <SidebarFooter className="mx-3 flex-row items-center gap-1 border-t px-0 py-2 group-data-[collapsible=icon]:mx-2">
        <MenuUsuario lado="top" gatilho={
          <button type="button" className="flex min-h-11 min-w-0 flex-1 items-center gap-2.5 rounded-lg px-2 text-left transition-colors hover:bg-muted data-popup-open:bg-muted group-data-[collapsible=icon]:px-0" />
        }>
          <AvatarPessoa nome={nome} tamanho={32} />
          <span className="grid min-w-0 flex-1 group-data-[collapsible=icon]:hidden">
            <span className="truncate leading-5 font-semibold">{nome}</span>
            <span className="truncate text-xs text-muted-foreground">{status ? textoStatus(status) : ""}</span>
          </span>
        </MenuUsuario>
        <div className="group-data-[collapsible=icon]:hidden"><MeuStatus ativo={Boolean(nome)} /></div>
      </SidebarFooter>
      <SidebarRail />
    </Sidebar>
  );
}
