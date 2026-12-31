import { ExternalLinkIcon, HistoryIcon, Undo2Icon } from "lucide-react";
import { useState } from "react";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Skeleton } from "@/components/ui/skeleton";
import { cn } from "@/lib/utils";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { haQuanto } from "@/shared/lib/formato";
import { textos } from "@/shared/lib/textos";
import { useDesfazer, useExecucao, useExecucaoDoItem, useExecucoes, type Execucao, type Passo } from "./api";

const t = textos.execucoes;
const falhou = (e: unknown) => avisar("erro", traduzirErro(e).mensagem);
const quando = (iso: string) => haQuanto(Date.parse(iso));

/** Linha do tempo das execuções do agente, no perfil dele. Some quando quem vê não tem acesso (404). */
export function ExecucoesDoAgente({ agente }: { agente: string }) {
  const { data, isPending, isError } = useExecucoes(agente);
  const [aberta, setAberta] = useState<string | null>(null);
  if (isError) return null;
  return (
    <section className="grid gap-2">
      <h3 className="flex items-center gap-1.5 text-xs font-medium text-muted-foreground">
        <HistoryIcon className="size-3.5" aria-hidden />{t.titulo(data?.length ?? 0)}
      </h3>
      {isPending ? <Skeleton className="h-16" /> : !data?.length ? <p className="text-[13px] text-muted-foreground">{t.vazio}</p> : (
        <ol className="grid">
          {data.map((x) => <LinhaExecucao key={x.id} x={x} abrir={() => setAberta(x.id)} />)}
        </ol>
      )}
      <DetalheExecucao id={aberta} fechar={() => setAberta(null)} />
    </section>
  );
}

function LinhaExecucao({ x, abrir }: { x: Execucao; abrir: () => void }) {
  return (
    <li>
      <button type="button" onClick={abrir}
        className="-mx-2 flex min-h-11 w-[calc(100%+1rem)] items-center gap-3 rounded-lg px-2 py-1.5 text-left transition-colors hover:bg-muted md:min-h-10">
        <span aria-hidden className={cn("size-2 flex-none rounded-full", x.desfeita_em ? "bg-muted-foreground/40" : "bg-primary")} />
        <span className="min-w-0 flex-1">
          <span className={cn("block truncate text-sm", x.desfeita_em && "text-muted-foreground line-through")}>
            {t.passos(x.passos)} {t.origem(x.origem)}
          </span>
          <span className="block truncate text-xs text-muted-foreground">
            {quando(x.fim)}{x.externos > 0 && ` · ${t.externos(x.externos)}`}{x.desfeita_em && ` · ${t.desfeita(x.desfeita_por)}`}
          </span>
        </span>
      </button>
    </li>
  );
}

/** Item de menu "Ver execução" de uma mensagem ou tarefa feita por agente. */
export function VerExecucaoDoItem({ area, alvo, fechar }: { area: "msg" | "tarefa"; alvo: number; fechar: () => void }) {
  const { data, isPending } = useExecucaoDoItem(area, alvo);
  const id = data?.[0]?.id ?? null;
  if (!isPending && id === null) {
    return (
      <Dialog open onOpenChange={(a) => { if (!a) fechar(); }}>
        <DialogContent className="sm:max-w-sm">
          <DialogHeader><DialogTitle>{t.verExecucao}</DialogTitle><DialogDescription>{t.semExecucao}</DialogDescription></DialogHeader>
        </DialogContent>
      </Dialog>
    );
  }
  return <DetalheExecucao id={id} fechar={fechar} />;
}

/** O que o agente fez, passo a passo, com desfazer de tudo ou de um passo. */
export function DetalheExecucao({ id, fechar }: { id: string | null; fechar: () => void }) {
  const { data: x, isPending } = useExecucao(id);
  const desfazer = useDesfazer();
  const [confirmando, setConfirmando] = useState(false);
  const pendentes = (x?.itens ?? []).filter((p) => p.operacao !== "externo" && !p.desfeito_em);
  const externos = (x?.itens ?? []).filter((p) => p.operacao === "externo");

  const rodar = (passos?: number[]) => {
    if (!id) return;
    desfazer.mutate({ id, passos }, {
      onSuccess: (s) => { setConfirmando(false); avisar(s.conflitos.length ? "info" : "sucesso", t.resultado(s.desfeitos.length, s.conflitos.length)); },
      onError: falhou,
    });
  };

  return (
    <Dialog open={id !== null} onOpenChange={(a) => { if (!a) fechar(); }}>
      <DialogContent className="sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>{x ? t.detalhe(x.agente) : t.verExecucao}</DialogTitle>
          <DialogDescription>{t.detalheAjuda}</DialogDescription>
        </DialogHeader>
        {isPending || !x ? <Skeleton className="h-40" /> : (
          <>
            <ol className="max-h-[55vh] divide-y overflow-y-auto rounded-lg border">
              {x.itens.map((p) => <LinhaPasso key={p.id} p={p} desfazer={() => rodar([p.id])} ocupado={desfazer.isPending} />)}
            </ol>
            {x.restritos > 0 && <p className="text-xs text-muted-foreground">{t.restritos(x.restritos)}</p>}
            {pendentes.length > 0 && (
              <div className="flex justify-end">
                <Button variant="destructive" className="h-11 md:h-10" disabled={desfazer.isPending} onClick={() => setConfirmando(true)}>
                  <Undo2Icon />{t.desfazerTudo}
                </Button>
              </div>
            )}
          </>
        )}
        <AlertDialog open={confirmando} onOpenChange={setConfirmando}>
          <AlertDialogContent>
            <AlertDialogHeader>
              <AlertDialogTitle>{t.confirmarTitulo}</AlertDialogTitle>
              <AlertDialogDescription>{t.confirmarDescricao(pendentes.length, externos.length)}</AlertDialogDescription>
            </AlertDialogHeader>
            <AlertDialogFooter>
              <AlertDialogCancel>{textos.conversa.cancelar}</AlertDialogCancel>
              <AlertDialogAction variant="destructive" onClick={() => rodar()}>{t.desfazerTudo}</AlertDialogAction>
            </AlertDialogFooter>
          </AlertDialogContent>
        </AlertDialog>
      </DialogContent>
    </Dialog>
  );
}

function LinhaPasso({ p, desfazer, ocupado }: { p: Passo; desfazer: () => void; ocupado: boolean }) {
  const externo = p.operacao === "externo";
  return (
    <li className="flex min-h-12 items-start gap-3 px-3 py-2.5">
      <div className="min-w-0 flex-1">
        <p className={cn("text-sm [overflow-wrap:anywhere]", p.desfeito_em && "text-muted-foreground line-through")}>
          <span className="font-medium">{t.operacoes[p.operacao]} {t.areas[p.area] ?? p.area}</span>
          {externo ? `: ${p.descricao ?? ""}` : p.resumo ? `: ${p.resumo}` : ""}
        </p>
        <p className="text-xs text-muted-foreground">
          {quando(p.quando)}{p.sala && ` · #${p.sala}`}{p.campos?.length ? ` · ${t.campos(p.campos)}` : ""}
        </p>
      </div>
      {externo ? (
        <Badge variant="outline" className="mt-0.5">
          {p.link ? <a href={p.link} target="_blank" rel="noreferrer" className="inline-flex items-center gap-1">{t.aMao}<ExternalLinkIcon /></a> : t.aMao}
        </Badge>
      ) : p.desfeito_em ? (
        <Badge variant="outline" className="mt-0.5">{t.desfeito}</Badge>
      ) : (
        <Button variant="ghost" size="sm" className="h-10 md:h-8" disabled={ocupado} onClick={desfazer}>{t.desfazer}</Button>
      )}
    </li>
  );
}
