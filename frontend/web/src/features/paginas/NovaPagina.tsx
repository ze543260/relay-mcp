import { useNavigate } from "@tanstack/react-router";
import { useState, type FormEvent } from "react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { NativeSelect } from "@/components/ui/native-select";
import { useSessao } from "@/features/auth/sessao";
import { cn } from "@/lib/utils";
import { traduzirErro } from "@/shared/api/erros";
import { textos } from "@/shared/lib/textos";
import { useCriarPagina } from "./api";
import { conteudoDoModelo, ICONES_MODELO, MODELOS, nomeDoModelo, type Modelo } from "./modelos";

const t = textos.paginas;
const TITULO_MAX = 120;

export interface CanalEscrita {
  sala: string;
  titulo: string;
}

interface Props {
  aberto: boolean;
  setAberto: (a: boolean) => void;
  /** Canais onde quem pede pode escrever. */
  canais: readonly CanalEscrita[];
  canalInicial?: string;
  modeloInicial?: Modelo;
}

/** Nova página: título, canal e modelo. Cria um artefato Markdown e abre a página. */
export function NovaPagina({ aberto, setAberto, canais, canalInicial, modeloInicial = "branco" }: Props) {
  const { nome } = useSessao();
  const navegar = useNavigate();
  const criar = useCriarPagina();
  const [titulo, setTitulo] = useState("");
  const [modelo, setModelo] = useState<Modelo>(modeloInicial);
  const [sala, setSala] = useState(() => canais.find((c) => c.sala === canalInicial)?.sala ?? canais[0]?.sala ?? "");
  const limpo = titulo.trim();

  const enviar = (e: FormEvent) => {
    e.preventDefault();
    if (!limpo || !sala) return;
    criar.mutate(
      { sala, titulo: limpo, conteudo: conteudoDoModelo(modelo, limpo, nome), resumo: t.dialogo.resumo(nomeDoModelo(modelo)) },
      { onSuccess: (a) => { setAberto(false); void navegar({ to: "/paginas", search: { id: a.id } }); } },
    );
  };

  return (
    <Dialog open={aberto} onOpenChange={setAberto}>
      <DialogContent className="sm:max-w-xl">
        <DialogHeader>
          <DialogTitle>{t.dialogo.titulo}</DialogTitle>
          <DialogDescription>{t.dialogo.descricao}</DialogDescription>
        </DialogHeader>
        <form id="nova-pagina" onSubmit={enviar} className="grid gap-4" noValidate>
          <label className="grid gap-1.5 text-sm font-medium">{t.dialogo.campoTitulo}
            <Input autoFocus value={titulo} maxLength={TITULO_MAX} onChange={(e) => setTitulo(e.target.value)} placeholder={t.dialogo.tituloPlaceholder}
              aria-describedby="ajuda-titulo" className="h-10 font-normal" />
            <span id="ajuda-titulo" className="text-xs font-normal text-muted-foreground">{t.dialogo.tituloAjuda}</span>
          </label>
          <label className="grid gap-1.5 text-sm font-medium">{t.dialogo.canal}
            {canais.length === 0 ? <span className="text-sm font-normal text-muted-foreground">{t.dialogo.semCanal}</span> : (
              <NativeSelect value={sala} onChange={(e) => setSala(e.target.value)} className="[&_select]:h-10">
                {canais.map((c) => <option key={c.sala} value={c.sala}>#{c.titulo}</option>)}
              </NativeSelect>
            )}
          </label>
          <fieldset className="grid gap-1.5">
            <legend className="mb-1.5 text-sm font-medium">{t.dialogo.modelo}</legend>
            <div role="radiogroup" aria-label={t.dialogo.modelo} className="grid grid-cols-1 gap-2 sm:grid-cols-2">
              {MODELOS.map((m) => {
                const Icone = ICONES_MODELO[m];
                const ativo = m === modelo;
                return (
                  <button key={m} type="button" role="radio" aria-checked={ativo} onClick={() => setModelo(m)}
                    className={cn("flex min-h-14 items-start gap-2.5 rounded-xl border p-3 text-left transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring/50",
                      ativo ? "border-primary bg-acento-fundo/50" : "hover:bg-muted/60")}>
                    <Icone aria-hidden className={cn("mt-0.5 size-4 flex-none", ativo ? "text-primary" : "text-muted-foreground")} />
                    <span className="grid gap-0.5">
                      <span className="text-sm font-semibold">{nomeDoModelo(m)}</span>
                      <span className="text-xs text-muted-foreground">{t.modelosDicas[m]}</span>
                    </span>
                  </button>
                );
              })}
            </div>
          </fieldset>
          {criar.isError && <p role="alert" className="text-sm text-destructive">{traduzirErro(criar.error).mensagem}</p>}
        </form>
        <DialogFooter>
          <Button variant="ghost" onClick={() => setAberto(false)}>{t.dialogo.cancelar}</Button>
          <Button type="submit" form="nova-pagina" disabled={!limpo || !sala || criar.isPending}>{criar.isPending ? t.dialogo.criando : t.dialogo.criar}</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}
