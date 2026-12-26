import { useQueryClient } from "@tanstack/react-query";
import { Navigate, Outlet, useNavigate, useParams, useRouterState } from "@tanstack/react-router";
import { lazy, Suspense, useCallback, useEffect, useMemo, useState } from "react";
import { SidebarInset, SidebarProvider } from "@/components/ui/sidebar";
import { useSessao } from "@/features/auth/sessao";
import { ESPACO_PADRAO, useCanais, useEspacos } from "@/features/espacos/api";
import { ProvedorIdentidade } from "@/features/identidade/identidade";
import type { EstadoConexao } from "@/features/mensagens/useConversa";
import { AbrirPerfilContexto } from "@/features/perfil/api";
import { useMeuStatus, useOcioso } from "@/features/presenca/status";
import { BarraLateral } from "@/features/salas/BarraLateral";
import type { Destino } from "@/features/salas/PaletaSalas";
import type { Mensagem } from "@/shared/api/tipos";
import { gravar, ler } from "@/shared/lib/armazenamento";
import { useAvisos } from "@/shared/lib/avisos";
import { textos } from "@/shared/lib/textos";
import { CascaContexto, type CascaApp } from "./contexto";
import { NavCelular } from "./NavCelular";
import { FaixaChamada } from "@/features/chamadas/Minimizada";
import { useNovidades } from "./useNovidades";

// cmdk + Dialog e o painel de perfil só quando usados.
const PaletaSalas = lazy(() => import("@/features/salas/PaletaSalas").then((m) => ({ default: m.PaletaSalas })));
const PainelPerfil = lazy(() => import("@/features/perfil/PainelPerfil"));

const CHAVE_ESPACO = "relay-espaco";

/** O que fica em volta de toda tela logada: barra lateral, busca, perfil, avisos e a navegação do celular. */
export function Casca() {
  const { nome, admin, estado: estadoSessao, logado } = useSessao();
  const { sala: salaParam } = useParams({ strict: false });
  const sala = salaParam ?? null;
  const caminho = useRouterState({ select: (s) => s.location.pathname });
  const navegar = useNavigate();
  const qc = useQueryClient();

  const { data: espacosLista } = useEspacos(logado);
  const { data: canais } = useCanais(logado);
  const espacos = useMemo(() => espacosLista ?? [], [espacosLista]);
  const [escolhido, setEscolhido] = useState(() => ler(CHAVE_ESPACO));
  // Com um canal aberto, o espaço é o dele; fora, o último usado.
  const idDaSala = sala === null ? null
    : canais?.find((c) => c.nome === sala)?.espaco ?? espacos.find((e) => sala.startsWith(`${e.id}.`))?.id ?? ESPACO_PADRAO;
  const espaco = espacos.find((e) => e.id === (idDaSala ?? escolhido)) ?? espacos.find((e) => e.id === escolhido) ?? espacos.find((e) => e.id === ESPACO_PADRAO) ?? espacos[0];
  useEffect(() => {
    if (sala && espaco) { gravar(CHAVE_ESPACO, espaco.id); setEscolhido(espaco.id); }
  }, [sala, espaco]);
  const trocarEspaco = useCallback((id: string) => {
    gravar(CHAVE_ESPACO, id);
    setEscolhido(id);
    if (sala) void navegar({ to: "/" });
  }, [sala, navegar]);

  // Status: ausente sozinho depois de 10 min parado; "Não perturbe" silencia os avisos do navegador.
  useOcioso(logado);
  const { data: meuStatus } = useMeuStatus(logado);
  const naoPerturbe = meuStatus?.modo === "ocupado";
  const abrirSala = useCallback((destino: string) => void navegar({ to: "/s/$sala", params: { sala: destino }, search: {} }), [navegar]);
  const avisos = useAvisos(nome, sala ? `#${sala}` : caminho === "/gerir" ? textos.casca.pessoas : textos.casca.inicio, abrirSala);
  const avisarChegada = avisos.aoChegar;
  const aoChegar = useCallback((novas: Mensagem[], daSala: string) => {
    void qc.invalidateQueries({ queryKey: ["salas"] });
    void qc.invalidateQueries({ queryKey: ["previa", daSala] });
    if (!naoPerturbe) avisarChegada(novas, daSala);
  }, [qc, naoPerturbe, avisarChegada]);
  // Sem canal aberto, um fluxo só para todos os canais mantém o Início e os avisos em dia.
  useNovidades(logado && sala === null, aoChegar);

  const [conexao, setConexao] = useState<EstadoConexao | null>(null);
  const [perfilAberto, setPerfilAberto] = useState<string | null>(null);
  const abrirPerfil = useCallback((n: string) => { if (n !== "relay") setPerfilAberto(n); }, []);

  const [paletaAberta, setPaletaAberta] = useState(false);
  const [paletaUsada, setPaletaUsada] = useState(false);
  const abrirPaleta = useCallback(() => { setPaletaUsada(true); setPaletaAberta(true); }, []);
  // Monta a paleta (fechada) com a página já parada: o 1º Ctrl+K abre na hora e não perde o que se digita.
  useEffect(() => {
    const t = setTimeout(() => setPaletaUsada(true), 4000);
    return () => clearTimeout(t);
  }, []);
  // O atalho precisa existir antes da paleta carregar.
  useEffect(() => {
    if (paletaUsada) return;
    const aoTeclar = (e: KeyboardEvent) => {
      if (e.key.toLowerCase() === "k" && (e.ctrlKey || e.metaKey)) { e.preventDefault(); abrirPaleta(); }
    };
    document.addEventListener("keydown", aoTeclar);
    return () => document.removeEventListener("keydown", aoTeclar);
  }, [paletaUsada, abrirPaleta]);

  const { ativas, negadas, suportado, alternar } = avisos;
  const casca = useMemo<CascaApp>(() => ({
    sala, espacos, espaco, trocarEspaco, abrirPaleta, conexao, setConexao, aoChegar,
    notificacoes: suportado ? { ativas, negadas, alternar: () => void alternar() } : null,
  }), [sala, espacos, espaco, trocarEspaco, abrirPaleta, conexao, aoChegar, suportado, ativas, negadas, alternar]);

  if (estadoSessao === "fora") return <Navigate to="/entrar" search={sala ? { volta: sala } : {}} replace />;

  // Resultado do Ctrl+K: vai para o canal certo e abre a seção ou o painel do item.
  const aoIr = (d: Destino) => {
    if (d.tipo === "pessoa") return abrirPerfil(d.nome);
    if (d.tipo === "busca") return void navegar({ to: "/procurar", search: { q: d.q } });
    const search = d.tipo === "mensagem" ? { msg: d.id }
      : d.tipo === "tarefa" ? { aba: "quadro" as const, tarefa: d.id }
      : d.tipo === "artefato" ? { aba: "artefatos" as const, artefato: d.id }
      : d.tipo === "fato" ? { aba: "memoria" as const } : {};
    void navegar({ to: "/s/$sala", params: { sala: d.sala }, search });
  };

  return (
    <CascaContexto.Provider value={casca}>
      <ProvedorIdentidade ativo={logado}>
        <AbrirPerfilContexto.Provider value={abrirPerfil}>
          <SidebarProvider className="h-dvh min-h-0">
            <BarraLateral />
            <SidebarInset className="group/sala min-h-0 min-w-0">
              <Outlet />
              {sala === null && <><FaixaChamada /><NavCelular /></>}
            </SidebarInset>
            {paletaUsada && (
              <Suspense fallback={null}>
                <PaletaSalas aberta={paletaAberta} setAberta={setPaletaAberta} salaAtual={sala ?? ""} aoIr={aoIr} />
              </Suspense>
            )}
            {/* Sempre montado (só alterna `open`): montar o Sheet no próprio clique fazia ele fechar na hora. */}
            <Suspense fallback={null}>
              <PainelPerfil nome={perfilAberto} sala={(sala ?? ler("relay-sala") ?? "geral").replace(/\.reuniao-\d+$/, "")} admin={admin} fechar={() => setPerfilAberto(null)} />
            </Suspense>
          </SidebarProvider>
        </AbrirPerfilContexto.Provider>
      </ProvedorIdentidade>
    </CascaContexto.Provider>
  );
}
