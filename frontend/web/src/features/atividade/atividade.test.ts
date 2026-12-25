import { describe, expect, it } from "vitest";
import type { Mensagem, Sala } from "@/shared/api/tipos";
import { atividadeDoCanal, contar, filtrar, porDia, regexMencao } from "./atividade";

const sala: Sala = { sala: "geral", total: 5, agentes: [], nao_lidas: 2 };
const msg = (id: number, de: string, texto: string, extra: Partial<Mensagem> = {}): Mensagem =>
  ({ id, de, para: null, texto, criado: id * 60, ...extra });

describe("regexMencao", () => {
  it("acha o nome e o apelido sem pegar prefixos", () => {
    const r = regexMencao(["jose", "Zé"])!;
    expect(r.test("oi @jose")).toBe(true);
    expect(r.test("oi @zé!")).toBe(true);
    expect(r.test("oi @josefa")).toBe(false);
  });
  it("sem nomes não há menção", () => expect(regexMencao([""])).toBeNull());
});

describe("atividadeDoCanal", () => {
  const ms = [
    msg(1, "jose", "minha pergunta"),
    msg(2, "ana", "resposta, @jose", { reply_to: 1 }),
    msg(3, "bia", "oi @jose"),
    msg(4, "caio", "só pra você", { para: "jose" }),
    msg(5, "relay", "@jose criou tarefa"),
  ];
  const itens = atividadeDoCanal(sala, ms, "jose", regexMencao(["jose"]));

  it("classifica cada mensagem uma vez, na categoria mais forte", () => {
    expect(itens.map((x) => [x.tipo, x.chave])).toEqual([["resposta", "m2"], ["mencao", "m3"], ["direta", "m4"]]);
  });
  it("as últimas não lidas do canal ficam marcadas", () => {
    expect(itens.map((x) => x.naoLida)).toEqual([false, false, true]);
  });
  it("resposta guarda a raiz do fio", () => {
    expect(itens[0]).toMatchObject({ raiz: 1 });
  });
  it("filtra e conta só as não lidas", () => {
    expect(filtrar(itens, "mencoes", false).map((x) => x.chave)).toEqual(["m3"]);
    expect(filtrar(itens, "tudo", true).map((x) => x.chave)).toEqual(["m4"]);
    expect(contar(itens)).toMatchObject({ tudo: 1, diretas: 1, mencoes: 0 });
  });
});

describe("porDia", () => {
  it("agrupa do mais recente para o mais antigo", () => {
    const d1 = Date.parse("2026-12-20T12:00:00"), d2 = Date.parse("2026-12-21T12:00:00");
    const grupos = porDia([{ ms: d1 }, { ms: d2 }, { ms: d2 + 1000 }]);
    expect(grupos.map(([dia, xs]) => [dia, xs.length])).toEqual([["2026-12-21", 2], ["2026-12-20", 1]]);
  });
});
