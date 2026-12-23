import { Link } from "@tanstack/react-router";
import { ChevronRightIcon, FileTextIcon, HashIcon, LockIcon, PlusIcon, SearchIcon } from "lucide-react";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Skeleton } from "@/components/ui/skeleton";
import { cn } from "@/lib/utils";
import { textos } from "@/shared/lib/textos";
import type { GrupoPaginas } from "./api";

const t = textos.paginas;
const LINHA = "flex min-h-9 w-full items-center gap-2 rounded-lg px-2 text-left text-sm transition-colors hover:bg-muted";

interface Props {
  grupos: GrupoPaginas[];
  carregando: boolean;
  atual?: number;
  /** Canal com a página aberta: começa expandido. */
  canalAtual?: string;
  aoNova: (canal?: string) => void;
}

const semAcento = (s: string) => s.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

/** Navegação das Páginas (estilo Confluence): espaço → canal → página, com filtro por título. */
export function ArvorePaginas({ grupos, carregando, atual, canalAtual, aoNova }: Props) {
  const [filtro, setFiltro] = useState("");
  const [fechados, setFechados] = useState<ReadonlySet<string>>(() => new Set());
  const termo = semAcento(filtro.trim());
  const alternar = (sala: string) => setFechados((f) => {
    const prox = new Set(f);
    if (prox.has(sala)) prox.delete(sala); else prox.add(sala);
    return prox;
  });

  const visiveis = grupos.map((g) => ({
    ...g,
    canais: g.canais
      .map((c) => ({ ...c, paginas: termo ? c.paginas.filter((p) => semAcento(p.titulo).includes(termo)) : c.paginas }))
      .filter((c) => c.paginas.length > 0 || (!termo && c.sala.sala === canalAtual)),
  })).filter((g) => g.canais.length > 0);
  const vazioCanais = grupos.flatMap((g) => g.canais).filter((c) => c.paginas.length === 0 && c.sala.sala !== canalAtual);

  return (
    <nav aria-label={t.arvore} className="flex min-h-0 flex-col gap-3">
      <div className="flex gap-2">
        <div className="relative min-w-0 flex-1">
          <SearchIcon aria-hidden className="pointer-events-none absolute top-1/2 left-2.5 size-4 -translate-y-1/2 text-muted-foreground" />
          <Input value={filtro} onChange={(e) => setFiltro(e.target.value)} aria-label={t.filtrar} placeholder={t.filtrarPlaceholder} className="h-9 pl-8" />
        </div>
        <Button size="icon" variant="outline" className="size-9 flex-none" aria-label={t.nova} title={t.nova} onClick={() => aoNova(canalAtual)}>
          <PlusIcon />
        </Button>
      </div>
      {carregando ? (
        <div className="grid gap-2">{[0, 1, 2, 3].map((i) => <Skeleton key={i} className="h-8" />)}</div>
      ) : visiveis.length === 0 ? (
        <p className="px-2 text-sm text-muted-foreground">{termo ? t.vazioFiltro(filtro.trim()) : t.vazio}</p>
      ) : (
        <div className="grid gap-4">
          {visiveis.map((g) => (
            <section key={g.id} aria-label={g.nome ?? undefined}>
              {g.nome && <h2 className="mb-1 px-2 text-[13px] font-semibold text-muted-foreground">{g.nome}</h2>}
              <ul className="grid gap-0.5">
                {g.canais.map(({ sala, paginas }) => {
                  // Com filtro tudo abre: a pessoa quer ver o que achou.
                  const aberto = !!termo || !fechados.has(sala.sala);
                  const nome = sala.titulo ?? sala.sala;
                  const Icone = sala.tipo === "privado" ? LockIcon : HashIcon;
                  return (
                    <li key={sala.sala}>
                      <div className="group/canal flex items-center">
                        <button type="button" onClick={() => alternar(sala.sala)} aria-expanded={aberto} aria-label={t.canalPaginas(nome, paginas.length)}
                          className={cn(LINHA, "min-w-0 flex-1 font-medium")}>
                          <ChevronRightIcon aria-hidden className={cn("size-3.5 flex-none text-muted-foreground transition-transform", aberto && "rotate-90")} />
                          <Icone aria-hidden className="size-3.5 flex-none text-muted-foreground" />
                          <span className="min-w-0 flex-1 truncate">{nome}</span>
                          <span className="text-xs text-muted-foreground tabular-nums">{paginas.length}</span>
                        </button>
                        <Button size="icon-xs" variant="ghost" aria-label={t.novaEm(nome)} title={t.novaEm(nome)} onClick={() => aoNova(sala.sala)}
                          className="ml-0.5 text-muted-foreground opacity-0 group-hover/canal:opacity-100 focus-visible:opacity-100 max-md:opacity-100">
                          <PlusIcon />
                        </Button>
                      </div>
                      {aberto && (
                        <ul className="mt-0.5 grid gap-0.5 pl-5">
                          {paginas.length === 0 && <li className="px-2 py-1.5 text-xs text-muted-foreground">{t.semPaginas}</li>}
                          {paginas.map((p) => (
                            <li key={p.id}>
                              <Link to="/paginas" search={{ id: p.id }} aria-current={p.id === atual ? "page" : undefined}
                                className={cn(LINHA, p.id === atual ? "bg-muted font-semibold text-foreground" : "text-muted-foreground hover:text-foreground")}>
                                <FileTextIcon aria-hidden className="size-3.5 flex-none" />
                                <span className="min-w-0 flex-1 truncate">{p.titulo}</span>
                                {p.estado === "rascunho" && <span className="size-1.5 flex-none rounded-full bg-acento" title={t.rascunho}><span className="sr-only">{t.rascunho}</span></span>}
                              </Link>
                            </li>
                          ))}
                        </ul>
                      )}
                    </li>
                  );
                })}
              </ul>
            </section>
          ))}
        </div>
      )}
      {!carregando && !termo && vazioCanais.length > 0 && (
        <p className="px-2 text-xs text-muted-foreground">{t.canaisSemPaginas(vazioCanais.length)}</p>
      )}
    </nav>
  );
}
