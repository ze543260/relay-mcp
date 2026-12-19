import { describe, expect, it } from "vitest";
import { moverNoQuadro, ticketDaSala, ticketsNoTexto, type ConfigJira, type QuadroJira, type Ticket } from "./api";

const cfg: ConfigJira = { ligado: true, projetos: ["DEV", "OPS"], site: "https://exemplo.atlassian.net" };

describe("ticketsNoTexto", () => {
  it("acha chave solta e link do site, sem repetir e na ordem", () => {
    expect(ticketsNoTexto("vê o DEV-12 e https://exemplo.atlassian.net/browse/OPS-3, de novo dev-12", cfg)).toEqual(["DEV-12", "OPS-3"]);
  });
  it("ignora código, outros projetos, outros links e pedaços de palavra", () => {
    const texto = "`DEV-1` ```\nDEV-2\n``` ABC-4 XDEV-5 DEV-6x DEV-0 https://github.com/o/DEV-7 /tmp/DEV-8";
    expect(ticketsNoTexto(texto, cfg)).toEqual([]);
  });
  it("respeita o limite e a integração desligada", () => {
    expect(ticketsNoTexto("DEV-1 DEV-2 DEV-3 DEV-4", cfg)).toEqual(["DEV-1", "DEV-2", "DEV-3"]);
    expect(ticketsNoTexto("DEV-1", { ...cfg, ligado: false })).toEqual([]);
    expect(ticketsNoTexto("DEV-1", undefined)).toEqual([]);
  });
});

describe("ticketDaSala", () => {
  it("reconhece a sala do ticket-board", () => {
    expect(ticketDaSala("dev-123", cfg)).toBe("DEV-123");
    expect(ticketDaSala("geral", cfg)).toBeNull();
    expect(ticketDaSala("abc-1", cfg)).toBeNull();
    expect(ticketDaSala("dev-123", { ...cfg, ligado: false })).toBeNull();
  });
});

describe("moverNoQuadro", () => {
  const tk = (chave: string): Ticket => ({ chave, titulo: chave, status: "Tarefas pendentes", categoria: "new", tipo: "Bug",
    prioridade: "", responsavel: "", atualizado: "", url: "" });
  const q: QuadroJira = { board: 1, nome: "", site: "", sprint: null, colunas: [
    { id: "1", nome: "Tarefas pendentes", categoria: "new", tickets: [tk("DEV-1"), tk("DEV-2")] },
    { id: "2", nome: "Concluído", categoria: "done", tickets: [tk("DEV-3")] }] };

  it("leva o cartão para o topo da coluna de destino com o status dela", () => {
    const r = moverNoQuadro(q, "DEV-2", "2");
    expect(r.colunas.map((c) => c.tickets.map((t) => t.chave))).toEqual([["DEV-1"], ["DEV-2", "DEV-3"]]);
    expect(r.colunas[1]!.tickets[0]).toMatchObject({ status: "Concluído", categoria: "done", status_id: "2" });
  });
  it("não mexe se o ticket ou a coluna não existem", () => {
    expect(moverNoQuadro(q, "DEV-9", "2")).toBe(q);
    expect(moverNoQuadro(q, "DEV-1", "9")).toBe(q);
  });
});
