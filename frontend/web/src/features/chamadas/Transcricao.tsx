import { CaptionsIcon, CaptionsOffIcon, LoaderIcon } from "lucide-react";
import { useState } from "react";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { textos } from "@/shared/lib/textos";
import { alternarTranscricao } from "./api";
import { useEstadoChamada } from "./estado";
import { textosChamada } from "./textos";

const t = textosChamada.transcricao;

function useAlternar(sala: string | null) {
  const [enviando, setEnviando] = useState(false);
  const alternar = async (ligar: boolean) => {
    if (!sala) return;
    setEnviando(true);
    try {
      await alternarTranscricao(sala, ligar);
    } catch (e) {
      avisar("erro", traduzirErro(e).mensagem || t.falhou);
    } finally {
      setEnviando(false);
    }
  };
  return { enviando, alternar };
}

/** Botão na faixa da chamada: liga (com confirmação) ou para a transcrição. */
export function BotaoTranscricao() {
  const ch = useEstadoChamada();
  const { enviando, alternar } = useAlternar(ch.sala);
  const [confirmando, setConfirmando] = useState(false);
  const ligada = ch.transcricao !== null;
  const rotulo = ligada ? t.parar : t.ligar;
  return (
    <>
      <Button variant={ligada ? "default" : "outline"} size="icon" className="size-11 md:size-8"
        disabled={ch.fase !== "conectada" || enviando} aria-pressed={ligada} aria-label={rotulo} title={rotulo}
        onClick={() => (ligada ? void alternar(false) : setConfirmando(true))}>
        {enviando ? <LoaderIcon className="animate-spin" /> : ligada ? <CaptionsOffIcon /> : <CaptionsIcon />}
      </Button>
      <AlertDialog open={confirmando} onOpenChange={setConfirmando}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t.ligar}</AlertDialogTitle>
            <AlertDialogDescription>{t.confirmar}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{textos.conversa.cancelar}</AlertDialogCancel>
            <AlertDialogAction onClick={() => { setConfirmando(false); void alternar(true); }}>{t.ligarCurto}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}

/** Aviso para todos na chamada enquanto a transcrição está ligada, com o botão de parar à mão. */
export function FaixaTranscricao() {
  const ch = useEstadoChamada();
  const { enviando, alternar } = useAlternar(ch.sala);
  if (!ch.transcricao) return null;
  const hora = ch.transcricao.desde
    ? new Date(ch.transcricao.desde * 1000).toLocaleTimeString("pt-BR", { hour: "2-digit", minute: "2-digit" })
    : "";
  return (
    <div role="status" aria-live="polite"
      className="mt-2 flex flex-wrap items-center gap-x-3 gap-y-1.5 rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-[13px]">
      <span aria-hidden className="size-2.5 flex-none rounded-full bg-destructive motion-safe:animate-pulse" />
      <span className="min-w-0 flex-1">
        <b className="font-semibold">{t.aviso(ch.transcricao.por || "alguém", hora)}</b>{" "}
        <span className="text-muted-foreground">{t.detalhe}</span>
      </span>
      <Button size="sm" variant="outline" disabled={enviando} onClick={() => void alternar(false)}>
        {enviando ? <LoaderIcon className="animate-spin" /> : <CaptionsOffIcon />}{t.parar}
      </Button>
    </div>
  );
}
