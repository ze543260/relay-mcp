import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

// Em dev, a API do relay roda à parte (relay_server.py) e o Vite faz o proxy.
const API = process.env.RELAY_DEV_API ?? "http://127.0.0.1:8790";
const rotasApi = [
  "/agentes", "/eu", "/status", "/busca", "/tarefas", "/etiquetas", "/sprints", "/reunioes", "/fatos", "/memoria", "/artefatos", "/fluxos", "/jira", "/arquivos",
];
// Rotas já migradas para o relay-api (Rust) e o LiveKit local (api/dev/livekit.yaml).
const API_RS = process.env.RELAY_DEV_API_RS ?? "http://127.0.0.1:8791";
const LIVEKIT = process.env.RELAY_DEV_LIVEKIT ?? "http://127.0.0.1:7880";

export default defineConfig({
  plugins: [
    react(),
    tailwindcss(),
  ],
  resolve: { alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) } },
  server: {
    host: true,
    proxy: {
      "/chamadas": { target: API_RS, changeOrigin: true },
      // Login: no Rust (como em produção) quando ele está rodando; sem RELAY_DEV_API_RS, fica no Python.
      "/sessao": { target: process.env.RELAY_DEV_API_RS ? API_RS : API, changeOrigin: true },
      // Contas com senha e convites: só existem no Rust.
      "/conta": { target: API_RS, changeOrigin: true },
      "/pilha": { target: API_RS, changeOrigin: true },
      // Só leitura dos anexos (lista da sala e info). Subir e baixar seguem no Python.
      "^/arquivos/[^/]+/info": { target: API_RS, changeOrigin: true },
      "^/arquivos(\\?.*)?$": { target: API_RS, changeOrigin: true },
      // Espaços, canais e escopos de token (Fase 0).
      "/espacos": { target: API_RS, changeOrigin: true },
      "/canais": { target: API_RS, changeOrigin: true },
      "^/agentes/[^/]+/escopos": { target: API_RS, changeOrigin: true },
      // Mensagens, tempo real (SSE), leituras e "digitando" (Fase 0, PR 4).
      "/mensagens": { target: API_RS, changeOrigin: true },
      "/salas": { target: API_RS, changeOrigin: true },
      "/digitando": { target: API_RS, changeOrigin: true },
      "/leituras": { target: API_RS, changeOrigin: true },
      "/lk": { target: LIVEKIT, ws: true, changeOrigin: true, rewrite: (p) => p.replace(/^\/lk/, "") },
      ...Object.fromEntries(rotasApi.map((rota) => [rota, { target: API, changeOrigin: true }])),
    },
  },
  test: {
    environment: "jsdom",
    setupFiles: ["./src/test/setup.ts"],
    include: ["src/**/*.test.{ts,tsx}"],
    css: false,
  },
  build: {
    rollupOptions: {
      output: {
        manualChunks: (id) => (id.includes("katex") || id.includes("highlight.js") ? "markdown-pesado" : undefined),
      },
    },
  },
});
