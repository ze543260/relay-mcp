import { createRootRoute, createRoute, createRouter, Outlet } from "@tanstack/react-router";
import { useToasterPedido } from "@/shared/lib/avisar";
import { lazy, Suspense, type JSX } from "react";
import { Casca } from "@/features/casca/Casca";
import { RotaInicio } from "./rotas/RotaInicio";
import { RotaSala } from "./rotas/RotaSala";
import { ehFiltro, type FiltroAtividade } from "@/features/atividade/atividade";

// Login (zod, RHF) e /config (tabela, diálogos) só carregam quando abertos.
const preguicoso = (carregar: () => Promise<{ default: () => JSX.Element }>) => {
  const C = lazy(carregar);
  return () => <Suspense fallback={<div className="h-dvh bg-background" />}><C /></Suspense>;
};
const RotaEntrar = preguicoso(() => import("./rotas/RotaEntrar").then((m) => ({ default: m.RotaEntrar })));
const RotaConvite = preguicoso(() => import("./rotas/RotaConta").then((m) => ({ default: m.RotaConvite })));
const RotaRedefinir = preguicoso(() => import("./rotas/RotaConta").then((m) => ({ default: m.RotaRedefinir })));
const RotaDs = preguicoso(() => import("./rotas/RotaDs").then((m) => ({ default: m.RotaDs })));
const RotaConectar = preguicoso(() => import("@/features/oauth/Conectar").then((m) => ({ default: m.RotaConectar })));
const RotaConfig = preguicoso(() => import("./rotas/RotaConfig").then((m) => ({ default: m.RotaConfig })));

const RotaPessoas = preguicoso(() => import("./rotas/RotaPessoas").then((m) => ({ default: m.RotaPessoas })));
const RotaAtividade = preguicoso(() => import("./rotas/RotaAtividade").then((m) => ({ default: m.RotaAtividade })));
const RotaPaginas = preguicoso(() => import("./rotas/RotaPaginas").then((m) => ({ default: m.RotaPaginas })));
const RotaBusca = preguicoso(() => import("./rotas/RotaBusca").then((m) => ({ default: m.RotaBusca })));

const Toaster = lazy(() => import("@/components/ui/sonner"));

function Raiz() {
  const toaster = useToasterPedido();
  return (
    <>
      <Outlet />
      {toaster && <Suspense fallback={null}><Toaster position="top-center" /></Suspense>}
    </>
  );
}

const raiz = createRootRoute({ component: Raiz });

// Telas logadas: a barra lateral, a busca e os avisos ficam em volta e não remontam ao trocar de tela.
const casca = createRoute({ getParentRoute: () => raiz, id: "casca", component: Casca });

export type VerInicio = "tarefas" | "canais";
export const rotaInicio = createRoute({
  getParentRoute: () => casca,
  path: "/",
  validateSearch: (s: Record<string, unknown>): { ver?: VerInicio } =>
    s.ver === "tarefas" || s.ver === "canais" ? { ver: s.ver } : {},
  component: RotaInicio,
});

const ABAS = ["conversa", "quadro", "memoria", "artefatos", "fluxos"] as const;
export type Aba = (typeof ABAS)[number];
interface BuscaDaSala {
  aba?: Aba;
  /** Mensagem para onde rolar. */
  msg?: number;
  /** Mensagem que já abre citada no campo de escrita. */
  responder?: number;
  tarefa?: number;
  artefato?: number;
  /** Fio aberto (id da mensagem que o começou). */
  fio?: number;
}
const idDe = (v: unknown): number | undefined => (Number.isInteger(Number(v)) && Number(v) > 0 ? Number(v) : undefined);

export const rotaEntrar = createRoute({
  getParentRoute: () => raiz,
  path: "/entrar",
  validateSearch: (s: Record<string, unknown>): { volta?: string } =>
    typeof s.volta === "string" ? { volta: s.volta } : {},
  component: RotaEntrar,
});

export const rotaSala = createRoute({
  getParentRoute: () => casca,
  path: "/s/$sala",
  params: {
    parse: ({ sala }) => ({ sala: decodeURIComponent(sala).slice(0, 64) }),
    stringify: ({ sala }) => ({ sala: encodeURIComponent(sala) }),
  },
  validateSearch: (s: Record<string, unknown>): BuscaDaSala => {
    const aba = ABAS.find((a) => a === s.aba && a !== "conversa");
    const ids = { msg: idDe(s.msg), responder: idDe(s.responder), tarefa: idDe(s.tarefa), artefato: idDe(s.artefato), fio: idDe(s.fio) };
    return { ...(aba ? { aba } : {}), ...Object.fromEntries(Object.entries(ids).filter(([, v]) => v !== undefined)) };
  },
  component: RotaSala,
});

// Links dos e-mails: o token vem no fragmento (#…).
const rotaConvite = createRoute({ getParentRoute: () => raiz, path: "/convite", component: RotaConvite });
const rotaRedefinir = createRoute({ getParentRoute: () => raiz, path: "/redefinir", component: RotaRedefinir });
const rotaConfig = createRoute({ getParentRoute: () => raiz, path: "/config", component: RotaConfig });
// Fora de /espacos, que é da API.
export const rotaPessoas = createRoute({
  getParentRoute: () => casca,
  path: "/gerir",
  validateSearch: (s: Record<string, unknown>): { ver?: "canais" } => (s.ver === "canais" ? { ver: "canais" } : {}),
  component: RotaPessoas,
});
export const rotaAtividade = createRoute({
  getParentRoute: () => casca,
  path: "/atividade",
  validateSearch: (s: Record<string, unknown>): { filtro?: FiltroAtividade; naoLidas?: boolean } => ({
    ...(ehFiltro(s.filtro) && s.filtro !== "tudo" ? { filtro: s.filtro } : {}),
    ...(s.naoLidas === true || s.naoLidas === "true" ? { naoLidas: true } : {}),
  }),
  component: RotaAtividade,
});

export const rotaPaginas = createRoute({
  getParentRoute: () => casca,
  path: "/paginas",
  validateSearch: (s: Record<string, unknown>): { id?: number } => {
    const id = idDe(s.id);
    return id !== undefined ? { id } : {};
  },
  component: RotaPaginas,
});

export const TIPOS_BUSCA = ["tudo", "mensagens", "paginas", "tarefas", "fatos", "pessoas", "salas"] as const;
export type TipoBusca = (typeof TIPOS_BUSCA)[number];
export const rotaBusca = createRoute({
  getParentRoute: () => casca,
  // /busca é da API.
  path: "/procurar",
  validateSearch: (s: Record<string, unknown>): { q?: string; tipo?: TipoBusca } => {
    const tipo = TIPOS_BUSCA.find((t) => t === s.tipo && t !== "tudo");
    const q = typeof s.q === "string" ? s.q.slice(0, 100) : typeof s.q === "number" ? String(s.q) : "";
    return { ...(q.trim() ? { q } : {}), ...(tipo ? { tipo } : {}) };
  },
  component: RotaBusca,
});

const rotaDs = createRoute({ getParentRoute: () => raiz, path: "/ds", component: RotaDs });
// Consentimento do OAuth (clientes MCP): GET /oauth/autorizar manda para cá com a query do app.
const rotaConectar = createRoute({ getParentRoute: () => raiz, path: "/conectar", component: RotaConectar });

export const router = createRouter({
  routeTree: raiz.addChildren([casca.addChildren([rotaInicio, rotaSala, rotaPessoas, rotaAtividade, rotaPaginas, rotaBusca]), rotaEntrar, rotaConvite, rotaRedefinir, rotaConfig, rotaDs, rotaConectar]),
  defaultPreload: "intent",
});

declare module "@tanstack/react-router" {
  interface Register {
    router: typeof router;
  }
}
