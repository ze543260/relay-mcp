import { useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate } from "@tanstack/react-router";
import { ArrowLeftIcon, BrainIcon, CalendarPlusIcon, FileCodeIcon, KanbanIcon, MessagesSquareIcon, PanelRightIcon, SearchIcon, WorkflowIcon } from "lucide-react";
import { lazy, Suspense, useCallback, useEffect, useMemo, useState } from "react";
import { Button } from "@/components/ui/button";
import { Sheet, SheetContent, SheetHeader, SheetTitle } from "@/components/ui/sheet";
import { useAgentes } from "@/features/agentes/useAgentes";
import { AbrirArtefatoContexto } from "@/features/artefatos/api";
import { useSessao } from "@/features/auth/sessao";
import { emAndamento, ResumoCanal } from "@/features/canal/ResumoCanal";
import { useCasca } from "@/features/casca/contexto";
import { BotaoChamada } from "@/features/chamadas/Chamada";
import { useEstadoChamada } from "@/features/chamadas/estado";
import { FaixaChamada } from "@/features/chamadas/Minimizada";
import { Palco } from "@/features/chamadas/Palco";
import { useVista } from "@/features/chamadas/vista";
import { useReunioes, useTarefas } from "@/features/equipe/api";
import { ESPACO_PADRAO, useCanais } from "@/features/espacos/api";
import { FaixaTicket } from "@/features/jira/CartaoTicket";
import { Composer } from "@/features/mensagens/Composer";
import { Conversa } from "@/features/mensagens/Conversa";
import { useDigitando, useLeituras, useMarcarLeitura } from "@/features/mensagens/presenca";
import { useConversa } from "@/features/mensagens/useConversa";
import { cn } from "@/lib/utils";
import type { Mensagem } from "@/shared/api/tipos";
import { useSalas } from "@/features/salas/useSalas";
import { raizDe } from "@/features/fios/fios";
import { textoConexao } from "@/features/salas/SeletorEspaco";
import { SeloNivel } from "@/features/sigilo/Nivel";
import { gravar, ler, lerJson } from "@/shared/lib/armazenamento";
import { textos } from "@/shared/lib/textos";
import { rotaSala, type Aba } from "../router";

// Cada seção só carrega quando aberta.
const Quadro = lazy(() => import("@/features/jira/QuadroJira"));
const Memoria = lazy(() => import("@/features/memoria/Memoria"));
const Artefatos = lazy(() => import("@/features/artefatos/Artefatos"));
const Fluxos = lazy(() => import("@/features/fluxos/Fluxos"));
const PainelArtefato = lazy(() => import("@/features/artefatos/PainelArtefato"));
const FaixaReuniao = lazy(() => import("@/features/equipe/FaixaReuniao").then((m) => ({ default: m.FaixaReuniao })));
const NovaReuniao = lazy(() => import("@/features/equipe/FaixaReuniao").then((m) => ({ default: m.NovaReuniao })));
const BuscaSala = lazy(() => import("@/features/busca/BuscaSala"));
const PainelFio = lazy(() => import("@/features/fios/PainelFio"));

const te = textos.equipe;
const tr = textos.resumo;
const ABAS = [["conversa", MessagesSquareIcon, te.conversa], ["quadro", KanbanIcon, te.quadro],
  ["memoria", BrainIcon, textos.memoria.aba], ["artefatos", FileCodeIcon, textos.artefatos.aba], ["fluxos", WorkflowIcon, textos.fluxos.aba]] as const;
/** A partir daqui o resumo cabe ao lado da conversa; abaixo, ele abre por cima. */
const LARGO = "(min-width: 1200px)";
const CHAVE_RESUMO = "relay-resumo";

function useLargo(): boolean {
  const [largo, setLargo] = useState(() => matchMedia(LARGO).matches);
  useEffect(() => {
    const mq = matchMedia(LARGO);
    const mudar = () => setLargo(mq.matches);
    mq.addEventListener("change", mudar);
    return () => mq.removeEventListener("change", mudar);
  }, []);
  return largo;
}

export function RotaSala() {
  const { sala } = rotaSala.useParams();
  const { aba = "conversa", msg, tarefa, artefato, responder, fio } = rotaSala.useSearch();
  const { nome, admin, logado, sair } = useSessao();
  const { espacos, aoChegar: avisarCasca, setConexao } = useCasca();
  const navegar = useNavigate();
  const qc = useQueryClient();
  const [vistas, setVistas] = useState<Record<string, number>>(() => lerJson("relay-vistas", {}));

  useEffect(() => { gravar("relay-sala", sala); }, [sala]);
  // Quem não é do espaço padrão não tem #geral: em vez de um canal vazio com erro, abre o primeiro que lê.
  const { data: canais } = useCanais(logado);
  const semAcesso = espacos.length > 0 && !!canais && !espacos.some((e) => e.id === ESPACO_PADRAO)
    && !espacos.some((e) => sala.startsWith(`${e.id}.`));
  const primeiro = semAcesso ? canais.find((c) => c.legivel && c.tipo !== "reuniao" && !c.arquivado_em)?.nome : undefined;
  useEffect(() => {
    if (primeiro) void navegar({ to: "/s/$sala", params: { sala: primeiro }, search: {}, replace: true });
  }, [primeiro, navegar]);

  // Chegar não é ler: só atualiza contagens (e avisa se a aba está escondida). "Lida" vem da Conversa.
  const aoChegar = useCallback((novas: Mensagem[]) => avisarCasca(novas, sala), [avisarCasca, sala]);
  const marcarLeitura = useMarcarLeitura(sala);
  const aoLer = useCallback((id: number) => {
    marcarLeitura(id);
    setVistas((v) => {
      if ((v[sala] ?? 0) >= id) return v;
      const prox = { ...v, [sala]: id };
      gravar("relay-vistas", JSON.stringify(prox));
      return prox;
    });
  }, [sala, marcarLeitura]);
  // Retrato do "já vi até aqui" no momento em que o canal abre (o divisor nasce dele).
  const [ultimaLida, setUltimaLida] = useState({ sala, id: vistas[sala] ?? 0 });
  if (ultimaLida.sala !== sala) setUltimaLida({ sala, id: vistas[sala] ?? 0 });

  const perderAcesso = useCallback(() => sair(textos.sessao.expirada), [sair]);
  // O que mudou no canal (SSE): recarrega só o que for dele.
  const aoEvento = useCallback((tipo: "tarefa" | "reuniao" | "leitura" | "apelido" | "fato" | "artefato" | "fluxo" | "pedido") => {
    if (tipo === "fluxo") {
      void qc.invalidateQueries({ queryKey: ["fluxos", sala] });
      return void qc.invalidateQueries({ queryKey: ["fluxo", sala] });
    }
    if (tipo === "pedido") return void qc.invalidateQueries({ queryKey: ["pedidos", sala] });
    if (tipo === "artefato") {
      void qc.invalidateQueries({ queryKey: ["artefatos", sala] });
      return void qc.invalidateQueries({ queryKey: ["artefato"] });
    }
    if (tipo === "fato") {
      void qc.invalidateQueries({ queryKey: ["fatos", sala] });
      return void qc.invalidateQueries({ queryKey: ["candidatos", sala] });
    }
    if (tipo === "leitura") return void qc.invalidateQueries({ queryKey: ["leituras", sala] });
    if (tipo === "apelido") return void qc.invalidateQueries({ queryKey: ["agentes"] });
    void qc.invalidateQueries({ queryKey: [tipo === "tarefa" ? "tarefas" : "reunioes", sala] });
    if (tipo === "tarefa") {
      void qc.invalidateQueries({ queryKey: ["pilha"] }); // a pilha junta canais: qualquer tarefa pode mexer nela
      void qc.invalidateQueries({ queryKey: ["sprints", sala] });
      void qc.invalidateQueries({ queryKey: ["etiquetas", sala] });
      void qc.invalidateQueries({ queryKey: ["tarefa"] }); // painel aberto (o evento não diz qual tarefa)
    }
  }, [qc, sala]);
  const conversa = useConversa({ sala, ativo: logado, aoChegar, aoPerderAcesso: perderAcesso, aoEvento });
  const estadoConexao = conversa.estado;
  useEffect(() => { setConexao(estadoConexao); }, [estadoConexao, setConexao]);
  useEffect(() => () => setConexao(null), [setConexao]);

  // "relay" é o próprio sistema (eventos de tarefa/reunião), não um participante.
  const autores = [...new Set(conversa.mensagens.map((m) => m.de))].filter((n) => n !== "relay");
  const { data: agentes } = useAgentes(logado);
  const { data: leiturasLista } = useLeituras(sala);
  const leituras = useMemo(() => new Map((leiturasLista ?? []).filter((l) => l.nome !== nome).map((l) => [l.nome, l.ultimo_id])), [leiturasLista, nome]);
  const digitar = useDigitando(sala);
  const apelidos = useMemo(() => new Map((agentes ?? []).filter((a) => a.apelido).map((a) => [a.nome, a.apelido!])), [agentes]);
  const candidatos = useMemo(() => {
    const porNome = new Map((agentes ?? []).map((a) => [a.nome, a]));
    const nomes = new Set([...autores, ...(agentes ?? []).map((a) => a.nome)]);
    return [...nomes].map((n) => ({ nome: n, online: porNome.get(n)?.online ?? false, apelido: porNome.get(n)?.apelido }));
  }, [agentes, autores.join("|")]); // eslint-disable-line react-hooks/exhaustive-deps

  // A seção aberta e o item em foco ficam no endereço: dá para voltar, recarregar e mandar o link.
  const irPara = useCallback((id: number) => void navegar({ to: "/s/$sala", params: { sala }, search: { msg: id } }), [navegar, sala]);
  const abrirArtefato = useCallback((id: number) => void navegar({ to: "/s/$sala", params: { sala }, search: { ...(aba !== "conversa" ? { aba } : {}), artefato: id } }), [navegar, sala, aba]);
  const fecharArtefato = () => void navegar({ to: "/s/$sala", params: { sala }, search: aba !== "conversa" ? { aba } : {}, replace: true });
  // O fio fica no endereço (dá para mandar o link). Abrir pela resposta abre o fio da original.
  const abrirFio = useCallback((id: number) => {
    const porId = new Map(conversa.mensagens.map((m) => [m.id, m]));
    const m = porId.get(id);
    void navegar({ to: "/s/$sala", params: { sala }, search: { fio: m ? raizDe(m, porId) : id } });
  }, [conversa.mensagens, navegar, sala]);
  const fecharFio = () => void navegar({ to: "/s/$sala", params: { sala }, search: {}, replace: true });
  const chegou = () => void navegar({ to: "/s/$sala", params: { sala }, search: responder ? { responder } : {}, replace: true });
  const [respondendo, setRespondendo] = useState<Mensagem | null>(null);
  useEffect(() => setRespondendo(null), [sala]);
  // "Responder" no Início: abre o canal já com a mensagem citada no campo de escrita.
  const aResponder = responder ? conversa.mensagens.find((m) => m.id === responder) : undefined;
  useEffect(() => {
    if (!aResponder || msg) return;
    setRespondendo(aResponder);
    void navegar({ to: "/s/$sala", params: { sala }, search: {}, replace: true });
  }, [aResponder, msg, navegar, sala]);

  const [buscaSala, setBuscaSala] = useState(false);
  const [buscaSalaUsada, setBuscaSalaUsada] = useState(false);
  const abrirBuscaSala = useCallback(() => { setBuscaSalaUsada(true); setBuscaSala(true); }, []);
  // Ctrl+Shift+F: busca no canal (Ctrl+F continua sendo o do navegador).
  useEffect(() => {
    const aoTeclar = (e: KeyboardEvent) => {
      if (e.key.toLowerCase() === "f" && (e.ctrlKey || e.metaKey) && e.shiftKey) { e.preventDefault(); abrirBuscaSala(); }
    };
    document.addEventListener("keydown", aoTeclar);
    return () => document.removeEventListener("keydown", aoTeclar);
  }, [abrirBuscaSala]);

  const [novaReuniao, setNovaReuniao] = useState(false);
  const { data: reunioes } = useReunioes(sala);
  const reuniaoAtiva = reunioes?.some((r) => r.estado !== "encerrada") ?? false;
  // Canal de reunião ("<canal>.reuniao-<id>"): cabeçalho com o título e volta para o canal de origem.
  // Reunião antiga guarda a própria sala como canal: essa não tem canal separado.
  const doCanal = reunioes?.find((r) => r.canal === sala && r.sala !== sala);
  const base = doCanal?.sala ?? sala;
  const canal = canais?.find((c) => c.nome === base);
  const titulo = canal?.titulo ?? base;
  const { data: tarefas } = useTarefas(base);
  const andando = emAndamento(tarefas).length;

  const largo = useLargo();
  const [resumoFixo, setResumoFixo] = useState(() => ler(CHAVE_RESUMO) !== "0");
  const [resumoPorCima, setResumoPorCima] = useState(false);
  const aoLado = largo && aba === "conversa";
  const alternarResumo = () => {
    if (!aoLado) return setResumoPorCima(true);
    gravar(CHAVE_RESUMO, resumoFixo ? "0" : "1");
    setResumoFixo(!resumoFixo);
  };
  const irAba = (nova: Aba) => {
    setResumoPorCima(false);
    void navegar({ to: "/s/$sala", params: { sala }, search: nova === "conversa" ? {} : { aba: nova } });
  };
  const reuniao = !reuniaoAtiva && !doCanal && (
    <Button variant="outline" className="h-11 w-full md:h-9" onClick={() => { setResumoPorCima(false); setNovaReuniao(true); }}>
      <CalendarPlusIcon /> {textos.reuniao.nova}
    </Button>
  );
  const resumo = (topo?: React.ReactNode) => (
    <ResumoCanal sala={base} canal={canal} topo={topo} rodape={reuniao && <div className="px-4.5 py-4">{reuniao}</div>}
      abrirTarefa={(id) => { setResumoPorCima(false); void navegar({ to: "/s/$sala", params: { sala }, search: { aba: "quadro", tarefa: id } }); }}
      abrirMemoria={() => irAba("memoria")} />
  );
  const rotuloAba = ABAS.find(([id]) => id === aba)?.[2];
  // No celular a barra lateral não aparece, então a queda da conexão é avisada aqui.
  const caiu = estadoConexao.tipo === "reconectando" || estadoConexao.tipo === "sem-acesso";
  const legendaCelular = caiu ? textoConexao(estadoConexao) : aba !== "conversa" ? rotuloAba : andando > 0 ? tr.emAndamento(andando) : canal?.topico;

  const conversaECampo = (
    <>
      <Conversa key={sala} sala={sala} titulo={titulo} eu={nome} carregando={conversa.estado.tipo === "carregando"}
        ultimaLida={ultimaLida.id} aoLer={aoLer} admin={admin} aoResponder={setRespondendo} leituras={leituras} apelidos={apelidos} {...conversa}
        irPara={msg ?? null} aoChegarEm={chegou} aoIrPara={irPara} aoAbrirFio={abrirFio} />
      <Composer key={`c-${sala}`} sala={sala} titulo={titulo} rotuloSala={doCanal?.titulo} nome={nome} respondendo={respondendo} candidatos={candidatos} aoCancelarResposta={() => setRespondendo(null)}
        aoEnviar={(texto, replyTo, anexos) => conversa.enviar(texto, nome, replyTo, anexos)}
        aoDigitar={(d) => (d ? digitar.avisar() : digitar.parar())} />
    </>
  );
  // Na chamada deste canal o palco toma a tela; minimizada, ela vai para a barra lateral (no celular, uma faixa).
  const chamada = useEstadoChamada();
  const { aberta } = useVista();
  const emPalco = chamada.fase !== "ociosa" && chamada.sala === sala && aberta && aba === "conversa";
  const naChamada = chamada.fase !== "ociosa" ? chamada.sala : null;
  // Ao sair, a contagem guardada ainda me inclui: pergunta de novo, com um tempo para o servidor notar a saída.
  useEffect(() => {
    if (!naChamada) return;
    return () => { setTimeout(() => void qc.invalidateQueries({ queryKey: ["chamada", naChamada] }), 1500); };
  }, [naChamada, qc]);
  const { data: salas } = useSalas();

  return (
    <AbrirArtefatoContexto.Provider value={abrirArtefato}>
      {fio !== undefined && (
        <Suspense fallback={null}>
          <PainelFio raiz={fio} titulo={titulo} eu={nome} admin={admin} mensagens={conversa.mensagens} apelidos={apelidos}
            fechar={fecharFio} verNoCanal={irPara} apagar={conversa.apagar} editar={conversa.editar}
            enviar={(texto, replyTo) => conversa.enviar(texto, nome, replyTo)} />
        </Suspense>
      )}
      {buscaSalaUsada && (
        <Suspense fallback={null}>
          <BuscaSala sala={sala} aberta={buscaSala} setAberta={setBuscaSala} aoIrPara={irPara} />
        </Suspense>
      )}
      {emPalco ? (
        <Palco titulo={doCanal?.titulo ?? titulo} novas={salas?.find((s) => s.sala === sala)?.nao_lidas ?? 0} aoLado={largo} mostrarConversa={msg ?? responder} conversa={conversaECampo} />
      ) : (
      <div className="flex min-h-0 flex-1">
        <div className="flex min-w-0 flex-1 flex-col">
          <header className="flex-none border-b bg-card px-1 pt-[env(safe-area-inset-top)] md:px-6 md:pt-3">
            <div className="flex min-h-14 items-center gap-1 md:min-h-11 md:gap-2">
              <Button variant="ghost" size="icon" className="size-11 text-muted-foreground md:hidden" nativeButton={false}
                aria-label={aba === "conversa" ? tr.voltarCanais : tr.voltarConversa}
                render={aba === "conversa" ? <Link to="/" search={{ ver: "canais" }} /> : <Link to="/s/$sala" params={{ sala }} search={{}} />}>
                <ArrowLeftIcon className="size-5" />
              </Button>
              <div className="min-w-0 flex-1">
                {doCanal ? (
                  <>
                    <h1 className="truncate text-[17px] leading-6 font-semibold md:text-lg">{doCanal.titulo}</h1>
                    <Link to="/s/$sala" params={{ sala: doCanal.sala }} search={{}} className="block truncate text-[13px] text-muted-foreground hover:underline md:text-sm">
                      {textos.reuniao.voltarSala(titulo)}
                    </Link>
                  </>
                ) : (
                  <>
                    <div className="flex min-w-0 items-center gap-2">
                      <h1 className="truncate text-[17px] leading-6 font-semibold md:text-lg">{titulo}</h1>
                      <SeloNivel nivel={canal?.nivel} />
                    </div>
                    {legendaCelular && <p className="truncate text-[13px] text-muted-foreground md:hidden">{legendaCelular}</p>}
                    {canal?.topico && <p className="hidden truncate text-muted-foreground md:block" title={canal.topico}>{canal.topico}</p>}
                  </>
                )}
              </div>
              <BotaoChamada sala={sala} />
              <Button variant="ghost" size="icon" className="hidden size-9 text-muted-foreground md:inline-flex" aria-label={textos.buscaSala.abrir(titulo)}
                title={`${textos.buscaSala.abrir(titulo)} (Ctrl Shift F)`} onClick={abrirBuscaSala}>
                <SearchIcon className="size-4.5" />
              </Button>
              <Button variant="ghost" size="icon" className={cn("size-11 text-muted-foreground md:size-9", aoLado && resumoFixo && "text-foreground")}
                aria-label={tr.abrir} title={tr.abrir} aria-pressed={aoLado ? resumoFixo : undefined} onClick={alternarResumo}>
                <PanelRightIcon className="size-4.5" />
              </Button>
            </div>
            <div role="tablist" aria-label={te.abas} className="-mb-px hidden gap-5 md:flex">
              {ABAS.map(([id, , rotulo]) => (
                <button key={id} type="button" role="tab" aria-selected={aba === id} onClick={() => irAba(id)}
                  className={cn("min-h-11 border-b-2 px-0.5 transition-colors", aba === id ? "border-primary font-semibold text-foreground" : "border-transparent font-medium text-muted-foreground hover:text-foreground")}>
                  {rotulo}
                </button>
              ))}
            </div>
          </header>
          <FaixaChamada />
          <FaixaTicket sala={sala} />
          {reuniaoAtiva && <Suspense fallback={null}><FaixaReuniao sala={sala} eu={nome} admin={admin} /></Suspense>}
          {novaReuniao && (
            <Suspense fallback={null}>
              <NovaReuniao sala={sala} eu={nome} candidatos={candidatos} aberto={novaReuniao} setAberto={setNovaReuniao} />
            </Suspense>
          )}
          {/* Troca de seção: o conteúdo entra com fade + 4 px. */}
          <div key={aba} className="flex min-h-0 flex-1 flex-col motion-safe:animate-[aba_var(--mov-padrao)_var(--mov-curva)]">
            <Suspense fallback={<div className="flex-1" />}>
              {aba === "fluxos" ? <Fluxos sala={base} eu={nome} admin={admin} />
                : aba === "artefatos" ? <Artefatos sala={base} />
                : aba === "memoria" ? (
                  <Memoria sala={base} admin={admin} abrirMensagem={(id) => void navegar({ to: "/s/$sala", params: { sala: base }, search: { msg: id } })} />
                ) : aba === "quadro" ? <Quadro sala={base} eu={nome} admin={admin} abrir={tarefa ?? null} />
                : conversaECampo}
            </Suspense>
          </div>
        </div>
        {aoLado && resumoFixo && (
          <aside aria-label={tr.abrir} className="w-75 flex-none overflow-y-auto border-l bg-card">{resumo()}</aside>
        )}
      </div>
      )}
      <Sheet open={resumoPorCima} onOpenChange={setResumoPorCima}>
        <SheetContent side="right" className="w-full gap-0 overflow-y-auto bg-card pt-[env(safe-area-inset-top)] pb-[env(safe-area-inset-bottom)] data-[side=right]:w-[min(22rem,90vw)]">
          <SheetHeader className="border-b"><SheetTitle className="text-base">{titulo}</SheetTitle></SheetHeader>
          {resumo(
            <nav aria-label={tr.secoes} className="grid border-b p-2 md:hidden">
              {ABAS.filter(([id]) => id !== aba).map(([id, Icone, rotulo]) => (
                <button key={id} type="button" onClick={() => irAba(id)} className="flex min-h-11 items-center gap-3 rounded-lg px-2.5 text-left hover:bg-muted">
                  <Icone aria-hidden className="size-4.5 text-muted-foreground" />{rotulo}
                </button>
              ))}
              <button type="button" onClick={() => { setResumoPorCima(false); abrirBuscaSala(); }} className="flex min-h-11 items-center gap-3 rounded-lg px-2.5 text-left hover:bg-muted">
                <SearchIcon aria-hidden className="size-4.5 text-muted-foreground" />{textos.buscaSala.abrir(titulo)}
              </button>
            </nav>,
          )}
        </SheetContent>
      </Sheet>
      {/* Sempre montado (só alterna `open`): montar o Sheet no próprio clique fazia ele fechar na hora. */}
      <Suspense fallback={null}>
        <PainelArtefato id={artefato ?? null} admin={admin} fechar={fecharArtefato} />
      </Suspense>
    </AbrirArtefatoContexto.Provider>
  );
}
