import { describe, expect, it } from "vitest";
import { ErroApi } from "@/shared/api/cliente";
import { semServicoDeChamadas, urlLiveKit } from "./api";
import { lerTranscricao } from "./estado";

describe("urlLiveKit", () => {
  it("mantém URL absoluta", () => {
    expect(urlLiveKit("wss://lk.exemplo/x", { protocol: "https:", host: "relay" })).toBe("wss://lk.exemplo/x");
  });
  it("relativa vira wss no HTTPS e ws no HTTP, no mesmo host", () => {
    expect(urlLiveKit("/lk", { protocol: "https:", host: "relay.rzone.stream" })).toBe("wss://relay.rzone.stream/lk");
    expect(urlLiveKit("lk", { protocol: "http:", host: "localhost:5173" })).toBe("ws://localhost:5173/lk");
  });
});

describe("semServicoDeChamadas", () => {
  it("só o 404 de rota inexistente (servidor sem LiveKit)", () => {
    expect(semServicoDeChamadas(new ErroApi(404, "rota", null, null))).toBe(true);
    expect(semServicoDeChamadas(new ErroApi(404, "sala_invalida", null, null))).toBe(false);
    expect(semServicoDeChamadas(new ErroApi(502, "chamadas_indisponiveis", null, null))).toBe(false);
  });
});

describe("lerTranscricao", () => {
  it("lê os metadados da sala e trata o resto como desligada", () => {
    expect(lerTranscricao('{"transcricao":{"por":"José","desde":1766100000}}')).toEqual({ por: "José", desde: 1766100000 });
    expect(lerTranscricao('{"transcricao":{"por":"José","desde":1,"externa":"Google Colab"}}')?.externa).toBe("Google Colab");
    expect(lerTranscricao('{"transcricao":{"por":"José","desde":1,"externa":3}}')).toEqual({ por: "José", desde: 1 });
    expect(lerTranscricao("{}")).toBeNull();
    expect(lerTranscricao("")).toBeNull();
    expect(lerTranscricao(undefined)).toBeNull();
    expect(lerTranscricao("não é json")).toBeNull();
    expect(lerTranscricao('{"transcricao":null}')).toBeNull();
  });
});
