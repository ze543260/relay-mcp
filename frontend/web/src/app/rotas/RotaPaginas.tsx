import { Link } from "@tanstack/react-router";
import { ArrowLeftIcon, FileTextIcon, PlusIcon } from "lucide-react";
import { useMemo, useState } from "react";
import { Button } from "@/components/ui/button";
import { Skeleton } from "@/components/ui/skeleton";
import { useSessao } from "@/features/auth/sessao";
import { useCanais } from "@/features/espacos/api";
import { AvatarPessoa } from "@/features/identidade/AvatarPessoa";
import { usePaginas } from "@/features/paginas/api";
import { ArvorePaginas } from "@/features/paginas/ArvorePaginas";
import { ICONES_MODELO, MODELOS, nomeDoModelo, type Modelo } from "@/features/paginas/modelos";
import { NovaPagina, type CanalEscrita } from "@/features/paginas/NovaPagina";
import { PaginaVista } from "@/features/paginas/PaginaVista";
import { cn } from "@/lib/utils";
import { haQuanto } from "@/shared/lib/formato";
import { textos } from "@/shared/lib/textos";
import { rotaPaginas } from "../router";

const t = textos.paginas;
const MAX_RECENTES = 8;

/** Páginas (estilo Notion/Confluence): árvore à esquerda, a página ou a visão geral à direita. */
export function RotaPaginas() {
  const { id } = rotaPaginas.useSearch();
  const { admin, logado } = useSessao();
  const { grupos, todas, indice, carregando } = usePaginas();
  const { data: canaisApi } = useCanais(logado);
  const [nova, setNova] = useState<{ canal?: string; modelo?: Modelo } | null>(null);

  const salas = useMemo(() => grupos.flatMap((g) => g.canais.map((c) => c.sala)), [grupos]);
  const titulos = useMemo(() => new Map(salas.map((s) => [s.sala, s.titulo ?? s.sala])), [salas]);
  const espacoDe = useMemo(() => {
    const porSala = new Map(grupos.flatMap((g) => g.canais.map((c) => [c.sala.sala, g.nome] as const)));
    return (sala: string) => porSala.get(sala) ?? null;
  }, [grupos]);
  // Sem /canais (servidor antigo) não dá para saber onde escrevo: oferece todos e o servidor decide.
  const escrita = useMemo((): CanalEscrita[] => canaisApi
    ? canaisApi.filter((c) => c.legivel && c.pode_escrever && !c.arquivado_em && c.tipo !== "reuniao").map((c) => ({ sala: c.nome, titulo: c.titulo }))
    : salas.map((s) => ({ sala: s.sala, titulo: s.titulo ?? s.sala })), [canaisApi, salas]);
  const atual = id !== undefined ? todas.find((p) => p.id === id) : undefined;

  return (
    <div className="flex min-h-0 flex-1">
      <aside className={cn("w-full flex-none overflow-y-auto border-r bg-card/40 px-3 pt-[calc(1rem+env(safe-area-inset-top))] pb-6 md:block md:w-[280px] md:pt-5",
        id !== undefined ? "hidden" : "max-md:hidden")}>
        <ArvorePaginas grupos={grupos} carregando={carregando} atual={id} canalAtual={atual?.sala} aoNova={(canal) => setNova({ canal })} />
      </aside>
      <main className="min-h-0 min-w-0 flex-1 overflow-y-auto">
        <div className="mx-auto w-full max-w-[1080px] px-4 pt-[calc(1rem+env(safe-area-inset-top))] pb-12 md:px-10 md:pt-8">
          {id !== undefined ? (
            <>
              <Button variant="ghost" size="sm" className="-ml-2 mb-2 md:hidden" nativeButton={false} render={<Link to="/paginas" search={{}} />}>
                <ArrowLeftIcon />{t.voltar}
              </Button>
              <PaginaVista key={id} id={id} todas={todas} indice={indice} salas={salas} espacoDe={espacoDe} admin={admin} />
            </>
          ) : (
            <VisaoGeral carregando={carregando} recentes={todas.slice(0, MAX_RECENTES)} titulos={titulos}
              aoNova={(modelo) => setNova({ modelo })} />
          )}
          {/* No celular a árvore vem embaixo da visão geral. */}
          {id === undefined && (
            <div className="mt-8 border-t pt-6 md:hidden">
              <ArvorePaginas grupos={grupos} carregando={carregando} aoNova={(canal) => setNova({ canal })} />
            </div>
          )}
        </div>
      </main>
      {nova && (
        <NovaPagina aberto setAberto={(a) => { if (!a) setNova(null); }} canais={escrita} canalInicial={nova.canal ?? atual?.sala} modeloInicial={nova.modelo} />
      )}
    </div>
  );
}

interface VisaoProps {
  carregando: boolean;
  recentes: ReturnType<typeof usePaginas>["todas"];
  titulos: ReadonlyMap<string, string>;
  aoNova: (modelo?: Modelo) => void;
}

function VisaoGeral({ carregando, recentes, titulos, aoNova }: VisaoProps) {
  return (
    <div className="grid gap-8">
      <header className="flex flex-wrap items-start gap-3">
        <div className="min-w-0 flex-[1_1_320px]">
          <h1 className="text-[26px] leading-8 font-semibold tracking-[-0.01em]">{t.titulo}</h1>
          <p className="text-[15px] text-muted-foreground">{t.descricao}</p>
        </div>
        <Button className="h-11 md:h-9" onClick={() => aoNova()}><PlusIcon />{t.nova}</Button>
      </header>

      <section aria-labelledby="titulo-recentes">
        <h2 id="titulo-recentes" className="mb-2.5 text-base font-semibold">{t.recentes}</h2>
        {carregando ? <div className="grid gap-2">{[0, 1, 2].map((i) => <Skeleton key={i} className="h-14" />)}</div>
          : recentes.length === 0 ? (
            <div className="rounded-xl border border-dashed px-6 py-10 text-center">
              <p className="font-semibold">{t.vazio}</p>
              <p className="mx-auto mt-1 max-w-md text-sm text-muted-foreground">{t.vazioDica}</p>
            </div>
          ) : (
            <ul>
              {recentes.map((p) => {
                const autor = p.autor_versao ?? p.criado_por;
                return (
                  <li key={p.id}>
                    <Link to="/paginas" search={{ id: p.id }} className="flex min-h-14 items-center gap-3 border-t py-3 transition-colors hover:text-primary">
                      <FileTextIcon aria-hidden className="size-4.5 flex-none text-muted-foreground" />
                      <span className="grid min-w-0 flex-1">
                        <span className="truncate font-medium">{p.titulo}</span>
                        <span className="truncate text-[13px] text-muted-foreground">#{titulos.get(p.sala) ?? p.sala}{p.estado === "rascunho" ? `, ${t.rascunho.toLowerCase()}` : ""}</span>
                      </span>
                      <span className="hidden flex-none items-center gap-2 text-[13px] text-muted-foreground sm:flex">
                        <AvatarPessoa nome={autor} tamanho={20} />{t.meta(p.versao, autor, haQuanto(Date.parse(p.atualizado_em)))}
                      </span>
                    </Link>
                  </li>
                );
              })}
            </ul>
          )}
      </section>

      <section aria-labelledby="titulo-modelos">
        <h2 id="titulo-modelos" className="mb-2.5 text-base font-semibold">{t.modelos}</h2>
        <ul className="grid grid-cols-1 gap-2.5 sm:grid-cols-2 lg:grid-cols-3">
          {MODELOS.map((m) => {
            const Icone = ICONES_MODELO[m];
            return (
              <li key={m}>
                <button type="button" onClick={() => aoNova(m)}
                  className="flex h-full w-full items-start gap-3 rounded-xl border bg-card p-4 text-left transition-colors hover:border-primary/40 hover:bg-acento-fundo/30 focus-visible:outline-2 focus-visible:outline-ring">
                  <span className="grid size-9 flex-none place-items-center rounded-lg bg-muted text-muted-foreground"><Icone aria-hidden className="size-4.5" /></span>
                  <span className="grid gap-0.5">
                    <span className="font-semibold">{nomeDoModelo(m)}</span>
                    <span className="text-sm text-muted-foreground">{t.modelosDicas[m]}</span>
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      </section>
    </div>
  );
}
