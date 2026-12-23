import { Link, useNavigate } from "@tanstack/react-router";
import { AtSignIcon, CornerDownRightIcon, GavelIcon, InboxIcon, MailIcon, type LucideIcon } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { FiltroChips } from "@/components/ui/filtro-chips";
import { Label } from "@/components/ui/label";
import { Skeleton } from "@/components/ui/skeleton";
import { contar, FILTROS, filtrar, porDia, type ItemAtividade } from "@/features/atividade/atividade";
import { useAtividade } from "@/features/atividade/useAtividade";
import { Pagina } from "@/features/casca/Pagina";
import { AvatarPessoa } from "@/features/identidade/AvatarPessoa";
import { useDecidirFato } from "@/features/memoria/api";
import { semWikilinks } from "@/features/paginas/paginas";
import { cn } from "@/lib/utils";
import { haQuanto, horaDe, resumo } from "@/shared/lib/formato";
import { textos } from "@/shared/lib/textos";
import { rotaAtividade } from "../router";

const t = textos.atividade;
const ICONE: Record<ItemAtividade["tipo"], LucideIcon> = { mencao: AtSignIcon, resposta: CornerDownRightIcon, direta: MailIcon, decisao: GavelIcon };

const fmtDia = new Intl.DateTimeFormat("pt-BR", { weekday: "long", day: "numeric", month: "long" });
function rotuloDia(dia: string): string {
  const hoje = new Date().toLocaleDateString("sv-SE");
  const ontem = new Date(Date.now() - 86_400_000).toLocaleDateString("sv-SE");
  if (dia === hoje) return textos.conversa.hoje;
  if (dia === ontem) return textos.conversa.ontem;
  const d = fmtDia.format(new Date(`${dia}T12:00:00`)).replace("-feira", "");
  return d.charAt(0).toUpperCase() + d.slice(1);
}

function cabecalho(x: ItemAtividade): string {
  const canal = x.sala.titulo ?? x.sala.sala;
  if (x.tipo === "decisao") return t.decisao(x.fato.autor, canal);
  const de = x.mensagem.de;
  return x.tipo === "direta" ? t.direta(de, canal) : x.tipo === "resposta" ? t.respondeu(de, canal) : t.mencionou(de, canal);
}

function Linha({ item }: { item: ItemAtividade }) {
  const navegar = useNavigate();
  const decidir = useDecidirFato(item.sala.sala);
  const Icone = ICONE[item.tipo];
  const autor = item.tipo === "decisao" ? item.fato.autor : item.mensagem.de;
  const params = { sala: item.sala.sala };
  const destino = item.tipo === "decisao" ? { aba: "memoria" as const }
    : item.tipo === "resposta" && item.raiz ? { fio: item.raiz } : { msg: item.mensagem.id };
  const abrir = () => void navegar({ to: "/s/$sala", params, search: destino });

  return (
    <li className={cn("group relative flex gap-3 rounded-xl border p-3.5 transition-colors hover:bg-muted/40 md:p-4", item.naoLida ? "bg-card" : "border-transparent")}>
      <span className="relative flex-none self-start">
        <AvatarPessoa nome={autor} tamanho={40} />
        <span className="absolute -right-1 -bottom-1 grid size-5 place-items-center rounded-full border-2 border-background bg-muted text-muted-foreground">
          <Icone aria-hidden className="size-3" />
        </span>
      </span>
      <div className="grid min-w-0 flex-1 gap-1">
        <div className="flex items-baseline gap-2">
          {/* O cabeçalho é o alvo do clique: a linha inteira fica clicável sem aninhar botões. */}
          {item.tipo === "decisao" ? (
            <p className={cn("min-w-0 flex-1 truncate text-sm", item.naoLida ? "font-semibold" : "text-muted-foreground")}>{cabecalho(item)}</p>
          ) : (
            <Link to="/s/$sala" params={params} search={destino}
              className={cn("min-w-0 flex-1 truncate text-sm after:absolute after:inset-0 after:rounded-xl focus-visible:outline-none focus-visible:after:ring-3 focus-visible:after:ring-ring/50", item.naoLida ? "font-semibold" : "text-muted-foreground")}>
              {cabecalho(item)}
            </Link>
          )}
          <time dateTime={new Date(item.ms).toISOString()} title={horaDe(item.ms)} className="flex-none text-xs text-muted-foreground tabular-nums">{haQuanto(item.ms)}</time>
          {item.naoLida && <span className="size-2 flex-none self-center rounded-full bg-primary"><span className="sr-only">{t.naoLida}</span></span>}
        </div>
        <p className="line-clamp-2 text-[15px] leading-[22px] [overflow-wrap:anywhere]">
          {item.tipo === "decisao" ? textos.inicio.guardar(`${item.fato.sujeito} ${item.fato.predicado} ${item.fato.objeto}`) : resumo(semWikilinks(item.mensagem.texto), 220)}
        </p>
        {item.tipo === "decisao" && (
          <div className="relative z-10 mt-1.5 flex flex-wrap gap-2">
            <Button size="sm" disabled={decidir.isPending} onClick={() => decidir.mutate({ id: item.fato.id, acao: "confirmar" })}>{textos.inicio.confirmar}</Button>
            <Button size="sm" variant="outline" disabled={decidir.isPending} onClick={() => decidir.mutate({ id: item.fato.id, acao: "rejeitar" })}>{textos.inicio.recusar}</Button>
            <Button size="sm" variant="ghost" onClick={abrir}>{t.abrir}</Button>
          </div>
        )}
      </div>
    </li>
  );
}

/** Atividade (estilo Slack): tudo que é comigo nos canais recentes, com filtro por tipo. */
export function RotaAtividade() {
  const { filtro = "tudo", naoLidas = false } = rotaAtividade.useSearch();
  const navegar = useNavigate({ from: "/atividade" });
  const { itens, canais, carregando } = useAtividade();
  const n = contar(itens);
  const visiveis = filtrar(itens, filtro, naoLidas);
  const mudar = (prox: { filtro?: typeof filtro; naoLidas?: boolean }) => {
    const f = prox.filtro ?? filtro, nl = prox.naoLidas ?? naoLidas;
    void navegar({ search: { ...(f !== "tudo" ? { filtro: f } : {}), ...(nl ? { naoLidas: true } : {}) }, replace: true });
  };

  return (
    <Pagina titulo={t.titulo} descricao={t.descricao}>
      <div className="flex flex-wrap items-center justify-between gap-3">
        <FiltroChips rotulo={t.filtros} valor={filtro} aoMudar={(f) => mudar({ filtro: f })}
          opcoes={FILTROS.map((f) => ({ valor: f, rotulo: t.tipos[f], contagem: n[f] }))} />
        <Label className="flex min-h-11 cursor-pointer items-center gap-2 text-sm font-medium md:min-h-8">
          <Checkbox checked={naoLidas} onCheckedChange={(v) => mudar({ naoLidas: v })} />
          {t.soNaoLidas}
        </Label>
      </div>
      {carregando ? (
        <div className="grid gap-2.5">{[0, 1, 2].map((i) => <Skeleton key={i} className="h-21 rounded-xl" />)}</div>
      ) : visiveis.length === 0 ? (
        <div className="grid justify-items-center gap-2 rounded-xl border border-dashed px-6 py-12 text-center">
          <InboxIcon aria-hidden className="size-8 text-muted-foreground" />
          <p className="font-semibold">{itens.length === 0 ? t.vazio : t.vazioFiltro}</p>
          {itens.length === 0 && <p className="max-w-md text-sm text-muted-foreground">{t.vazioDica}</p>}
        </div>
      ) : (
        <div className="grid gap-6">
          {porDia(visiveis).map(([dia, doDia]) => (
            <section key={dia} aria-labelledby={`dia-${dia}`}>
              <h2 id={`dia-${dia}`} className="mb-2 text-[13px] font-semibold text-muted-foreground">{rotuloDia(dia)}</h2>
              <ul className="grid gap-1.5">{doDia.map((x) => <Linha key={x.chave} item={x} />)}</ul>
            </section>
          ))}
        </div>
      )}
      {!carregando && canais > 0 && <p className="text-xs text-muted-foreground">{t.janela(canais)}</p>}
    </Pagina>
  );
}
