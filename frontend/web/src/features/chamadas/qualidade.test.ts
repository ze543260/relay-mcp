import { describe, expect, it } from "vitest";
import { definirQualidadeTela, ehQualidadeTela, PRESETS_TELA, qualidadeTela } from "./qualidade";

describe("qualidade da tela", () => {
  it("padrão é texto (1080p 15 fps) e a máxima é 4K 60 fps", () => {
    expect(qualidadeTela()).toBe("texto");
    expect(PRESETS_TELA.texto).toMatchObject({ altura: 1080, fps: 15 });
    expect(PRESETS_TELA.uhd).toMatchObject({ largura: 3840, altura: 2160, fps: 60 });
  });
  it("só aceita qualidades conhecidas e lembra a escolha", () => {
    expect(ehQualidadeTela("uhd")).toBe(true);
    expect(ehQualidadeTela("toString")).toBe(false);
    expect(ehQualidadeTela(null)).toBe(false);
    definirQualidadeTela("uhd");
    expect(qualidadeTela()).toBe("uhd");
    expect(localStorage.getItem("relay-chamada-qualidade-tela")).toBe("uhd");
  });
});

describe("modo de som", () => {
  it("começa em voz, só aceita voz/alta e lembra a escolha", async () => {
    const { ehModoSom, gravarModoSom, modoSom } = await import("./qualidade");
    expect(modoSom()).toBe("voz");
    expect(ehModoSom("alta")).toBe(true);
    expect(ehModoSom("musica")).toBe(false);
    gravarModoSom("alta");
    expect(modoSom()).toBe("alta");
    expect(localStorage.getItem("relay-chamada-modo-som")).toBe("alta");
  });
});
