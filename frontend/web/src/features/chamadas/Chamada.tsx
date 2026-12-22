import { PhoneIcon } from "lucide-react";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { semServicoDeChamadas, useChamada } from "./api";
import { entrarNaChamada, useEstadoChamada } from "./estado";
import { textosChamada as t } from "./textos";
import { novaVista } from "./vista";

/** Botão do topo do canal: entra (ou começa) a chamada. Some onde o serviço de chamadas não existe. */
export function BotaoChamada({ sala }: { sala: string }) {
  const { data, error } = useChamada(sala);
  const ch = useEstadoChamada();
  const dentro = ch.sala === sala && ch.fase !== "ociosa";
  if (semServicoDeChamadas(error)) return null;
  if (dentro) return null; // já está nela: palco ou versão minimizada
  const n = data?.participantes.length ?? 0;
  const rotulo = n > 0 ? t.entrarCom(n) : t.iniciar;
  return (
    <Button variant={n > 0 ? "default" : "ghost"} size="sm" aria-label={rotulo} title={rotulo}
      className={cn("size-11 gap-1.5 md:size-auto md:h-9", n === 0 && "text-muted-foreground md:w-9 md:px-0")}
      onClick={() => { novaVista(); void entrarNaChamada(sala); }}>
      <PhoneIcon className={cn("size-4.5", n > 0 && "motion-safe:animate-pulse")} />
      {n > 0 && <span className="hidden tabular-nums md:inline">{n}</span>}
    </Button>
  );
}
