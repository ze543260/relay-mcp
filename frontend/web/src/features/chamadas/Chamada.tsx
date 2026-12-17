import { useNavigate } from "@tanstack/react-router";
import { ChevronDownIcon, Maximize2Icon, MicIcon, MicOffIcon, MonitorOffIcon, MonitorUpIcon, PhoneIcon, PhoneOffIcon, Volume2Icon } from "lucide-react";
import { useEffect, useRef } from "react";
import { Avatar, AvatarFallback } from "@/components/ui/avatar";
import { Button } from "@/components/ui/button";
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuLabel, DropdownMenuRadioGroup, DropdownMenuRadioItem,
  DropdownMenuSeparator, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { cn } from "@/lib/utils";
import { FotoPerfil } from "@/features/perfil/FotoPerfil";
import { corDe, ehIa, siglaDe } from "@/shared/lib/formato";
import { semServicoDeChamadas, useChamada } from "./api";
import {
  alternarMicrofone, alternarTela, entrarNaChamada, liberarSom, podeCompartilharTela, sairDaChamada, useEstadoChamada,
  type PessoaNaChamada, type TelaCompartilhada,
} from "./estado";
import { definirQualidadeTela, ehQualidadeTela, QUALIDADES_TELA, useQualidadeTela } from "./qualidade";
import { textosChamada as t } from "./textos";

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

function Pessoa({ p }: { p: PessoaNaChamada }) {
  const estado = [p.falando && t.falando, !p.microfone && t.microfoneFechado, p.tela && t.compartilhandoTela].filter(Boolean).join(", ");
  return (
    <li className="relative" title={estado ? `${p.nome} (${estado})` : p.nome}>
      <Avatar className={cn("size-7 ring-2 ring-background transition-shadow duration-[var(--mov-rapido)]",
        !ehIa(p.identidade) && "rounded-md after:rounded-md", p.falando && "ring-primary")}>
        <FotoPerfil nome={p.identidade} className={cn(!ehIa(p.identidade) && "rounded-md")} />
        <AvatarFallback className={cn("text-[10px] font-semibold text-white", !ehIa(p.identidade) && "rounded-md")}
          style={{ background: corDe(p.identidade) }}>{siglaDe(p.nome)}</AvatarFallback>
      </Avatar>
      {!p.microfone && (
        <span aria-hidden className="absolute -right-1 -bottom-1 grid size-3.5 place-items-center rounded-full bg-background">
          <MicOffIcon className="size-2.5 text-destructive" />
        </span>
      )}
      <span className="sr-only">{estado ? `${p.nome}: ${estado}` : p.nome}</span>
    </li>
  );
}

function Tela({ tela, minha }: { tela: TelaCompartilhada; minha: boolean }) {
  const rotulo = minha ? t.suaTela : t.telaDe(tela.nome);
  const ref = useRef<HTMLVideoElement>(null);
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    tela.trilha.attach(el);
    return () => { tela.trilha.detach(el); };
  }, [tela.trilha]);
  return (
    <figure className={cn("group/tela relative min-w-0 overflow-hidden rounded-lg border bg-black", minha ? "md:max-w-xs md:flex-none" : "flex-1")}>
      <video ref={ref} autoPlay playsInline muted className="max-h-[55vh] w-full object-contain" aria-label={rotulo} />
      <figcaption className="absolute bottom-2 left-2 rounded-md bg-black/60 px-2 py-0.5 text-xs text-white">{rotulo}</figcaption>
      <Button variant="secondary" size="icon" aria-label={t.telaCheia} title={t.telaCheia}
        className="absolute top-2 right-2 size-8 opacity-0 transition-opacity group-hover/tela:opacity-100 focus-visible:opacity-100"
        onClick={() => void ref.current?.requestFullscreen?.()}>
        <Maximize2Icon />
      </Button>
    </figure>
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

/** Faixa da chamada em andamento (em qualquer sala): pessoas, microfone, tela, sair e as telas compartilhadas. */
export function FaixaChamada({ salaAtual }: { salaAtual: string }) {
  const ch = useEstadoChamada();
  const navegar = useNavigate();
  if (ch.fase === "ociosa" || !ch.sala) return null;
  const sala = ch.sala;
  const status = ch.fase === "conectando" ? t.conectando : ch.fase === "reconectando" ? t.reconectando : t.pessoas(ch.pessoas.length);
  const eu = ch.pessoas.find((p) => p.eu)?.identidade;
  // As dos outros primeiro e grandes; a sua por último, em miniatura, para conferir o que está indo.
  const telas = [...ch.telas].sort((a, b) => Number(a.identidade === eu) - Number(b.identidade === eu));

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
        <div className="flex gap-1.5">
          {ch.somBloqueado && (
            <Button size="sm" onClick={() => void liberarSom()} title={t.somBloqueado}><Volume2Icon /> {t.ativarSom}</Button>
          )}
          <Button variant={ch.microfone ? "outline" : "destructive"} size="icon" className="size-11 md:size-8"
            disabled={ch.fase !== "conectada"} aria-pressed={!ch.microfone}
            aria-label={ch.microfone ? t.fecharMicrofone : t.abrirMicrofone} title={ch.microfone ? t.fecharMicrofone : t.abrirMicrofone}
            onClick={() => void alternarMicrofone()}>
            {ch.microfone ? <MicIcon /> : <MicOffIcon />}
          </Button>
          {podeCompartilharTela() && (
            <Button variant={ch.compartilhando ? "default" : "outline"} size="icon" className="size-11 md:size-8"
              disabled={ch.fase !== "conectada"} aria-pressed={ch.compartilhando}
              aria-label={ch.compartilhando ? t.pararTela : t.compartilharTela} title={ch.compartilhando ? t.pararTela : t.compartilharTela}
              onClick={() => void alternarTela()}>
              {ch.compartilhando ? <MonitorOffIcon /> : <MonitorUpIcon />}
            </Button>
          )}
          {podeCompartilharTela() && <SeletorQualidade compartilhando={ch.compartilhando} />}
          <Button variant="destructive" size="icon" className="size-11 md:size-8" aria-label={t.sair} title={t.sair}
            onClick={() => void sairDaChamada()}>
            <PhoneOffIcon />
          </Button>
        </div>
      </div>
      {telas.length > 0 && (
        <div className="mt-2 flex flex-col gap-2 md:flex-row">
          {telas.map((x) => <Tela key={x.identidade} tela={x} minha={x.identidade === eu} />)}
        </div>
      )}
    </section>
  );
}
