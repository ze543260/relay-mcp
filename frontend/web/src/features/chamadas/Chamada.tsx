import { useNavigate } from "@tanstack/react-router";
import { ChevronDownIcon, Maximize2Icon, MicIcon, MicOffIcon, VideoIcon, VideoOffIcon, MonitorOffIcon, MonitorUpIcon, PhoneIcon, PhoneOffIcon, Volume2Icon, VolumeXIcon } from "lucide-react";
import { type ReactNode, useEffect, useId, useRef } from "react";
import { Avatar, AvatarFallback } from "@/components/ui/avatar";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuLabel, DropdownMenuRadioGroup, DropdownMenuRadioItem,
  DropdownMenuSeparator, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { Popover, PopoverContent, PopoverTrigger } from "@/components/ui/popover";
import { Slider } from "@/components/ui/slider";
import { cn } from "@/lib/utils";
import { FotoPerfil } from "@/features/perfil/FotoPerfil";
import { corDe, ehIa, siglaDe } from "@/shared/lib/formato";
import { semServicoDeChamadas, useChamada } from "./api";
import {
  alternarCamera, alternarMicrofone, alternarTela, definirModoSom, definirQualidadeCamera, definirVolume, entrarNaChamada, liberarSom, sairDaChamada, useEstadoChamada,
  type PessoaNaChamada, type TelaCompartilhada,
} from "./estado";
import {
  definirQualidadeTela, ehModoSom, ehQualidadeCamera, ehQualidadeTela, QUALIDADES_CAMERA, QUALIDADES_TELA, useModoSom, useQualidadeCamera, useQualidadeTela,
} from "./qualidade";
import { modoTela } from "./telaNoCelular";
import { TelaPeloApp } from "./TelaPeloApp";
import { textosChamada as t } from "./textos";
import { useVolume, VOLUME_PADRAO } from "./volumes";
import { BotaoTranscricao, FaixaTranscricao } from "./Transcricao";

/** Botão do topo da sala: entra (ou começa) a chamada desta sala. Some onde o serviço de chamadas não existe. */
export function BotaoChamada({ sala }: { sala: string }) {
  const { data, error } = useChamada(sala);
  const ch = useEstadoChamada();
  if (semServicoDeChamadas(error)) return null;
  if (ch.sala === sala && ch.fase !== "ociosa") return null; // os controles estão na faixa
  const n = data?.participantes.length ?? 0;
  const rotulo = n > 0 ? t.entrarCom(n) : t.iniciar;
  return (
    <Button variant={n > 0 ? "default" : "ghost"} size="sm" aria-label={rotulo} title={rotulo}
      className={cn("size-11 gap-1.5 md:size-auto md:h-8", n === 0 && "md:w-8 md:px-0")}
      onClick={() => void entrarNaChamada(sala)}>
      <PhoneIcon className={cn(n > 0 && "motion-safe:animate-pulse")} />
      {n > 0 && <span className="hidden tabular-nums md:inline">{n}</span>}
    </Button>
  );
}

function AvatarPessoa({ p, silenciada }: { p: PessoaNaChamada; silenciada: boolean }) {
  return (
    <>
      <Avatar className={cn("size-7 ring-2 ring-background transition-shadow duration-[var(--mov-rapido)]",
        !ehIa(p.identidade) && "rounded-md after:rounded-md", p.falando && !silenciada && "ring-primary")}>
        <FotoPerfil nome={p.identidade} className={cn(!ehIa(p.identidade) && "rounded-md")} />
        <AvatarFallback className={cn("text-[10px] font-semibold text-white", !ehIa(p.identidade) && "rounded-md")}
          style={{ background: corDe(p.identidade) }}>{siglaDe(p.nome)}</AvatarFallback>
      </Avatar>
      {(silenciada || !p.microfone) && (
        <span aria-hidden className="absolute -right-1 -bottom-1 grid size-3.5 place-items-center rounded-full bg-background">
          {silenciada ? <VolumeXIcon className="size-2.5 text-muted-foreground" /> : <MicOffIcon className="size-2.5 text-destructive" />}
        </span>
      )}
    </>
  );
}

/** Uma linha de volume (0–100%) com rótulo e valor. */
function LinhaVolume({ rotulo, valor, desligado, onMudar, children }: {
  rotulo: string; valor: number; desligado?: boolean; onMudar: (v: number) => void; children?: ReactNode;
}) {
  const id = useId();
  const pct = Math.round(valor * 100);
  return (
    <div className="grid gap-2">
      <div className="flex items-center justify-between gap-2 text-xs">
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

/** Avatar na faixa; nos outros, abre o volume só para mim (voz, mudo e áudio da tela). */
function Pessoa({ p }: { p: PessoaNaChamada }) {
  const vol = useVolume(p.identidade);
  const silenciada = !p.eu && vol.mudo;
  const estado = [p.falando && t.falando, !p.microfone && t.microfoneFechado, silenciada && t.silenciadoPorVoce, p.tela && t.compartilhandoTela]
    .filter(Boolean).join(", ");
  const rotulo = estado ? `${p.nome} (${estado})` : p.nome;
  if (p.eu) {
    return (
      <li className="relative" title={rotulo}>
        <AvatarPessoa p={p} silenciada={false} />
        <span className="sr-only">{rotulo}</span>
      </li>
    );
  }
  const padrao = vol.voz === VOLUME_PADRAO.voz && vol.mudo === VOLUME_PADRAO.mudo && vol.tela === VOLUME_PADRAO.tela;
  return (
    <li className="relative">
      <Popover>
        <PopoverTrigger render={
          <button type="button" className="relative block rounded-md outline-none focus-visible:ring-2 focus-visible:ring-ring"
            title={`${rotulo} · ${t.volumeDe(p.nome)}`} aria-label={`${rotulo}. ${t.volumeDe(p.nome)}`} />
        }>
          <AvatarPessoa p={p} silenciada={silenciada} />
        </PopoverTrigger>
        <PopoverContent align="end" className="w-64">
          <div className="flex items-center justify-between gap-2">
            <p className="truncate text-sm font-semibold">{t.volumeDe(p.nome)}</p>
            {!padrao && (
              <Button variant="ghost" size="sm" className="h-7 px-2 text-xs" onClick={() => definirVolume(p.identidade, VOLUME_PADRAO)}>
                {t.restaurarVolume}
              </Button>
            )}
          </div>
          <LinhaVolume rotulo={t.volumeVoz} valor={vol.mudo ? 0 : vol.voz} desligado={vol.mudo}
            onMudar={(v) => definirVolume(p.identidade, { voz: v })}>
            <Button variant={vol.mudo ? "destructive" : "ghost"} size="icon" className="size-8 flex-none" aria-pressed={vol.mudo}
              aria-label={vol.mudo ? t.reativar(p.nome) : t.silenciar(p.nome)} title={vol.mudo ? t.reativar(p.nome) : t.silenciar(p.nome)}
              onClick={() => definirVolume(p.identidade, { mudo: !vol.mudo })}>
              {vol.mudo ? <VolumeXIcon /> : <Volume2Icon />}
            </Button>
          </LinhaVolume>
          {p.somTela && (
            <LinhaVolume rotulo={t.volumeTela} valor={vol.tela} onMudar={(v) => definirVolume(p.identidade, { tela: v })} />
          )}
          <p className="text-xs text-muted-foreground">{t.volumeSoParaVoce}</p>
        </PopoverContent>
      </Popover>
    </li>
  );
}

/** O iPhone não tem requestFullscreen: só o vídeo abre no player dele. */
function telaCheia(el: HTMLVideoElement & { webkitEnterFullscreen?: () => void }) {
  if (el.requestFullscreen) void el.requestFullscreen().catch(() => undefined);
  else el.webkitEnterFullscreen?.();
}

/** Vídeo de uma trilha (tela ou câmera) com legenda e botão de tela cheia. */
function Video({ video, rotulo, tipo, minha }: {
  video: TelaCompartilhada; rotulo: string; tipo: "tela" | "camera"; minha: boolean;
}) {
  const ref = useRef<HTMLVideoElement>(null);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    video.trilha.attach(el);
    return () => { video.trilha.detach(el); };
  }, [video.trilha]);
  return (
    <figure className={cn("group/video relative min-w-0 overflow-hidden rounded-lg border bg-black",
      tipo === "tela" && (minha ? "md:max-w-xs md:flex-none" : "flex-1"),
      tipo === "camera" && "aspect-video")}>
      <video ref={ref} autoPlay playsInline muted aria-label={rotulo}
        className={cn(tipo === "tela" ? "max-h-[55vh] w-full object-contain" : "size-full object-cover",
          // A própria câmera espelhada, como num espelho; os outros veem sem espelhar.
          tipo === "camera" && minha && "-scale-x-100")} />
      <figcaption className="absolute bottom-2 left-2 max-w-[calc(100%-1rem)] truncate rounded-md bg-black/60 px-2 py-0.5 text-xs text-white">{rotulo}</figcaption>
      <Button variant="secondary" size="icon" aria-label={t.telaCheia} title={t.telaCheia}
        // Sem mouse não há "passar por cima": no toque o botão fica sempre à vista.
        className="absolute top-2 right-2 size-11 transition-opacity focus-visible:opacity-100 md:size-8 pointer-fine:opacity-0 pointer-fine:group-hover/video:opacity-100"
        onClick={() => ref.current && telaCheia(ref.current)}>
        <Maximize2Icon />
      </Button>
    </figure>
  );
}

/** Modo de som do microfone: voz (padrão) ou alta qualidade para música. */
function SeletorSom() {
  const modo = useModoSom();
  const atual = t.modos[modo];
  return (
    <DropdownMenu>
      <DropdownMenuTrigger render={
        <Button variant="ghost" size="icon" className="-ml-1 h-11 w-6 md:h-8 md:w-5"
          aria-label={`${t.modoSom}: ${atual.nome}`} title={`${t.modoSom}: ${atual.nome}`} />
      }>
        <ChevronDownIcon />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="min-w-64">
        <DropdownMenuGroup>
          <DropdownMenuLabel>{t.modoSom}</DropdownMenuLabel>
          <DropdownMenuRadioGroup value={modo} onValueChange={(v) => { if (ehModoSom(v)) void definirModoSom(v); }}>
            {(["voz", "alta"] as const).map((m) => (
              <DropdownMenuRadioItem key={m} value={m} closeOnClick>
                <span className="flex-1 whitespace-nowrap">{t.modos[m].nome}</span>
                <span className="pr-4 text-xs whitespace-nowrap text-muted-foreground">{t.modos[m].detalhe}</span>
              </DropdownMenuRadioItem>
            ))}
          </DropdownMenuRadioGroup>
        </DropdownMenuGroup>
        <DropdownMenuSeparator />
        <p className="max-w-64 px-2 py-1.5 text-xs text-muted-foreground">{t.modoSomAviso}</p>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** Qualidade da câmera (lembrada no navegador; com a câmera ligada, troca na hora). */
function SeletorCamera() {
  const qualidade = useQualidadeCamera();
  const atual = t.qualidadesCamera[qualidade];
  return (
    <DropdownMenu>
      <DropdownMenuTrigger render={
        <Button variant="ghost" size="icon" className="-ml-1 h-11 w-6 md:h-8 md:w-5"
          aria-label={`${t.qualidadeCamera}: ${atual.detalhe}`} title={`${t.qualidadeCamera}: ${atual.detalhe}`} />
      }>
        <ChevronDownIcon />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="min-w-64">
        <DropdownMenuGroup>
          <DropdownMenuLabel>{t.qualidadeCamera}</DropdownMenuLabel>
          <DropdownMenuRadioGroup value={qualidade} onValueChange={(v) => { if (ehQualidadeCamera(v)) void definirQualidadeCamera(v); }}>
            {QUALIDADES_CAMERA.map((q) => (
              <DropdownMenuRadioItem key={q} value={q} closeOnClick>
                <span className="flex-1 whitespace-nowrap">{t.qualidadesCamera[q].nome}</span>
                <span className="pr-4 text-xs whitespace-nowrap text-muted-foreground tabular-nums">{t.qualidadesCamera[q].detalhe}</span>
              </DropdownMenuRadioItem>
            ))}
          </DropdownMenuRadioGroup>
        </DropdownMenuGroup>
        <DropdownMenuSeparator />
        <p className="max-w-64 px-2 py-1.5 text-xs text-muted-foreground">{t.qualidadeCameraAviso}</p>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** Escolhe a qualidade do próximo compartilhamento de tela (lembrada no navegador). */
function SeletorQualidade({ compartilhando }: { compartilhando: boolean }) {
  const qualidade = useQualidadeTela();
  const atual = t.qualidades[qualidade];
  return (
    <DropdownMenu>
      <DropdownMenuTrigger render={
        <Button variant="ghost" size="icon" className="-ml-1 h-11 w-6 md:h-8 md:w-5"
          aria-label={`${t.qualidadeTela}: ${atual.detalhe}`} title={`${t.qualidadeTela}: ${atual.detalhe}`} />
      }>
        <ChevronDownIcon />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="min-w-64">
        <DropdownMenuGroup>
          <DropdownMenuLabel>{t.qualidadeTela}</DropdownMenuLabel>
          <DropdownMenuRadioGroup value={qualidade} onValueChange={(v) => { if (ehQualidadeTela(v)) definirQualidadeTela(v); }}>
            {QUALIDADES_TELA.map((q) => (
              <DropdownMenuRadioItem key={q} value={q} closeOnClick>
                <span className="flex-1 whitespace-nowrap">{t.qualidades[q].nome}</span>
                <span className="pr-4 text-xs whitespace-nowrap text-muted-foreground tabular-nums">{t.qualidades[q].detalhe}</span>
              </DropdownMenuRadioItem>
            ))}
          </DropdownMenuRadioGroup>
        </DropdownMenuGroup>
        <DropdownMenuSeparator />
        <p className="px-2 py-1.5 text-xs text-muted-foreground">
          {compartilhando ? t.qualidadeTelaProxima : t.qualidadeAviso}
        </p>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}

/** Faixa da chamada em andamento (em qualquer sala): pessoas, microfone, câmera, tela, sair, câmeras e telas. */
export function FaixaChamada({ salaAtual }: { salaAtual: string }) {
  const ch = useEstadoChamada();
  const navegar = useNavigate();
  if (ch.fase === "ociosa" || !ch.sala) return null;
  const sala = ch.sala;
  const captura = modoTela();
  const status = ch.fase === "conectando" ? t.conectando : ch.fase === "reconectando" ? t.reconectando : t.pessoas(ch.pessoas.length);
  const eu = ch.pessoas.find((p) => p.eu)?.identidade;
  // As dos outros primeiro e grandes; a sua por último, em miniatura, para conferir o que está indo.
  const meuPorUltimo = (a: TelaCompartilhada, b: TelaCompartilhada) => Number(a.identidade === eu) - Number(b.identidade === eu);
  const telas = [...ch.telas].sort(meuPorUltimo);
  const cameras = [...ch.cameras].sort(meuPorUltimo);

  return (
    <section aria-label={t.regiao} className="border-b bg-primary/8 px-4 py-2 md:px-6">
      <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
        <PhoneIcon className="size-4 flex-none text-primary" aria-hidden />
        <div className="min-w-0 flex-1">
          {sala === salaAtual ? (
            <p className="truncate text-sm font-semibold">{t.emSala(sala)}</p>
          ) : (
            <button type="button" className="truncate text-sm font-semibold underline-offset-2 hover:underline"
              title={t.irParaSala(sala)} onClick={() => void navegar({ to: "/s/$sala", params: { sala } })}>{t.emSala(sala)}</button>
          )}
          <p className="truncate text-xs text-muted-foreground" aria-live="polite">{status}</p>
        </div>
        <ul className="flex -space-x-1.5" aria-label={t.pessoas(ch.pessoas.length)}>
          {ch.pessoas.map((p) => <Pessoa key={p.identidade} p={p} />)}
        </ul>
        <div className="flex flex-wrap gap-1.5">
          {ch.somBloqueado && (
            <Button size="sm" onClick={() => void liberarSom()} title={t.somBloqueado}><Volume2Icon /> {t.ativarSom}</Button>
          )}
          <Button variant={ch.microfone ? "outline" : "destructive"} size="icon" className="size-11 md:size-8"
            disabled={ch.fase !== "conectada"} aria-pressed={!ch.microfone}
            aria-label={ch.microfone ? t.fecharMicrofone : t.abrirMicrofone} title={ch.microfone ? t.fecharMicrofone : t.abrirMicrofone}
            onClick={() => void alternarMicrofone()}>
            {ch.microfone ? <MicIcon /> : <MicOffIcon />}
          </Button>
          <SeletorSom />
          <Button variant={ch.camera ? "default" : "outline"} size="icon" className="size-11 md:size-8"
            disabled={ch.fase !== "conectada"} aria-pressed={ch.camera}
            aria-label={ch.camera ? t.fecharCamera : t.abrirCamera} title={ch.camera ? t.fecharCamera : t.abrirCamera}
            onClick={() => void alternarCamera()}>
            {ch.camera ? <VideoIcon /> : <VideoOffIcon />}
          </Button>
          <SeletorCamera />
          {(captura === "app" || captura === "ios") && <TelaPeloApp sala={sala} modo={captura} desligado={ch.fase !== "conectada"} />}
          {captura === "navegador" && (
            <Button variant={ch.compartilhando ? "default" : "outline"} size="icon" className="size-11 md:size-8"
              disabled={ch.fase !== "conectada"} aria-pressed={ch.compartilhando}
              aria-label={ch.compartilhando ? t.pararTela : t.compartilharTela} title={ch.compartilhando ? t.pararTela : t.compartilharTela}
              onClick={() => void alternarTela()}>
              {ch.compartilhando ? <MonitorOffIcon /> : <MonitorUpIcon />}
            </Button>
          )}
          {captura === "navegador" && <SeletorQualidade compartilhando={ch.compartilhando} />}
          <BotaoTranscricao />
          <Button variant="destructive" size="icon" className="size-11 md:size-8" aria-label={t.sair} title={t.sair}
            onClick={() => void sairDaChamada()}>
            <PhoneOffIcon />
          </Button>
        </div>
      </div>
      <FaixaTranscricao />
      {cameras.length > 0 && (
        <div className="mt-2 grid grid-cols-2 gap-2 sm:grid-cols-[repeat(auto-fill,minmax(11rem,1fr))] md:max-w-5xl">
          {cameras.map((x) => (
            <Video key={x.identidade} video={x} tipo="camera" minha={x.identidade === eu}
              rotulo={x.identidade === eu ? t.suaCamera : x.nome} />
          ))}
        </div>
      )}
      {telas.length > 0 && (
        <div className="mt-2 flex flex-col gap-2 md:flex-row">
          {telas.map((x) => (
            <Video key={x.identidade} video={x} tipo="tela" minha={x.identidade === eu}
              rotulo={x.identidade === eu ? t.suaTela : t.telaDe(x.nome)} />
          ))}
        </div>
      )}
    </section>
  );
}
