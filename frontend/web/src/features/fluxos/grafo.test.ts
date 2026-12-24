import { describe, expect, it } from "vitest";
import exemplo from "../../../../../docs/exemplos/implementar-tarefa.json";
import { apagarNo, checar, fontesDe, noNovo, nosDe, opcoesDe, renomear, resumoNo, trocarOpcoes, type DocFluxo, type No } from "./grafo";

const doc = exemplo as unknown as DocFluxo;
const no = (nos: No[], id: string) => nos.find((n) => n.id === id)!;
const trocar = (id: string, mudanca: Partial<No>): DocFluxo =>
  ({ ...doc, nodes: nosDe(doc).map((n) => (n.id === id ? { ...n, ...mudanca } as No : n)) });
const problemas = (d: DocFluxo) => checar(d).map((p) => p.texto).join("\n");

describe("nós de código", () => {
  it("o exemplo da documentação não tem problema", () => {
    expect(checar(doc)).toEqual([]);
  });

  it("aponta o que o servidor recusaria", () => {
    const semPasta = { ...doc, nodes: nosDe(doc).filter((n) => n.id !== "workspace") };
    expect(problemas(semPasta)).toContain("Preparar código");
    expect(problemas(trocar("implement", { code_agent: { profile: "x", access: "read", prompt: "a" } }))).toContain("ler e editar");
    expect(problemas(trocar("plan", { code_agent: { profile: "Meu Perfil", access: "read", prompt: "" } }))).toMatch(/perfil[\s\S]*tarefa do agente/i);
    expect(problemas(trocar("plan", { code_agent: { profile: "x", access: "read", prompt: "a", context: ["sumiu"] } }))).toContain("sumiu");
    expect(problemas(trocar("publish", { push_branch: { message: " " } }))).toContain("mensagem do commit");
  });

  it("renomear e apagar um nó acertam o contexto de quem o lê", () => {
    const contexto = (nos: No[], id: string) => (no(nos, id).code_agent as { context: string[] }).context;
    const nos = renomear(nosDe(doc), "plan", "plano");
    expect(contexto(nos, "implement")).toEqual(["task", "plano", "review_arch", "review_func", "tests"]);
    expect(no(nos, "workspace").next).toBe("plano");
    const sem = apagarNo(nos, "plano");
    expect(contexto(sem, "implement")).not.toContain("plano");
    expect(no(sem, "workspace").next).toBeUndefined();
  });

  it("só oferece como contexto quem deixa texto", () => {
    expect(fontesDe(nosDe(doc), "implement")).toEqual(["task", "diff", "plan", "review_arch", "review_func", "tests", "again"]);
  });

  it("troca as opções do veredito sem mexer nas outras saídas", () => {
    const antes = { id: "a", code_agent: {}, outputs: { nota: "integer" } } as unknown as No;
    const com = trocarOpcoes(antes, ["ok", "fix"]);
    expect(opcoesDe(com)).toEqual(["ok", "fix"]);
    expect(com.outputs).toEqual({ nota: "integer", verdict: { type: "choice", from: ["ok", "fix"] } });
    expect(trocarOpcoes(com, []).outputs).toEqual({ nota: "integer" });
    expect(trocarOpcoes(trocarOpcoes({ id: "a", code_agent: {} } as unknown as No, ["ok"]), []).outputs).toBeUndefined();
  });

  it("resume os nós novos", () => {
    expect(resumoNo(noNovo("push_branch", "p"))).toBe("{task_title}");
    expect(resumoNo(no(nosDe(doc), "implement"))).toMatch(/^implementer \(edita\): Implemente/);
  });
});
