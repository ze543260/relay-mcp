import { Link, useNavigate } from "@tanstack/react-router";
import { BrainIcon, FileCodeIcon, FileTextIcon, HashIcon, KanbanIcon, LoaderIcon, SearchIcon, SearchXIcon } from "lucide-react";
import { useContext, useState, type ReactNode } from "react";
import { FiltroChips } from "@/components/ui/filtro-chips";
import { Input } from "@/components/ui/input";
import { Skeleton } from "@/components/ui/skeleton";
import { LIMITE_COMPLETA, marcar, textoPlano, useBuscaCompleta, type ResultadoBusca } from "@/features/busca/api";
import { Pagina } from "@/features/casca/Pagina";
import { AvatarPessoa } from "@/features/identidade/AvatarPessoa";
import { AbrirPerfilContexto } from "@/features/perfil/api";
import { useSalas } from "@/features/salas/useSalas";
import { haQuanto } from "@/shared/lib/formato";
import { textos } from "@/shared/lib/textos";
import { rotaBusca, TIPOS_BUSCA, type TipoBusca } from "../router";

const t = textos.buscaTotal;
const LINHA = "flex min-h-14 w-full items-center gap-3 border-t py-3 text-left transition-colors hover:text-primary";
const CHAVE: Record<Exclude<TipoBusca, "tudo">, keyof ResultadoBusca> = {
  mensagens: "mensagens", paginas: "artefatos", tarefas: "tarefas", fatos: "fatos", pessoas: "pessoas", salas: "salas",
};

function Marcado({ texto, q }: { texto: string; q: string }) {
  return <>{marcar(texto, q).map((p, i) => p.achou ? <mark key={i} className="rounded-sm bg-acento-fundo text-foreground">{p.t}</mark> : p.t)}</>;
}

function Grupo({ titulo, n, children }: { titulo: string; n: number; children: ReactNode }) {
  if (n === 0) return null;
  return (
    <section aria-label={`${titulo}, ${t.resultados(n)}`}>
      <h2 className="mb-1 flex items-baseline gap-2 text-base font-semibold">{titulo}<span className="text-[13px] font-normal text-muted-foreground tabular-nums">{n}</span></h2>
      <ul>{children}</ul>
    </section>
  );
}

/** Busca em tudo (Confluence/Notion): a mesma rota do Ctrl+K, com filtro por tipo e até 20 de cada. */
export function RotaBusca() {
  const { q: qUrl = "", tipo = "tudo" } = rotaBusca.useSearch();
  const navegar = useNavigate({ from: "/procurar" });
  const abrirPerfil = useContext(AbrirPerfilContexto);
  const { data: salas } = useSalas();
  const [q, setQ] = useState(qUrl);
  const { data: r, isFetching, isPending } = useBuscaCompleta(q);
  const termo = q.trim();
  const canal = (s: string) => salas?.find((x) => x.sala === s)?.titulo ?? s;
  const mudar = (prox: { q?: string; tipo?: TipoBusca }) => {
    const nq = (prox.q ?? q).trim(), nt = prox.tipo ?? tipo;
    void navegar({ search: { ...(nq ? { q: nq } : {}), ...(nt !== "tudo" ? { tipo: nt } : {}) }, replace: true });
  };

  const contagem = (k: TipoBusca): number => !r ? 0 : k === "tudo"
    ? Object.values(CHAVE).reduce((soma, c) => soma + r[c].length, 0)
    : r[CHAVE[k]].length;
  const ver = (k: Exclude<TipoBusca, "tudo">) => tipo === "tudo" || tipo === k;
  const total = contagem(tipo);
  const noLimite = !!r && Object.values(CHAVE).some((c) => r[c].length >= LIMITE_COMPLETA);

  return (
    <Pagina titulo={t.titulo} descricao={t.descricao}>
      <form role="search" onSubmit={(e) => { e.preventDefault(); mudar({}); }} className="grid gap-3">
        <div className="relative">
          <SearchIcon aria-hidden className="pointer-events-none absolute top-1/2 left-3.5 size-5 -translate-y-1/2 text-muted-foreground" />
          <Input autoFocus type="search" value={q} aria-label={t.campo} placeholder={t.placeholder} enterKeyHint="search"
            onChange={(e) => { setQ(e.target.value); mudar({ q: e.target.value }); }}
            className="h-12 rounded-xl pr-10 pl-11 text-base md:text-base" />
          {isFetching && <LoaderIcon aria-hidden className="absolute top-1/2 right-3.5 size-4.5 -translate-y-1/2 animate-spin text-muted-foreground" />}
        </div>
        <FiltroChips rotulo={t.filtros} valor={tipo} aoMudar={(x) => mudar({ tipo: x })}
          opcoes={TIPOS_BUSCA.map((k) => ({ valor: k, rotulo: t.tipos[k], contagem: termo.length >= 2 ? contagem(k) : 0 }))} />
      </form>
      <p className="sr-only" aria-live="polite">{r && termo.length >= 2 && !isFetching ? t.resultados(total) : ""}</p>

      {termo.length < 2 ? (
        <p className="text-muted-foreground">{t.curto}</p>
      ) : isPending ? (
        <div className="grid gap-2">{[0, 1, 2, 3].map((i) => <Skeleton key={i} className="h-14" />)}</div>
      ) : r && total === 0 ? (
        <div className="grid justify-items-center gap-2 rounded-xl border border-dashed px-6 py-12 text-center">
          <SearchXIcon aria-hidden className="size-8 text-muted-foreground" />
          <p className="font-semibold">{t.vazio(termo)}</p>
          <p className="max-w-md text-sm text-muted-foreground">{t.vazioDica}</p>
        </div>
      ) : r && (
        <div className="grid gap-8">
          {ver("mensagens") && (
            <Grupo titulo={t.tipos.mensagens} n={r.mensagens.length}>
              {r.mensagens.map((m) => (
                <li key={m.id}>
                  <Link to="/s/$sala" params={{ sala: m.sala }} search={{ msg: m.id }} className={LINHA}>
                    <AvatarPessoa nome={m.de} tamanho={32} />
                    <span className="grid min-w-0 flex-1">
                      <span className="line-clamp-2 [overflow-wrap:anywhere]"><Marcado texto={textoPlano(m.texto)} q={termo} /></span>
                      <span className="truncate text-[13px] text-muted-foreground">{t.deEm(m.de, canal(m.sala), haQuanto(Date.parse(m.criado_em)))}</span>
                    </span>
                  </Link>
                </li>
              ))}
            </Grupo>
          )}
          {ver("paginas") && (
            <Grupo titulo={t.tipos.paginas} n={r.artefatos.length}>
              {r.artefatos.map((a) => {
                const pagina = a.tipo === "markdown";
                const Icone = pagina ? FileTextIcon : FileCodeIcon;
                const corpo = (
                  <>
                    <Icone aria-hidden className="size-4.5 flex-none text-muted-foreground" />
                    <span className="grid min-w-0 flex-1">
                      <span className="truncate font-medium"><Marcado texto={a.titulo} q={termo} /></span>
                      <span className="truncate text-[13px] text-muted-foreground">{t.emCanal(canal(a.sala))}, {textos.artefatos.tipos[a.tipo as keyof typeof textos.artefatos.tipos] ?? a.tipo}</span>
                    </span>
                  </>
                );
                return (
                  <li key={a.id}>
                    {pagina ? <Link to="/paginas" search={{ id: a.id }} className={LINHA}>{corpo}</Link>
                      : <Link to="/s/$sala" params={{ sala: a.sala }} search={{ aba: "artefatos", artefato: a.id }} className={LINHA}>{corpo}</Link>}
                  </li>
                );
              })}
            </Grupo>
          )}
          {ver("tarefas") && (
            <Grupo titulo={t.tipos.tarefas} n={r.tarefas.length}>
              {r.tarefas.map((x) => (
                <li key={x.id}>
                  <Link to="/s/$sala" params={{ sala: x.sala }} search={{ aba: "quadro", tarefa: x.id }} className={LINHA}>
                    <KanbanIcon aria-hidden className="size-4.5 flex-none text-muted-foreground" />
                    <span className="grid min-w-0 flex-1">
                      <span className="truncate font-medium"><Marcado texto={x.titulo} q={termo} /></span>
                      <span className="truncate text-[13px] text-muted-foreground">
                        {t.emCanal(canal(x.sala))}, {(textos.equipe.colunas[x.status as keyof typeof textos.equipe.colunas] ?? x.status).toLowerCase()}
                      </span>
                    </span>
                  </Link>
                </li>
              ))}
            </Grupo>
          )}
          {ver("fatos") && (
            <Grupo titulo={t.tipos.fatos} n={r.fatos.length}>
              {r.fatos.map((f) => (
                <li key={f.id}>
                  <Link to="/s/$sala" params={{ sala: f.sala }} search={{ aba: "memoria" }} className={LINHA}>
                    <BrainIcon aria-hidden className="size-4.5 flex-none text-muted-foreground" />
                    <span className="grid min-w-0 flex-1">
                      <span className="line-clamp-2"><Marcado texto={`${f.sujeito} ${f.predicado} ${f.objeto}`} q={termo} /></span>
                      <span className="truncate text-[13px] text-muted-foreground">{t.emCanal(canal(f.sala))}</span>
                    </span>
                  </Link>
                </li>
              ))}
            </Grupo>
          )}
          {ver("pessoas") && (
            <Grupo titulo={t.tipos.pessoas} n={r.pessoas.length}>
              {r.pessoas.map((p) => (
                <li key={p.nome}>
                  <button type="button" onClick={() => abrirPerfil(p.nome)} aria-label={textos.perfil.abrir(p.apelido ?? p.nome)} className={LINHA}>
                    <AvatarPessoa nome={p.nome} tamanho={32} />
                    <span className="grid min-w-0 flex-1">
                      <span className="truncate font-medium"><Marcado texto={p.apelido ?? p.nome} q={termo} /></span>
                      {p.apelido && <span className="truncate font-mono text-xs text-muted-foreground">{p.nome}</span>}
                    </span>
                  </button>
                </li>
              ))}
            </Grupo>
          )}
          {ver("salas") && (
            <Grupo titulo={t.tipos.salas} n={r.salas.length}>
              {r.salas.map((s) => (
                <li key={s}>
                  <Link to="/s/$sala" params={{ sala: s }} search={{}} className={LINHA}>
                    <HashIcon aria-hidden className="size-4.5 flex-none text-muted-foreground" />
                    <span className="truncate font-medium"><Marcado texto={canal(s)} q={termo} /></span>
                  </Link>
                </li>
              ))}
            </Grupo>
          )}
          {noLimite && <p className="text-xs text-muted-foreground">{t.noLimite}</p>}
        </div>
      )}
    </Pagina>
  );
}
