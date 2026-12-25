import { SendHorizontalIcon } from "lucide-react";
import { useMemo, useState, type FormEvent, type KeyboardEvent } from "react";
import { Button } from "@/components/ui/button";
import { Sheet, SheetContent, SheetDescription, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import { Textarea } from "@/components/ui/textarea";
import { Mensagem } from "@/features/mensagens/Mensagem";
import type { Mensagem as TMensagem } from "@/shared/api/tipos";
import { textos } from "@/shared/lib/textos";
import { mensagensDoFio } from "./fios";

const t = textos.fios;
const TEXTO_MAX = 8000;

interface Props {
  /** Raiz do fio aberto; null fecha o painel. */
  raiz: number | null;
  titulo: string;
  eu: string;
  admin: boolean;
  mensagens: readonly TMensagem[];
  apelidos: ReadonlyMap<string, string>;
  fechar: () => void;
  /** Responde no fio: a resposta cita a raiz, então aparece no canal e aqui. */
  enviar: (texto: string, replyTo: number) => void;
  apagar: (id: number) => void;
  editar: (id: number, texto: string) => Promise<boolean>;
  /** Pula para a mensagem na conversa do canal. */
  verNoCanal: (id: number) => void;
}

/** Fio estilo Slack: a mensagem original no topo, as respostas embaixo e um campo só para elas. */
export default function PainelFio({ raiz, titulo, eu, admin, mensagens, apelidos, fechar, enviar, apagar, editar, verNoCanal }: Props) {
  const fio = useMemo(() => (raiz === null ? null : mensagensDoFio(raiz, mensagens)), [raiz, mensagens]);
  const porId = useMemo(() => new Map(mensagens.map((m) => [m.id, m])), [mensagens]);
  const [texto, setTexto] = useState("");
  const limpo = texto.trim();

  function mandar(e?: FormEvent) {
    e?.preventDefault();
    if (raiz === null || !limpo) return;
    enviar(limpo.slice(0, TEXTO_MAX), raiz);
    setTexto("");
  }
  const aoTeclar = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing) { e.preventDefault(); mandar(); }
  };

  /** Resposta direta à raiz não precisa da citação (o fio já diz a quem responde). */
  const semCitacaoDaRaiz = (m: TMensagem): TMensagem => {
    if (m.reply_to !== raiz) return m;
    const { reply_to: _citada, ...resto } = m;
    return resto;
  };

  return (
    <Sheet open={raiz !== null} onOpenChange={(aberto) => { if (!aberto) { setTexto(""); fechar(); } }}>
      <SheetContent side="right" className="w-full gap-0 data-[side=right]:w-full data-[side=right]:sm:max-w-md">
        <SheetHeader className="border-b pr-12">
          <SheetTitle>{t.titulo}</SheetTitle>
          <SheetDescription>{t.descricao(titulo)}</SheetDescription>
        </SheetHeader>
        <div className="min-h-0 flex-1 overflow-y-auto px-4 py-4">
          {fio && (
            <>
              {fio.raiz ? (
                <div className="grid gap-2">
                  <Mensagem m={fio.raiz} minha={fio.raiz.de === eu} apelido={apelidos.get(fio.raiz.de)}
                    podeApagar={admin || fio.raiz.de === eu} aoApagar={apagar} aoEditar={fio.raiz.de === eu ? editar : undefined} />
                  <Button variant="link" size="xs" className="justify-self-start px-12 text-muted-foreground" onClick={() => verNoCanal(fio.raiz!.id)}>
                    {t.verNoCanal}
                  </Button>
                </div>
              ) : (
                <p className="rounded-lg border border-dashed p-3 text-sm text-muted-foreground">{t.raizFora}</p>
              )}
              <div className="my-4 flex items-center gap-3 text-xs font-medium text-muted-foreground" role="separator">
                <span>{fio.respostas.length > 0 ? t.respostas(fio.respostas.length) : ""}</span>
                <span className="h-px flex-1 bg-border" />
              </div>
              {fio.respostas.length === 0 ? (
                <p className="text-sm text-muted-foreground">{t.semRespostas}</p>
              ) : (
                <ol className="grid gap-5" aria-label={t.respostas(fio.respostas.length)}>
                  {fio.respostas.map((m) => (
                    <li key={m.id}>
                      <Mensagem m={semCitacaoDaRaiz(m)} minha={m.de === eu} apelido={apelidos.get(m.de)}
                        citada={m.reply_to !== undefined && m.reply_to !== raiz ? porId.get(m.reply_to) : undefined}
                        podeApagar={admin || m.de === eu} aoApagar={apagar} aoEditar={m.de === eu ? editar : undefined} />
                    </li>
                  ))}
                </ol>
              )}
            </>
          )}
        </div>
        <form onSubmit={mandar} className="flex-none border-t bg-card p-3 pb-[calc(0.75rem+env(safe-area-inset-bottom))]">
          <div className="flex items-end gap-2 rounded-xl border bg-background p-1.5 focus-within:border-ring focus-within:ring-3 focus-within:ring-ring/50">
            <Textarea value={texto} onChange={(e) => setTexto(e.target.value)} onKeyDown={aoTeclar} maxLength={TEXTO_MAX}
              aria-label={t.campo} placeholder={t.placeholder} rows={1}
              className="max-h-40 min-h-9 resize-none border-0 bg-transparent px-2 py-1.5 shadow-none focus-visible:ring-0 dark:bg-transparent" />
            <Button type="submit" size="icon" className="size-9 flex-none" disabled={!limpo} aria-label={t.enviar}>
              <SendHorizontalIcon />
            </Button>
          </div>
          <p className="mt-1.5 px-1 text-[11px] text-muted-foreground">{t.dica}</p>
        </form>
      </SheetContent>
    </Sheet>
  );
}
