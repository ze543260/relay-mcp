import { describe, expect, it } from "vitest";
import type { Mensagem } from "@/shared/api/tipos";
import { indexarFios, mensagensDoFio, raizDe } from "./fios";

const msg = (id: number, de: string, reply_to?: number, criado = id): Mensagem =>
  ({ id, de, para: null, texto: `m${id}`, criado, ...(reply_to !== undefined ? { reply_to } : {}) });

describe("raizDe", () => {
  it("sobe pela cadeia de respostas até a mensagem original", () => {
    const ms = [msg(1, "ana"), msg(2, "bia", 1), msg(3, "caio", 2)];
    const porId = new Map(ms.map((m) => [m.id, m]));
    expect(raizDe(ms[2]!, porId)).toBe(1);
    expect(raizDe(ms[0]!, porId)).toBe(1);
  });

  it("usa o id citado quando a original não está carregada", () => {
    const ms = [msg(5, "ana", 2), msg(6, "bia", 5)];
    const porId = new Map(ms.map((m) => [m.id, m]));
    expect(raizDe(ms[1]!, porId)).toBe(2);
  });

  it("não entra em laço com respostas circulares", () => {
    const ms = [msg(1, "ana", 2), msg(2, "bia", 1)];
    const porId = new Map(ms.map((m) => [m.id, m]));
    expect([1, 2]).toContain(raizDe(ms[0]!, porId));
  });
});

describe("indexarFios", () => {
  it("conta respostas e ordena participantes do mais recente", () => {
    const ms = [msg(1, "ana"), msg(2, "bia", 1), msg(3, "caio", 2), msg(4, "bia", 1), msg(5, "relay", 1)];
    const fio = indexarFios(ms).get(1);
    expect(fio).toEqual({ total: 3, participantes: ["bia", "caio"], ultimaMs: 4000 });
  });

  it("mensagem sem resposta não tem fio", () => {
    expect(indexarFios([msg(1, "ana"), msg(2, "bia")]).size).toBe(0);
  });
});

describe("mensagensDoFio", () => {
  it("separa a raiz e devolve as respostas em ordem", () => {
    const ms = [msg(1, "ana"), msg(9, "bia", 1, 3), msg(7, "caio", 9, 2), msg(8, "dani")];
    const fio = mensagensDoFio(1, ms);
    expect(fio.raiz?.id).toBe(1);
    expect(fio.respostas.map((m) => m.id)).toEqual([7, 9]);
  });
});
