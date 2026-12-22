import { useNavigate } from "@tanstack/react-router";
import { Maximize2Icon, MicIcon, MicOffIcon, PhoneIcon, PhoneOffIcon, VideoIcon, VideoOffIcon, Volume2Icon } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useSalas } from "@/features/salas/useSalas";
import { cn } from "@/lib/utils";
import { alternarCamera, alternarMicrofone, type EstadoChamada, liberarSom, sairDaChamada, useEstadoChamada } from "./estado";
import { fontesDe, rotuloFonte, VideoTrilha } from "./Ladrilho";
import { useStatusChamada, useUltimaVoz } from "./Palco";
import { textosChamada as t } from "./textos";
import { mudarVista, useVista } from "./vista";

/** A chamada em andamento quando o palco não está na tela; null se não há o que mostrar. */
function useMinimizada() {
  const ch = useEstadoChamada();
  const { visivel } = useVista();
  const navegar = useNavigate();
  const { data: salas } = useSalas(ch.sala !== null);
  if (visivel || ch.fase === "ociosa" || !ch.sala) return null;
  const sala = ch.sala;
  return {
    ch,
    titulo: salas?.find((s) => s.sala === sala)?.titulo ?? sala,
    abrir: () => {
      mudarVista({ aberta: true });
      void navegar({ to: "/s/$sala", params: { sala }, search: {} });
    },
  };
}

function useQuemFala(ch: EstadoChamada): string {
  const status = useStatusChamada(ch);
  const falando = ch.pessoas.find((p) => p.falando && !p.eu);
  return ch.fase === "conectada" && falando ? t.estaFalando(falando.nome) : status;
}

function BotoesChamada({ ch, abrir, classe }: { ch: EstadoChamada; abrir: () => void; classe: string }) {
  const desligado = ch.fase !== "conectada";
  const mic = ch.microfone ? t.fecharMicrofone : t.abrirMicrofone;
  const cam = ch.camera ? t.fecharCamera : t.abrirCamera;
  return (
    <>
      <Button variant={ch.microfone ? "secondary" : "destructive"} size="icon" className={cn(classe, ch.microfone && "bg-muted text-foreground hover:bg-borda")} disabled={desligado}
        aria-pressed={!ch.microfone} aria-label={mic} title={mic} onClick={() => void alternarMicrofone()}>{ch.microfone ? <MicIcon /> : <MicOffIcon />}</Button>
      <Button variant={ch.camera ? "default" : "secondary"} size="icon" className={cn(classe, "max-md:hidden", !ch.camera && "bg-muted text-foreground hover:bg-borda")} disabled={desligado}
        aria-pressed={ch.camera} aria-label={cam} title={cam} onClick={() => void alternarCamera()}>{ch.camera ? <VideoIcon /> : <VideoOffIcon />}</Button>
      <Button variant="secondary" size="icon" className={cn(classe, "bg-muted text-foreground hover:bg-borda")} aria-label={t.ampliar} title={t.ampliar} onClick={abrir}><Maximize2Icon /></Button>
      <Button size="icon" className={cn(classe, "bg-destructive text-background hover:bg-destructive/85")} aria-label={t.sair} title={t.sair} onClick={() => void sairDaChamada()}><PhoneOffIcon /></Button>
    </>
  );
}

function Cartao({ ch, titulo, abrir }: NonNullable<ReturnType<typeof useMinimizada>>) {
  const quem = useQuemFala(ch);
  const voz = useUltimaVoz(ch.pessoas);
  const comImagem = fontesDe(ch).filter((f) => f.trilha && !f.pessoa.eu);
  const fonte = comImagem.find((f) => f.tipo === "tela") ?? comImagem.find((f) => f.pessoa.identidade === voz) ?? comImagem[0];
  return (
    <section aria-label={t.regiao}>
      <div className="mx-3 mb-2 grid gap-2.5 rounded-xl border border-primary p-2.5 group-data-[collapsible=icon]:hidden">
        {fonte?.trilha && (
          <button type="button" onClick={abrir} aria-label={t.ampliar} className="relative aspect-video overflow-hidden rounded-lg bg-muted outline-none focus-visible:ring-3 focus-visible:ring-ring">
            <VideoTrilha trilha={fonte.trilha} rotulo={rotuloFonte(fonte)} className={cn("size-full", fonte.tipo === "tela" ? "object-contain" : "object-cover")} />
            <span className="absolute bottom-1.5 left-1.5 max-w-[calc(100%-0.75rem)] truncate rounded-md bg-black/65 px-1.5 py-0.5 text-xs font-medium text-white">{rotuloFonte(fonte)}</span>
          </button>
        )}
        <button type="button" onClick={abrir} className="grid min-w-0 rounded-md text-left outline-none focus-visible:ring-3 focus-visible:ring-ring">
          <span className="truncate font-semibold">{t.em(titulo)}</span>
          <span className="truncate text-xs text-muted-foreground">{quem}</span>
        </button>
        {ch.somBloqueado && <Button size="sm" onClick={() => void liberarSom()} title={t.somBloqueado}><Volume2Icon /> {t.ativarSom}</Button>}
        <div className="flex gap-1.5"><BotoesChamada ch={ch} abrir={abrir} classe="h-9 flex-1 rounded-lg" /></div>
      </div>
      <div className="mx-1 mb-2 hidden justify-items-center gap-1.5 rounded-xl border border-primary py-1.5 group-data-[collapsible=icon]:grid" title={`${t.em(titulo)}: ${quem}`}>
        <BotoesChamada ch={ch} abrir={abrir} classe="size-8 rounded-lg" />
      </div>
    </section>
  );
}

/** Na barra lateral, acima do meu nome. */
export function CartaoChamada() {
  const m = useMinimizada();
  return m && <Cartao {...m} />;
}

function Faixa({ ch, titulo, abrir }: NonNullable<ReturnType<typeof useMinimizada>>) {
  const quem = useQuemFala(ch);
  return (
    <section aria-label={t.regiao} className="flex flex-none items-center gap-2 border-y border-primary/40 bg-accent py-1.5 pr-2 pl-4 md:hidden">
      <button type="button" onClick={abrir} className="flex min-h-11 min-w-0 flex-1 items-center gap-3 text-left">
        <PhoneIcon aria-hidden className="size-4.5 flex-none text-primary" />
        <span className="grid min-w-0"><span className="truncate font-semibold">{t.em(titulo)}</span><span className="truncate text-[13px] text-muted-foreground">{quem}</span></span>
      </button>
      {ch.somBloqueado && <Button size="icon" className="size-11" onClick={() => void liberarSom()} aria-label={t.ativarSom} title={t.somBloqueado}><Volume2Icon /></Button>}
      <BotoesChamada ch={ch} abrir={abrir} classe="size-11 rounded-lg" />
    </section>
  );
}

/** No celular, que não tem barra lateral: uma faixa. */
export function FaixaChamada() {
  const m = useMinimizada();
  return m && <Faixa {...m} />;
}
