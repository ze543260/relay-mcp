import { PauseIcon, PlayIcon } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import type { Anexo } from "@/shared/api/tipos";
import { textos } from "@/shared/lib/textos";
import { relogio } from "./gravador";
import { Onda } from "./Onda";

const t = textos.audio;
const VELOCIDADES = [1, 1.5, 2] as const;

/** Player do áudio no balão: tocar, onda clicável para pular, tempo e velocidade. */
export function PlayerAudio({ anexo }: { anexo: Anexo }) {
  const ref = useRef<HTMLAudioElement>(null);
  const [tocando, setTocando] = useState(false);
  const [atual, setAtual] = useState(0);
  const [total, setTotal] = useState((anexo.duracao_ms ?? 0) / 1000);
  const [vel, setVel] = useState<(typeof VELOCIDADES)[number]>(1);
  useEffect(() => { if (ref.current) ref.current.playbackRate = vel; }, [vel]);

  const alternar = () => {
    const a = ref.current;
    if (!a) return;
    if (a.paused) void a.play(); else a.pause();
  };
  const pular = (fracao: number) => {
    const a = ref.current;
    if (a && total > 0) a.currentTime = Math.min(total, Math.max(0, fracao * total));
  };
  const progresso = total > 0 ? atual / total : 0;

  return (
    <div className="flex max-w-96 items-center gap-2.5 rounded-[var(--raio-xl)] border bg-card px-2 py-1.5">
      <audio ref={ref} src={anexo.url} preload="metadata"
        onPlay={() => setTocando(true)} onPause={() => setTocando(false)} onEnded={() => { setTocando(false); setAtual(0); }}
        onTimeUpdate={(e) => setAtual(e.currentTarget.currentTime)}
        onLoadedMetadata={(e) => { const d = e.currentTarget.duration; if (Number.isFinite(d) && d > 0) setTotal(d); }} />
      <button type="button" onClick={alternar} aria-label={tocando ? t.pausar : t.tocar}
        className="grid size-11 flex-none place-items-center rounded-full bg-primary text-primary-foreground hover:bg-primary/85 focus-visible:ring-3 focus-visible:ring-ring md:size-9">
        {tocando ? <PauseIcon className="size-4" /> : <PlayIcon className="size-4 translate-x-px" />}
      </button>
      <div role="slider" tabIndex={0} aria-label={t.posicao} aria-valuemin={0} aria-valuemax={Math.round(total)} aria-valuenow={Math.round(atual)}
        aria-valuetext={`${relogio(atual * 1000)} de ${relogio(total * 1000)}`}
        onClick={(e) => { const r = e.currentTarget.getBoundingClientRect(); pular((e.clientX - r.left) / r.width); }}
        onKeyDown={(e) => {
          if (e.key === "ArrowRight") pular((atual + 5) / total);
          else if (e.key === "ArrowLeft") pular((atual - 5) / total);
          else if (e.key === " " || e.key === "Enter") { e.preventDefault(); alternar(); }
        }}
        className="flex h-9 min-w-24 flex-1 cursor-pointer items-center rounded focus-visible:ring-2 focus-visible:ring-ring">
        <Onda barras={anexo.waveform ?? []} progresso={progresso} className="h-6 w-full" />
      </div>
      <span className="w-10 flex-none text-right font-mono text-xs text-muted-foreground tabular-nums">{relogio((tocando || atual ? atual : total) * 1000)}</span>
      <button type="button" onClick={() => setVel(VELOCIDADES[(VELOCIDADES.indexOf(vel) + 1) % VELOCIDADES.length]!)}
        aria-label={t.velocidade(vel)} className="h-11 min-w-11 flex-none rounded-md px-1.5 text-xs font-semibold text-muted-foreground hover:bg-muted md:h-8 md:min-w-9">
        {vel}×
      </button>
    </div>
  );
}

export const ehAudio = (a: Anexo) => a.tipo.startsWith("audio/");
