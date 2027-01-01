import { BotIcon, LoaderIcon } from "lucide-react";
import { useState } from "react";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import {
  DropdownMenu, DropdownMenuCheckboxItem, DropdownMenuContent, DropdownMenuGroup, DropdownMenuLabel, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { useAgentes } from "@/features/agentes/useAgentes";
import { useSessao } from "@/features/auth/sessao";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { textos } from "@/shared/lib/textos";
import { acompanharChamada } from "./api";
import { classeControle, RotuloControle } from "./Controles";
import { useEstadoChamada } from "./estado";
import { textosChamada } from "./textos";

const t = textosChamada.agente;

/** Chama um agente seu para acompanhar a chamada (pela transcrição ao vivo) ou o dispensa. */
export function BotaoAgente() {
  const ch = useEstadoChamada();
  const { nome: eu } = useSessao();
  const { data: agentes } = useAgentes();
  const [enviando, setEnviando] = useState(false);
  const [confirmando, setConfirmando] = useState<string | null>(null);
  const meus = (agentes ?? []).filter((a) => a.tipo === "ia" && a.dono === eu);
  const acompanham = ch.transcricao?.acompanham ?? [];
  const ativo = acompanham.length > 0;

  const mudar = async (agente: string, ligar: boolean) => {
    if (!ch.sala) return;
    setEnviando(true);
    try {
      await acompanharChamada(ch.sala, agente, ligar);
    } catch (e) {
      avisar("erro", traduzirErro(e).mensagem || t.falhou);
    } finally {
      setEnviando(false);
    }
  };

  return (
    <>
      <DropdownMenu>
        <DropdownMenuTrigger disabled={ch.fase !== "conectada" || enviando} render={
          <button type="button" aria-label={t.botao} title={t.botao} aria-pressed={ativo} className={classeControle(ativo ? "ativo" : "normal")} />
        }>
          {enviando ? <LoaderIcon aria-hidden className="animate-spin" /> : <BotIcon aria-hidden />}
          <RotuloControle curto={t.curto}>{t.curto}</RotuloControle>
        </DropdownMenuTrigger>
        <DropdownMenuContent side="top" align="end" className="min-w-72 max-w-80">
          <DropdownMenuGroup>
            <DropdownMenuLabel>{t.titulo}</DropdownMenuLabel>
            <p className="px-2 pb-2 text-xs text-muted-foreground">{t.ajuda}</p>
            {meus.length === 0 && <p className="px-2 pb-2 text-sm">{t.nenhum}</p>}
            {meus.map((a) => {
              const junto = acompanham.includes(a.nome);
              return (
                <DropdownMenuCheckboxItem key={a.nome} checked={junto}
                  onCheckedChange={() => (junto ? void mudar(a.nome, false) : setConfirmando(a.nome))}>
                  {a.apelido || a.nome}
                </DropdownMenuCheckboxItem>
              );
            })}
          </DropdownMenuGroup>
        </DropdownMenuContent>
      </DropdownMenu>
      <AlertDialog open={confirmando !== null} onOpenChange={(aberto) => !aberto && setConfirmando(null)}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t.botao}</AlertDialogTitle>
            <AlertDialogDescription>{t.confirmar(confirmando ?? "", ch.transcricao !== null)}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{textos.conversa.cancelar}</AlertDialogCancel>
            <AlertDialogAction onClick={() => { const a = confirmando; setConfirmando(null); if (a) void mudar(a, true); }}>{t.chamar}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}
