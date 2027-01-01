import { useQueryClient } from "@tanstack/react-query";
import { CheckIcon, PencilIcon, XIcon } from "lucide-react";
import { useState } from "react";
import { Button } from "@/components/ui/button";
import { traduzirErro } from "@/shared/api/erros";
import type { Mensagem } from "@/shared/api/tipos";
import { avisar } from "@/shared/lib/avisar";
import { textos } from "@/shared/lib/textos";
import { decidirAudio } from "./api";

const t = textos.audio;

/** O "1 toque": o autor manda o áudio ao(s) agente(s) citado(s) ou só o mantém. Os outros veem que espera o autor. */
export function ConfirmacaoAudio({ m, minha, aoEditar }: { m: Mensagem; minha: boolean; aoEditar?: () => void }) {
  const qc = useQueryClient();
  const [enviando, setEnviando] = useState(false);
  const p = m.pedido_audio;
  if (!p || p.estado !== "pendente" || m.transcrevendo) return null;
  const nomes = p.agentes.map((a) => `@${a}`).join(", ");
  if (!minha) return <p className="mt-1 text-xs text-muted-foreground">{t.aguardando(m.de)}</p>;

  const decidir = async (acao: "aprovar" | "negar") => {
    setEnviando(true);
    try {
      await decidirAudio(p.id, acao);
      void qc.invalidateQueries({ queryKey: ["pedidos"] });
    } catch (e) {
      avisar("erro", traduzirErro(e).mensagem || t.falhouDecidir);
    } finally {
      setEnviando(false);
    }
  };
  return (
    <div role="group" aria-label={t.confirmar} className="mt-1.5 flex flex-wrap gap-2">
      <p className="sr-only" aria-live="polite">{t.aguardandoVoce(nomes)}</p>
      <Button size="sm" disabled={enviando} onClick={() => void decidir("aprovar")} className="h-11 gap-1.5 md:h-8"><CheckIcon className="size-4" />{t.enviarPara(nomes)}</Button>
      {aoEditar && <Button size="sm" variant="outline" disabled={enviando} onClick={aoEditar} className="h-11 gap-1.5 md:h-8"><PencilIcon className="size-4" />{t.editar}</Button>}
      <Button size="sm" variant="ghost" disabled={enviando} onClick={() => void decidir("negar")} className="h-11 gap-1.5 md:h-8"><XIcon className="size-4" />{t.soAudio}</Button>
    </div>
  );
}
