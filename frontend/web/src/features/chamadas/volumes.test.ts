import { beforeEach, describe, expect, it } from "vitest";

describe("volumes por participante", () => {
  beforeEach(() => { localStorage.clear(); });

  it("guarda, limita a 0–1 e mudo não perde o nível", async () => {
    const v = await import("./volumes");
    v.gravarVolume("ana", { voz: 0.4 });
    v.gravarVolume("ana", { mudo: true });
    expect(v.volumeDe("ana")).toEqual({ voz: 0.4, mudo: true, tela: 1 });
    expect(v.volumeVoz(v.volumeDe("ana"))).toBe(0);
    v.gravarVolume("ana", { mudo: false, tela: 7 });
    expect(v.volumeVoz(v.volumeDe("ana"))).toBe(0.4);
    expect(v.volumeDe("ana").tela).toBe(1);
    expect(JSON.parse(localStorage.getItem("relay-chamada-volumes") ?? "{}")).toHaveProperty("ana");
  });

  it("voltar ao padrão tira a pessoa do armazenamento", async () => {
    const v = await import("./volumes");
    v.gravarVolume("joao", { voz: 0.5 });
    v.gravarVolume("joao", v.VOLUME_PADRAO);
    expect(v.volumeDe("joao")).toEqual(v.VOLUME_PADRAO);
    expect(JSON.parse(localStorage.getItem("relay-chamada-volumes") ?? "{}")).not.toHaveProperty("joao");
  });
});
