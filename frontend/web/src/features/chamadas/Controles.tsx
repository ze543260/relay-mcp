import { ChevronDownIcon, type LucideIcon, MessageSquareIcon, MicIcon, MicOffIcon, MonitorOffIcon, MonitorUpIcon, PhoneOffIcon, SlidersHorizontalIcon, VideoIcon, VideoOffIcon, Volume2Icon } from "lucide-react";
import { type ComponentProps, useState } from "react";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu, DropdownMenuCheckboxItem, DropdownMenuContent, DropdownMenuGroup, DropdownMenuLabel, DropdownMenuRadioGroup, DropdownMenuRadioItem,
  DropdownMenuSeparator, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { cn } from "@/lib/utils";
import { chamadaNativa } from "@/shared/lib/desktop";
import {
  alternarCamera, alternarMicrofone, alternarTela, definirAjusteVoz, definirModoSom, definirQualidadeCamera, type EstadoChamada, liberarSom, sairDaChamada, useEstadoChamada,
} from "./estado";
import { gravarSomDoComputador, somDoComputador } from "./nativa";
import {
  definirQualidadeTela, ehModoSom, ehQualidadeCamera, ehQualidadeTela, QUALIDADES_CAMERA, QUALIDADES_TELA, useAjustesVoz, useModoSom, useQualidadeCamera, useQualidadeTela,
} from "./qualidade";
import { modoTela } from "./telaNoCelular";
import { TelaPeloApp } from "./TelaPeloApp";
import { textosChamada as t } from "./textos";
import { BotaoAgente } from "./Agente";
import { BotaoTranscricao } from "./Transcricao";

const TOM = {
  normal: "bg-muted text-foreground hover:bg-borda",
  ativo: "bg-primary text-primary-foreground hover:bg-primary/85",
  fechado: "bg-destructive/15 text-destructive hover:bg-destructive/25",
  sair: "bg-destructive text-background hover:bg-destructive/85",
} as const;
type Tom = keyof typeof TOM;

/** No celular, ícone com o nome embaixo; no computador, lado a lado (sem o nome se a janela for estreita). */
export const classeControle = (tom: Tom, comOpcoes = false) => cn(
  "inline-flex min-h-14 min-w-0 flex-1 flex-col items-center justify-center gap-1 rounded-xl px-1 text-xs font-medium whitespace-nowrap transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring disabled:opacity-50",
  "md:min-h-12 md:min-w-12 md:flex-none md:flex-row md:gap-2 md:px-3.5 md:text-sm [&>svg]:size-5 [&>svg]:flex-none", comOpcoes && "md:rounded-r-none md:pr-3", TOM[tom]);

export function RotuloControle({ curto, children }: { curto: string; children: string }) {
  return <><span aria-hidden className="max-w-full truncate md:hidden">{curto}</span><span aria-hidden className="hidden @[52rem]:inline">{children}</span></>;
}

function Controle({ icone: Icone, tom = "normal", comOpcoes, rotulo, texto, curto, ...props }: {
  icone: LucideIcon; tom?: Tom; comOpcoes?: boolean; rotulo: string; texto: string; curto: string;
} & Omit<ComponentProps<"button">, "children">) {
  return (
    <button type="button" aria-label={rotulo} title={rotulo} {...props} className={classeControle(tom, comOpcoes)}>
      <Icone aria-hidden /><RotuloControle curto={curto}>{texto}</RotuloControle>
    </button>
  );
}

interface Opcao<T extends string> { valor: T; nome: string; detalhe: string }

function GrupoOpcoes<T extends string>({ titulo, valor, opcoes, aviso, aoMudar }: {
  titulo: string; valor: T; opcoes: Opcao<T>[]; aviso: string; aoMudar: (v: unknown) => void;
}) {
  return (
    <>
      <DropdownMenuGroup>
        <DropdownMenuLabel>{titulo}</DropdownMenuLabel>
        <DropdownMenuRadioGroup value={valor} onValueChange={aoMudar}>
          {opcoes.map((o) => (
            <DropdownMenuRadioItem key={o.valor} value={o.valor} closeOnClick>
              <span className="flex-1 whitespace-nowrap">{o.nome}</span>
              <span className="pr-4 text-xs whitespace-nowrap text-muted-foreground tabular-nums">{o.detalhe}</span>
            </DropdownMenuRadioItem>
          ))}
        </DropdownMenuRadioGroup>
      </DropdownMenuGroup>
      <p className="max-w-72 px-2 pt-1 pb-1.5 text-xs text-muted-foreground">{aviso}</p>
    </>
  );
}

function OpcoesSom() {
  const modo = useModoSom();
  return (
    <>
      <GrupoOpcoes titulo={t.modoSom} valor={modo} aviso={t.modoSomAviso} opcoes={(["voz", "alta"] as const).map((m) => ({ valor: m, ...t.modos[m] }))}
        aoMudar={(v) => { if (ehModoSom(v)) void definirModoSom(v); }} />
      {modo === "voz" && <><DropdownMenuSeparator /><OpcoesVoz /></>}
    </>
  );
}

function OpcoesVoz() {
  const ajustes = useAjustesVoz();
  const { voz } = useEstadoChamada();
  return (
    <>
      <DropdownMenuGroup>
        <DropdownMenuLabel>{t.tratamento}</DropdownMenuLabel>
        {(["ruido", "nivel"] as const).map((a) => (
          <DropdownMenuCheckboxItem key={a} checked={ajustes[a]} onCheckedChange={(v) => void definirAjusteVoz(a, v)}>{t.ajustesVoz[a]}</DropdownMenuCheckboxItem>
        ))}
      </DropdownMenuGroup>
      <p aria-live="polite" className="max-w-72 px-2 pt-1 pb-1.5 text-xs text-muted-foreground">{voz === "navegador" && chamadaNativa() ? t.vozBasicaApp : t.situacaoVoz[voz]}</p>
    </>
  );
}

function OpcoesCamera() {
  const q = useQualidadeCamera();
  return <GrupoOpcoes titulo={t.qualidadeCamera} valor={q} aviso={t.qualidadeCameraAviso} opcoes={QUALIDADES_CAMERA.map((x) => ({ valor: x, ...t.qualidadesCamera[x] }))}
    aoMudar={(v) => { if (ehQualidadeCamera(v)) void definirQualidadeCamera(v); }} />;
}

function OpcoesTela({ compartilhando }: { compartilhando: boolean }) {
  const q = useQualidadeTela();
  return (
    <>
      <GrupoOpcoes titulo={t.qualidadeTela} valor={q} aviso={compartilhando ? t.qualidadeTelaProxima : t.qualidadeAviso}
        opcoes={QUALIDADES_TELA.map((x) => ({ valor: x, ...t.qualidades[x] }))} aoMudar={(v) => { if (ehQualidadeTela(v)) definirQualidadeTela(v); }} />
      {chamadaNativa() && <OpcaoSomDoComputador />}
    </>
  );
}

/** Só no app: no navegador, quem oferece o som é o seletor de tela dele. */
function OpcaoSomDoComputador() {
  const [ligado, setLigado] = useState(somDoComputador);
  return (
    <>
      <DropdownMenuSeparator />
      <DropdownMenuCheckboxItem checked={ligado} onCheckedChange={(v) => { gravarSomDoComputador(v); setLigado(v); }}>{t.somDoComputador}</DropdownMenuCheckboxItem>
      <p className="max-w-72 px-2 pt-1 pb-1.5 text-xs text-muted-foreground">{t.somDoComputadorAviso}</p>
    </>
  );
}

/** A setinha colada no botão, com as opções dele. */
function Setinha({ rotulo, tom = "normal", children }: { rotulo: string; tom?: Tom; children: React.ReactNode }) {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger render={
        <button type="button" aria-label={rotulo} title={rotulo}
          className={cn("hidden min-h-12 w-9 flex-none place-items-center rounded-r-xl border-l border-background/60 transition-colors outline-none focus-visible:ring-3 focus-visible:ring-ring md:grid", TOM[tom])} />
      }><ChevronDownIcon className="size-4" /></DropdownMenuTrigger>
      <DropdownMenuContent side="top" align="end" className="min-w-72">{children}</DropdownMenuContent>
    </DropdownMenu>
  );
}

/** Celular: som e câmera num menu só, no topo da chamada (a barra de baixo não tem lugar para as setinhas). */
export function OpcoesCelular() {
  return (
    <DropdownMenu>
      <DropdownMenuTrigger render={<Button variant="ghost" size="icon" className="size-11 text-muted-foreground" aria-label={t.opcoes} title={t.opcoes} />}>
        <SlidersHorizontalIcon className="size-5" />
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end" className="min-w-72"><OpcoesSom /><DropdownMenuSeparator /><OpcoesCamera /></DropdownMenuContent>
    </DropdownMenu>
  );
}

const PAR = "flex min-w-0 flex-1 md:flex-none";

/** Barra de baixo do palco. */
export function Controles({ ch, sala, novas, abrirConversa }: { ch: EstadoChamada; sala: string; novas: number; abrirConversa: () => void }) {
  const captura = modoTela();
  const desligado = ch.fase !== "conectada";
  return (
    <div role="toolbar" aria-label={t.controles} className="@container flex-none">
      {ch.somBloqueado && (
        <div className="mb-2 flex justify-center"><Button className="h-11 md:h-9" onClick={() => void liberarSom()} title={t.somBloqueado}><Volume2Icon /> {t.ativarSom}</Button></div>
      )}
      <div className="flex justify-center gap-1.5 md:gap-2">
        <span className={PAR}>
          <Controle icone={ch.microfone ? MicIcon : MicOffIcon} tom={ch.microfone ? "normal" : "fechado"} comOpcoes disabled={desligado} aria-pressed={!ch.microfone}
            rotulo={ch.microfone ? t.fecharMicrofone : t.abrirMicrofone} texto={ch.microfone ? t.curtos.silenciar : t.curtos.abrirMicrofone}
            curto={ch.microfone ? t.curtos.silenciar : t.curtos.falar} onClick={() => void alternarMicrofone()} />
          <Setinha rotulo={t.modoSom} tom={ch.microfone ? "normal" : "fechado"}><OpcoesSom /></Setinha>
        </span>
        <span className={PAR}>
          <Controle icone={ch.camera ? VideoIcon : VideoOffIcon} tom={ch.camera ? "ativo" : "normal"} comOpcoes disabled={desligado} aria-pressed={ch.camera}
            rotulo={ch.camera ? t.fecharCamera : t.abrirCamera} texto={ch.camera ? t.fecharCamera : t.abrirCamera} curto={t.curtos.camera} onClick={() => void alternarCamera()} />
          <Setinha rotulo={t.qualidadeCamera} tom={ch.camera ? "ativo" : "normal"}><OpcoesCamera /></Setinha>
        </span>
        {(captura === "app" || captura === "ios") && <span className={PAR}><TelaPeloApp sala={sala} modo={captura} desligado={desligado} /></span>}
        {captura === "navegador" && (
          <span className={PAR}>
            <Controle icone={ch.compartilhando ? MonitorOffIcon : MonitorUpIcon} tom={ch.compartilhando ? "ativo" : "normal"} comOpcoes disabled={desligado} aria-pressed={ch.compartilhando}
              rotulo={ch.compartilhando ? t.pararTela : t.compartilharTela} texto={ch.compartilhando ? t.curtos.pararTela : t.curtos.mostrarTela} curto={t.curtos.tela} onClick={() => void alternarTela()} />
            <Setinha rotulo={t.qualidadeTela} tom={ch.compartilhando ? "ativo" : "normal"}><OpcoesTela compartilhando={ch.compartilhando} /></Setinha>
          </span>
        )}
        <span className="hidden md:flex"><BotaoTranscricao /></span>
        <span className="hidden md:flex"><BotaoAgente /></span>
        <button type="button" onClick={abrirConversa} className={cn(classeControle("normal"), "relative md:hidden")} aria-label={novas > 0 ? t.conversaNovas(novas) : t.conversa}>
          <MessageSquareIcon aria-hidden /><span aria-hidden>{t.curtos.conversa}</span>
          {novas > 0 && <span aria-hidden className="absolute top-1.5 right-[calc(50%-1.1rem)] size-2.5 rounded-full bg-primary" />}
        </button>
        <Controle icone={PhoneOffIcon} tom="sair" rotulo={t.sair} texto={t.curtos.sair} curto={t.curtos.sair} onClick={() => void sairDaChamada()} />
      </div>
    </div>
  );
}
