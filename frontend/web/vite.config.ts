import tailwindcss from "@tailwindcss/vite";
import react from "@vitejs/plugin-react";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

// Em dev, o servidor do relay (`cargo run -p relay-api`) e o LiveKit (api/dev/livekit.yaml) rodam à parte, atrás deste proxy.
const API = process.env.RELAY_DEV_API ?? "http://127.0.0.1:8790";
const LIVEKIT = process.env.RELAY_DEV_LIVEKIT ?? "http://127.0.0.1:7880";
const rotasApi = [
  "/.well-known", "/agentes", "/arquivos", "/artefatos", "/busca", "/canais", "/chamadas", "/conta", "/digitando", "/espacos", "/execucoes", "/etiquetas", "/eu", "/fatos",
  "/fluxos", "/jira", "/leituras", "/mcp", "/memoria", "/mensagens", "/nivel", "/oauth", "/pedidos", "/pilha", "/reunioes", "/salas", "/sessao", "/sprints", "/status", "/tarefas", "/transcrever",
];

export default defineConfig({
  plugins: [
    react(),
    tailwindcss(),
  ],
  resolve: { alias: { "@": fileURLToPath(new URL("./src", import.meta.url)) } },
  server: {
    host: true,
    proxy: {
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
