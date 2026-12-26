import { Maximize2Icon, MicOffIcon, MonitorUpIcon, Volume2Icon, VolumeXIcon } from "lucide-react";
import { type CSSProperties, type ReactNode, type Ref, useEffect, useId, useImperativeHandle, useRef } from "react";
import { Button } from "@/components/ui/button";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Slider } from "@/components/ui/slider";
import { AvatarPessoa } from "@/features/identidade/AvatarPessoa";
import { cn } from "@/lib/utils";
import { definirVolume, type EstadoChamada, type PessoaNaChamada, type TelaCompartilhada } from "./estado";
import { TrilhaNativa } from "./nativa";
import { textosChamada as t } from "./textos";
import { useVolume, VOLUME_PADRAO } from "./volumes";

/** O que ocupa um quadro: a tela de alguém, ou a pessoa (câmera, ou o avatar quando ela está desligada). */
export interface Fonte {
  chave: string;
  tipo: "tela" | "pessoa";
  pessoa: PessoaNaChamada;
  trilha: TelaCompartilhada["trilha"] | null;
}

export function fontesDe(ch: EstadoChamada): Fonte[] {
  const porId = new Map(ch.pessoas.map((p) => [p.identidade, p]));
  const cameras = new Map(ch.cameras.map((c) => [c.identidade, c.trilha]));
  const telas = ch.telas.flatMap((x): Fonte[] => {
    const pessoa = porId.get(x.identidade);
    return pessoa ? [{ chave: `tela:${x.identidade}`, tipo: "tela", pessoa, trilha: x.trilha }] : [];
  });
  const pessoas = ch.pessoas.map((p): Fonte => ({ chave: `pessoa:${p.identidade}`, tipo: "pessoa", pessoa: p, trilha: cameras.get(p.identidade) ?? null }));
  // As dos outros primeiro; as minhas ficam por último, só para conferir o que está indo.
  return [...telas, ...pessoas].sort((a, b) => Number(a.pessoa.eu) - Number(b.pessoa.eu));
}

export const rotuloFonte = ({ tipo, pessoa }: Fonte): string =>
  tipo === "tela" ? (pessoa.eu ? t.suaTela : t.telaDe(pessoa.nome)) : pessoa.eu ? t.voce : pessoa.nome;

type ElementoVideo = HTMLElement & { webkitEnterFullscreen?: () => void };

/** O iPhone não tem requestFullscreen: só o vídeo abre no player dele. */
function telaCheia(el: ElementoVideo | null) {
  if (el?.requestFullscreen) void el.requestFullscreen().catch(() => undefined);
  else el?.webkitEnterFullscreen?.();
}

interface PropsVideo { trilha: TelaCompartilhada["trilha"]; rotulo: string; className?: string; ref?: Ref<ElementoVideo | null> }

/** O vídeo de uma trilha. A mesma trilha pode estar em mais de um lugar (palco e miniatura). */
export function VideoTrilha({ trilha, ...props }: PropsVideo) {
  return trilha instanceof TrilhaNativa ? <VideoNativo trilha={trilha} {...props} /> : <VideoNavegador trilha={trilha} {...props} />;
}

/** App de computador: os quadros vêm do Rust, um a um. */
function VideoNativo({ trilha, rotulo, className, ref }: Omit<PropsVideo, "trilha"> & { trilha: TrilhaNativa }) {
  const el = useRef<HTMLCanvasElement>(null);
  useImperativeHandle<ElementoVideo | null, ElementoVideo | null>(ref, () => el.current, []);
  useEffect(() => {
    const canvas = el.current;
    if (!canvas) return;
    const parar = new AbortController();
    void trilha.desenhar(canvas, parar.signal);
    return () => parar.abort();
  }, [trilha]);
  return <canvas ref={el} role="img" aria-label={rotulo} className={className} />;
}

function VideoNavegador({ trilha, rotulo, className, ref }: Omit<PropsVideo, "trilha"> & { trilha: Exclude<TelaCompartilhada["trilha"], TrilhaNativa> }) {
  const el = useRef<HTMLVideoElement>(null);
  useImperativeHandle<ElementoVideo | null, ElementoVideo | null>(ref, () => el.current, []);
  useEffect(() => {
    const video = el.current;
    if (!video) return;
    trilha.attach(video);
    return () => { trilha.detach(video); };
  }, [trilha]);
  return <video ref={el} autoPlay playsInline muted aria-label={rotulo} className={className} />;
}

/** Uma linha de volume (0–100%) com rótulo e valor. */
function LinhaVolume({ rotulo, valor, desligado, onMudar, children }: {
  rotulo: string; valor: number; desligado?: boolean; onMudar: (v: number) => void; children?: ReactNode;
}) {
  const id = useId();
  const pct = Math.round(valor * 100);
  return (
    <div className="grid gap-2">
      <div className="flex items-center justify-between gap-2 text-[13px]">
        <span id={id} className="font-medium">{rotulo}</span>
        <span className="text-muted-foreground tabular-nums">{pct}%</span>
      </div>
      <div className="flex items-center gap-2">
        {children}
        <Slider aria-labelledby={id} min={0} max={100} step={5} value={pct} disabled={desligado}
          className="py-2" onValueChange={(v) => onMudar((typeof v === "number" ? v : (v[0] ?? 0)) / 100)} />
      </div>
    </div>
  );
}

// Sem mouse não há "passar por cima": no toque os botões ficam sempre à vista.
const ACAO = "size-11 border-0 bg-black/60 text-white transition-opacity hover:bg-black/80 hover:text-white focus-visible:opacity-100 md:size-9 pointer-fine:opacity-0 pointer-fine:group-hover/ladrilho:opacity-100 data-popup-open:opacity-100";

/** Volume de uma pessoa só para mim: voz, mudo e áudio da tela. */
function BotaoVolume({ p }: { p: PessoaNaChamada }) {
  const vol = useVolume(p.identidade);
  const padrao = vol.voz === VOLUME_PADRAO.voz && vol.mudo === VOLUME_PADRAO.mudo && vol.tela === VOLUME_PADRAO.tela;
  const rotuloMudo = vol.mudo ? t.reativar(p.nome) : t.silenciar(p.nome);
  return (
    <Popover>
      <PopoverTrigger render={<Button variant="secondary" size="icon" className={ACAO} aria-label={t.volumeDe(p.nome)} title={t.volumeDe(p.nome)} />}>
        {vol.mudo ? <VolumeXIcon /> : <Volume2Icon />}
      </PopoverTrigger>
      <PopoverContent align="end" className="w-64 gap-3 p-3.5">
        <div className="flex min-h-7 items-center justify-between gap-2">
          <p className="truncate font-semibold">{t.volumeDe(p.nome)}</p>
          {!padrao && (
            <Button variant="ghost" size="sm" className="h-7 px-2 text-xs" onClick={() => definirVolume(p.identidade, VOLUME_PADRAO)}>{t.restaurarVolume}</Button>
          )}
        </div>
        <LinhaVolume rotulo={t.volumeVoz} valor={vol.mudo ? 0 : vol.voz} desligado={vol.mudo} onMudar={(v) => definirVolume(p.identidade, { voz: v })}>
          <Button variant={vol.mudo ? "destructive" : "ghost"} size="icon" className="size-9 flex-none" aria-pressed={vol.mudo}
            aria-label={rotuloMudo} title={rotuloMudo} onClick={() => definirVolume(p.identidade, { mudo: !vol.mudo })}>
            {vol.mudo ? <VolumeXIcon /> : <Volume2Icon />}
          </Button>
        </LinhaVolume>
        {p.somTela && <LinhaVolume rotulo={t.volumeTela} valor={vol.tela} onMudar={(v) => definirVolume(p.identidade, { tela: v })} />}
        <p className="text-xs text-muted-foreground">{t.volumeSoParaVoce}</p>
      </PopoverContent>
    </Popover>
  );
}

/** Um quadro da chamada. Tocar nele põe no destaque; quem fala ganha a borda em acento. */
export function Ladrilho({ fonte, avatar = 64, className, style, aoDestacar }: {
  fonte: Fonte; avatar?: number; className?: string; style?: CSSProperties; aoDestacar?: () => void;
}) {
  const { pessoa: p, trilha, tipo } = fonte;
  const video = useRef<ElementoVideo>(null);
  const vol = useVolume(p.identidade);
  const silenciada = !p.eu && vol.mudo;
  const rotulo = rotuloFonte(fonte);
  const falando = tipo === "pessoa" && p.falando && !silenciada;
  const estado = tipo === "pessoa"
    ? [falando && t.falando, !p.microfone && t.microfoneFechado, silenciada && t.silenciadoPorVoce, p.tela && t.compartilhandoTela].filter(Boolean).join(", ")
    : "";
  return (
    <li style={style} className={cn("group/ladrilho relative min-h-0 min-w-0 list-none overflow-hidden rounded-xl border-2 bg-muted transition-colors duration-[var(--mov-rapido)]",
      falando ? "border-primary" : "border-transparent", className)}>
      {trilha ? (
        <VideoTrilha ref={video} trilha={trilha} rotulo={rotulo}
          className={cn("absolute inset-0 size-full", tipo === "tela" ? "object-contain" : "object-cover",
            // A própria câmera espelhada, como num espelho; os outros veem sem espelhar.
            tipo === "pessoa" && p.eu && "-scale-x-100")} />
      ) : (
        <span className="absolute inset-0 grid place-items-center"><AvatarPessoa nome={p.identidade} tamanho={avatar} /></span>
      )}
      {aoDestacar && (
        <button type="button" onClick={aoDestacar} aria-label={t.destacar(rotulo)} title={t.destacar(rotulo)}
          className="absolute inset-0 rounded-[10px] outline-none focus-visible:ring-3 focus-visible:ring-ring focus-visible:ring-inset" />
      )}
      <span className="pointer-events-none absolute bottom-2 left-2 flex max-w-[calc(100%-1rem)] items-center gap-1.5 rounded-md bg-black/65 px-2 py-1 text-[13px] leading-4 font-medium text-white">
        {tipo === "tela" ? <MonitorUpIcon aria-hidden className="size-3.5 flex-none" />
          : silenciada ? <VolumeXIcon aria-hidden className="size-3.5 flex-none" />
          : !p.microfone && <MicOffIcon aria-hidden className="size-3.5 flex-none" />}
        <span className="truncate">{rotulo}</span>
        {estado && <span className="sr-only">({estado})</span>}
      </span>
      <span className="absolute top-2 right-2 flex gap-1.5">
        {!p.eu && <BotaoVolume p={p} />}
        {trilha && (
          <Button variant="secondary" size="icon" className={ACAO} aria-label={`${t.telaCheia}: ${rotulo}`} title={t.telaCheia} onClick={() => telaCheia(video.current)}>
            <Maximize2Icon />
          </Button>
        )}
      </span>
    </li>
  );
}
