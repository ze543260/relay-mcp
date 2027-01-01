import { LoaderIcon, MicIcon, SendIcon, SquareIcon, TypeIcon, XIcon } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { traduzirErro } from "@/shared/api/erros";
import type { Anexo } from "@/shared/api/tipos";
import { avisar } from "@/shared/lib/avisar";
import { textos } from "@/shared/lib/textos";
import { subirAudio, transcrever } from "./api";
import { relogio, useGravador } from "./gravador";
import { Onda } from "./Onda";

const t = textos.audio;
const toque = typeof matchMedia === "function" ? matchMedia("(pointer: coarse)") : null;
/** Segurar menos que isso no celular é um toque: a gravação continua até tocar de novo. */
const SEGURAR_MS = 400;

type Gravador = ReturnType<typeof useGravador>;

/** Botão do microfone no compositor. Web: clique começa e outro para (ou Ctrl/⌘+Shift+M). Celular: segurar grava. */
export function BotaoMicrofone({ g, desabilitado }: { g: Gravador; desabilitado?: boolean }) {
  const apertou = useRef(0);
  useEffect(() => {
    const atalho = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.shiftKey && e.key.toLowerCase() === "m") {
        e.preventDefault();
        if (g.fase === "gravando") g.parar(); else if (g.fase === "parado" && !desabilitado) void g.comecar();
      }
    };
    window.addEventListener("keydown", atalho);
    return () => window.removeEventListener("keydown", atalho);
  }, [g, desabilitado]);
  useEffect(() => {
    if (!g.erro) return;
    avisar("erro", g.erro === "permissao" ? t.semPermissao : t.semMicrofone);
    g.limparErro();
  }, [g]);

  if (g.fase !== "parado" && g.fase !== "pedindo") return null;
  return (
    <Button type="button" variant="ghost" size="icon" aria-label={t.gravar} title={`${t.gravar} (Ctrl+Shift+M)`} disabled={desabilitado || g.fase === "pedindo"}
      className="size-11 flex-none text-muted-foreground md:size-10 touch-none select-none"
      onPointerDown={(e) => { if (toque?.matches && e.pointerType === "touch") { apertou.current = Date.now(); void g.comecar(); } }}
      onPointerUp={(e) => { if (e.pointerType === "touch" && Date.now() - apertou.current > SEGURAR_MS) g.parar(); }}
      onClick={(e) => { if ((e.nativeEvent as PointerEvent).pointerType !== "touch") void g.comecar(); }}>
      {g.fase === "pedindo" ? <LoaderIcon className="size-5 animate-spin" /> : <MicIcon className="size-5" />}
    </Button>
  );
}

/** No lugar da caixa de texto enquanto grava e depois, para escolher: texto para revisar ou áudio na sala. */
export function BarraGravacao({ g, sala, aoInserirTexto, aoEnviarAudio }: {
  g: Gravador; sala: string; aoInserirTexto: (texto: string) => void; aoEnviarAudio: (anexo: Anexo) => void;
}) {
  const [ocupado, setOcupado] = useState<"texto" | "audio" | null>(null);
  const [progresso, setProgresso] = useState(0);
  if (g.fase !== "gravando" && g.fase !== "pronto") return null;

  async function comoTexto() {
    if (!g.gravacao) return;
    setOcupado("texto");
    try {
      const texto = (await transcrever(sala, g.gravacao)).trim();
      if (!texto) return avisar("erro", t.semFala);
      aoInserirTexto(texto);
      g.descartar();
    } catch (e) {
      avisar("erro", traduzirErro(e).mensagem || t.falhouTranscrever);
    } finally {
      setOcupado(null);
    }
  }

  async function comoAudio() {
    if (!g.gravacao) return;
    setOcupado("audio");
    try {
      aoEnviarAudio(await subirAudio(g.gravacao, setProgresso));
      g.descartar();
    } catch (e) {
      avisar("erro", traduzirErro(e).mensagem || t.falhouEnviar);
    } finally {
      setOcupado(null);
      setProgresso(0);
    }
  }

  const gravando = g.fase === "gravando";
  return (
    <div className="flex min-h-11 flex-1 flex-wrap items-center gap-2 px-1.5 py-1 md:min-h-10" role="group" aria-label={t.rotulo}>
      <p className="sr-only" aria-live="polite">{gravando ? t.gravando : t.gravado(relogio(g.gravacao?.duracao_ms ?? 0))}</p>
      <Button type="button" variant="ghost" size="icon" aria-label={t.descartar} title={t.descartar} disabled={ocupado !== null}
        onClick={g.descartar} className="size-11 flex-none text-muted-foreground md:size-10"><XIcon className="size-5" /></Button>
      <span aria-hidden className={cn("size-2.5 flex-none rounded-full", gravando ? "bg-destructive motion-safe:animate-pulse" : "bg-muted-foreground")} />
      <span className="w-10 flex-none font-mono text-sm tabular-nums">{relogio(gravando ? g.ms : (g.gravacao?.duracao_ms ?? 0))}</span>
      <Onda barras={gravando ? g.aoVivo : (g.gravacao?.onda ?? [])} className="h-7 min-w-16 flex-1" />
      {gravando ? (
        <Button type="button" size="sm" onClick={g.parar} className="h-11 gap-1.5 md:h-9"><SquareIcon className="size-4" />{t.parar}</Button>
      ) : (
        <span className="flex flex-none gap-2">
          <Button type="button" variant="outline" size="sm" disabled={ocupado !== null} onClick={() => void comoTexto()} className="h-11 gap-1.5 md:h-9">
            {ocupado === "texto" ? <LoaderIcon className="size-4 animate-spin" /> : <TypeIcon className="size-4" />}{t.comoTexto}
          </Button>
          <Button type="button" size="sm" disabled={ocupado !== null} onClick={() => void comoAudio()} className="h-11 gap-1.5 md:h-9">
            {ocupado === "audio" ? <LoaderIcon className="size-4 animate-spin" /> : <SendIcon className="size-4" />}
            {ocupado === "audio" && progresso > 0 ? `${Math.round(progresso * 100)}%` : t.comoAudio}
          </Button>
        </span>
      )}
    </div>
  );
}
