import { DownloadIcon, MonitorUpIcon, SmartphoneIcon } from "lucide-react";
import { useState } from "react";
import { buttonVariants } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { cn } from "@/lib/utils";
import { classeControle, RotuloControle } from "./Controles";
import { linkApp, URL_APK } from "./telaNoCelular";
import { textosChamada } from "./textos";

const t = textosChamada.telaNoCelular;

/** Botão de compartilhar tela no celular: o navegador não captura, então explica e leva para o app (Android). */
export function TelaPeloApp({ sala, modo, desligado }: { sala: string; modo: "app" | "ios"; desligado: boolean }) {
  const [aberto, setAberto] = useState(false);
  return (
    <>
      <button type="button" className={classeControle("normal")} disabled={desligado} aria-haspopup="dialog"
        aria-label={textosChamada.compartilharTela} title={textosChamada.compartilharTela} onClick={() => setAberto(true)}>
        <MonitorUpIcon aria-hidden /><RotuloControle curto={textosChamada.curtos.tela}>{textosChamada.curtos.mostrarTela}</RotuloControle>
      </button>
      <Dialog open={aberto} onOpenChange={setAberto}>
        <DialogContent>
          <DialogHeader>
            <DialogTitle>{textosChamada.compartilharTela}</DialogTitle>
            <DialogDescription>{modo === "app" ? t.android : t.ios}</DialogDescription>
          </DialogHeader>
          {modo === "app" && (
            <DialogFooter>
              <a href={URL_APK} className={cn(buttonVariants({ variant: "outline" }), "h-11 md:h-9")}><DownloadIcon /> {t.baixar}</a>
              <a href={linkApp(sala)} className={cn(buttonVariants(), "h-11 md:h-9")} onClick={() => setAberto(false)}>
                <SmartphoneIcon /> {t.abrir}
              </a>
            </DialogFooter>
          )}
        </DialogContent>
      </Dialog>
    </>
  );
}
