import { CaptionsIcon, CaptionsOffIcon, LoaderIcon } from "lucide-react";
import { useState } from "react";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { cn } from "@/lib/utils";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { textos } from "@/shared/lib/textos";
import { alternarTranscricao, useChamada } from "./api";
import { classeControle, RotuloControle } from "./Controles";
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

/** Liga (com confirmação) ou para a transcrição. `compacto`: só o ícone, no topo do celular. */
export function BotaoTranscricao({ compacto }: { compacto?: boolean }) {
  const ch = useEstadoChamada();
  const { enviando, alternar } = useAlternar(ch.sala);
  const { data } = useChamada(ch.sala ?? "", ch.sala !== null);
  const [confirmando, setConfirmando] = useState(false);
  const ligada = ch.transcricao !== null;
  const rotulo = ligada ? t.parar : t.ligar;
  return (
    <>
      <button type="button" disabled={ch.fase !== "conectada" || enviando} aria-pressed={ligada} aria-label={rotulo} title={rotulo}
        className={compacto ? cn("grid size-11 place-items-center rounded-lg transition-colors disabled:opacity-50 [&>svg]:size-5", ligada ? "text-primary" : "text-muted-foreground") : classeControle(ligada ? "ativo" : "normal")}
        onClick={() => (ligada ? void alternar(false) : setConfirmando(true))}>
        {enviando ? <LoaderIcon aria-hidden className="animate-spin" /> : ligada ? <CaptionsOffIcon aria-hidden /> : <CaptionsIcon aria-hidden />}
        {!compacto && <RotuloControle curto={t.ligarCurto}>{ligada ? t.parar : t.ligarCurto}</RotuloControle>}
      </button>
      <AlertDialog open={confirmando} onOpenChange={setConfirmando}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t.ligar}</AlertDialogTitle>
            <AlertDialogDescription>{t.confirmar(data?.transcricao_externa)}</AlertDialogDescription>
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

/** Aviso para todos na chamada enquanto a transcrição está ligada. Parar fica nos controles, à vista de todos. */
export function FaixaTranscricao() {
  const { transcricao } = useEstadoChamada();
  if (!transcricao) return null;
  const hora = transcricao.desde
    ? new Date(transcricao.desde * 1000).toLocaleTimeString("pt-BR", { hour: "2-digit", minute: "2-digit" })
    : "";
  return (
    <p role="status" className="flex flex-none items-center gap-3 rounded-xl border border-destructive bg-card px-3.5 py-2 text-[13px] md:text-sm">
      <span aria-hidden className="size-2.5 flex-none rounded-full bg-destructive motion-safe:animate-pulse" />
      <span className="min-w-0"><b className="font-semibold">{t.aviso(transcricao.por || "alguém", hora)}</b> <span className="text-muted-foreground">{t.detalhe(transcricao.externa)}</span>
        {transcricao.acompanham && <> <b className="font-semibold">{t.acompanham(transcricao.acompanham)}</b></>}</span>
    </p>
  );
}
