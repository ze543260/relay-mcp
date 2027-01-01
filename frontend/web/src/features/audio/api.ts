import { subirArquivo } from "@/shared/api/arquivos";
import { api, ErroApi } from "@/shared/api/cliente";
import type { Anexo } from "@/shared/api/tipos";
import type { Gravacao } from "./gravador";

// Contrato da #18 (back do Prisma), proposto em #geral [653].

/** Sobe o áudio como anexo comum, com duração e onda nos cabeçalhos (a API guarda com o arquivo). */
export const subirAudio = (g: Gravacao, aoProgresso?: (f: number) => void): Promise<Anexo> =>
  subirArquivo(g.arquivo, aoProgresso, undefined, { "X-Audio-Duracao-Ms": String(g.duracao_ms), "X-Audio-Onda": g.onda.join(",") });

/** Transcreve sem postar nada (modo "Inserir como texto"). A sala decide o sigilo: áudio sigiloso não sai da VPS. */
export async function transcrever(sala: string, g: Gravacao): Promise<string> {
  const corpo = new FormData();
  corpo.append("sala", sala);
  corpo.append("audio", g.arquivo, g.arquivo.name);
  const r = await fetch("/transcrever", { method: "POST", credentials: "include", body: corpo, headers: { "X-Relay": "1" } });
  const resposta = (await r.json().catch(() => ({}))) as { transcricao?: string; codigo?: string; detail?: string };
  if (!r.ok) throw new ErroApi(r.status, resposta.codigo ?? null, resposta.detail ?? null, null);
  return resposta.transcricao ?? "";
}

/** O toque do autor: aprova (vai ao agente, ou ao dono dele) ou só mantém o áudio. */
export const decidirAudio = (pedido: number, acao: "aprovar" | "negar") =>
  api<{ estado: string }>(`/pedidos/${pedido}/${acao}`, { metodo: "POST" });
