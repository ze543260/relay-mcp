import { describe, expect, it } from "vitest";
import type { Artefato } from "@/features/artefatos/api";
import { MODELOS, conteudoDoModelo } from "./modelos";
import { comLinks, ehPagina, indexar, linksDe, semTituloRepetido, semWikilinks, sumario } from "./paginas";

const art = (id: number, titulo: string, extra: Partial<Artefato> = {}): Artefato => ({
  id, sala: "geral", titulo, tipo: "markdown", versao: 1, estado: "rascunho", criado_por: "ana",
  criado_em: "2026-12-01T00:00:00Z", atualizado_em: `2026-12-0${id}T00:00:00Z`, msg_id: null, ...extra,
});

const paginas = [art(1, "Decisão: Fila"), art(2, "Runbook de deploy"), art(3, "Decisão: fila", { sala: "outro" })];
const indice = indexar(paginas);

describe("ehPagina", () => {
  it("só markdown não arquivado", () => {
    expect(ehPagina(art(1, "a"))).toBe(true);
    expect(ehPagina(art(1, "a", { tipo: "mermaid" }))).toBe(false);
    expect(ehPagina(art(1, "a", { estado: "arquivado" }))).toBe(false);
  });
});

describe("wikilinks", () => {
  it("resolve por título sem acento nem caixa, e o repetido mais recente vence", () => {
    expect(linksDe("ver [[decisao: FILA]] e [[runbook de deploy]]", indice)).toEqual([3, 2]);
  });
  it("aceita o marcador artefato:id e ignora a própria página", () => {
    expect(linksDe("[[artefato:2]] [[artefato:1]]", indice, 1)).toEqual([2]);
  });
  it("troca por link Markdown, com rótulo opcional, e marca o que falta", () => {
    expect(comLinks("[[Runbook de deploy|o runbook]] e [[Nada]]", indice)).toBe("[o runbook](/paginas?id=2) e *Nada*");
  });
  it("não mexe em código", () => {
    expect(comLinks("`[[Runbook de deploy]]`\n```\n[[Nada]]\n```", indice)).toBe("`[[Runbook de deploy]]`\n```\n[[Nada]]\n```");
  });
});

describe("sumario", () => {
  it("pega ## e ### fora de código", () => {
    expect(sumario("# T\n## Contexto\n```\n## não\n```\n### Opção *A*")).toEqual([
      { nivel: 2, texto: "Contexto" },
      { nivel: 3, texto: "Opção A" },
    ]);
  });
});

describe("modelos", () => {
  it("todo modelo começa com o título e nunca é vazio", () => {
    for (const m of MODELOS) expect(conteudoDoModelo(m, "X", "ana").startsWith("# X\n")).toBe(true);
  });
});

describe("prévias", () => {
  it("tira a sintaxe de wikilink", () => {
    expect(semWikilinks("criou [[artefato:1]] **X** e viu [[Runbook]] e [[A|o a]]")).toBe("criou **X** e viu Runbook e o a");
  });
  it("esconde só o H1 igual ao título", () => {
    expect(semTituloRepetido("# Decisão: Fila\n\ncorpo", "decisao: fila")).toBe("\ncorpo");
    expect(semTituloRepetido("# Outro\ncorpo", "Decisão")).toBe("# Outro\ncorpo");
  });
});
