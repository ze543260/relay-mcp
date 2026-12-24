//! As regras de um fluxo, do ponto de vista de quem escreve: o que passa, o que é recusado e com qual código.

use relay_fluxos::{validar, validar_cadeia, validar_parametros, Condicao, Contexto, Fluxo};
use serde_json::{json, Value};

/// Nós na ordem: clone, install, install_ok, per_browser, e2e, summary, failed, done.
fn fluxo() -> Value {
    json!({
        "name": "test-pr", "version": 4, "environment": { "image": "node:22-bookworm" },
        "params": { "repo": { "type": "choice", "from": "approved_repos" }, "pr": { "type": "integer", "min": 1 },
                    "browsers": { "type": "list", "from": ["chromium", "firefox"], "max": 2 } },
        "limits": { "max_steps": 40, "timeout": "20m" },
        "nodes": [
            { "id": "clone", "clone": "{repo}", "ref": "pull/{pr}/head", "next": "install" },
            { "id": "install", "run": ["npm", "ci"], "outputs": { "exit_code": "integer" }, "next": "install_ok" },
            { "id": "install_ok", "if": "install.exit_code == 0", "then": "per_browser", "else": "failed" },
            { "id": "per_browser", "for_each": { "item": "browser", "in": "params.browsers", "max": 2 }, "body": "e2e", "after": "summary" },
            { "id": "e2e", "run": ["npx", "playwright", "test", "--project", "{browser}"],
              "retry": { "times": 2, "when": "e2e.exit_code != 0" }, "outputs": { "exit_code": "integer" } },
            { "id": "summary", "agent": "Resuma os testes.",
              "outputs": { "verdict": { "type": "choice", "from": ["approved", "changes", "blocked"] } }, "next": "done" },
            { "id": "failed", "fail": "npm ci failed" },
            { "id": "done", "end": true },
        ],
        "layout": { "clone": [0, 0], "install": [0, 120] },
    })
}

/// O fluxo com `campo` trocado; `Null` tira o campo.
fn com(campo: &str, valor: Value) -> Value {
    trocar(fluxo(), campo, valor)
}

fn trocar(mut alvo: Value, campo: &str, valor: Value) -> Value {
    let o = alvo.as_object_mut().unwrap();
    if valor.is_null() { o.remove(campo) } else { o.insert(campo.into(), valor) };
    alvo
}

/// O fluxo com um campo do nó `id` trocado.
fn com_no(id: &str, campo: &str, valor: Value) -> Value {
    let mut doc = fluxo();
    let no = doc["nodes"].as_array_mut().unwrap().iter_mut().find(|n| n["id"] == id).unwrap();
    *no = trocar(no.take(), campo, valor);
    doc
}

fn aceita(doc: Value) -> Fluxo {
    validar(&doc).unwrap_or_else(|e| panic!("{e}"))
}

#[track_caller]
fn recusa(doc: Value, codigo: &str) -> String {
    let e = validar(&doc).err().unwrap_or_else(|| panic!("passou: {doc}"));
    assert_eq!(e.codigo, codigo, "{}", e.detalhe);
    e.detalhe
}

#[test]
fn pior_caso() {
    // clone + install + if + (laço 1 + 2 × e2e com 2 repetições) + summary + done
    assert_eq!(aceita(fluxo()).pior_caso, 1 + 1 + 1 + (1 + 2 * 3) + 1 + 1);
    recusa(com("limits", json!({ "max_steps": 10 })), "pior_caso_alto");
}

#[test]
fn hash_so_muda_com_o_que_o_fluxo_faz() {
    let sha = aceita(fluxo()).sha256;
    assert_eq!(sha, HASH_DO_FLUXO, "aprovações já dadas valem por este hash");
    assert_eq!(aceita(com("layout", json!({ "clone": [9, 9] }))).sha256, sha);
    assert!(aceita(fluxo()).doc.get("layout").is_none());
    assert_ne!(aceita(com_no("install_ok", "if", json!("install.exit_code != 0"))).sha256, sha);
}

const HASH_DO_FLUXO: &str = "5a5c843d960decd51d52ad861dd38358872d9eb7362753de76a96f9a9653a540";

#[test]
fn chaves_do_formato_sao_em_ingles() {
    recusa(com("passos", json!([])), "chave_desconhecida");
    let mut doc = fluxo();
    doc["nodes"][1] = json!({ "id": "install", "rodar": ["npm", "ci"], "next": "install_ok" });
    assert!(recusa(doc, "tipo_no_invalido").contains("`run`"), "a recusa diz qual é a chave certa");
}

#[test]
fn grafo_sempre_chega_ao_fim() {
    recusa(com_no("summary", "next", json!("install")), "ciclo_sem_laco");
    recusa(com_no("summary", "next", json!("nao_existe")), "destino_inexistente");
    let mut solto = fluxo();
    solto["nodes"].as_array_mut().unwrap().push(json!({ "id": "solto", "end": true }));
    recusa(solto, "no_inalcancavel");
    let mut sem_fim = fluxo();
    sem_fim["nodes"][6] = json!({ "id": "failed", "run": ["npm", "run", "report"] }); // alcançável, mas sem `next`
    recusa(sem_fim, "caminho_sem_fim");
}

#[test]
fn laco_tem_teto() {
    recusa(com_no("per_browser", "for_each", json!({ "item": "browser", "in": "params.browsers" })), "numero_invalido");
    // A lista pode ter 2 itens e o laço só daria 1 volta.
    recusa(com_no("per_browser", "for_each", json!({ "item": "browser", "in": "params.browsers", "max": 1 })), "for_each_invalido");
}

#[test]
fn condicao_e_uma_linguagem_fechada() {
    for ruim in ["__import__('os')", "install.exit_code == 0; rm", "`ls`", "install.exit_code = 0"] {
        recusa(com_no("install_ok", "if", json!(ruim)), "condicao_invalida");
    }
    for solta in ["nada.exit_code == 0", "params.inexistente == 1"] {
        recusa(com_no("install_ok", "if", json!(solta)), "referencia_inexistente");
    }
}

#[test]
fn condicao_avaliada() {
    let c = Condicao::analisar(&json!(r#"(a.x >= 2 and not b.ok) or c.v in ["p", "q"]"#)).unwrap();
    let vale = |x: i64, ok: bool, v: &str| {
        c.vale(&Contexto::from([("a.x".into(), json!(x)), ("b.ok".into(), json!(ok)), ("c.v".into(), json!(v))])).unwrap()
    };
    assert!(vale(3, false, "z") && vale(0, true, "q") && !vale(0, true, "z"));
    let mistura = Condicao::analisar(&json!(r#"a.x < "1""#)).unwrap();
    assert!(mistura.vale(&Contexto::from([("a.x".into(), json!(0))])).is_err(), "número e texto não se comparam");
}

#[test]
fn campos_dos_passos() {
    recusa(com_no("install", "run", json!(["npm", "{segredo}"])), "molde_inexistente");
    recusa(com_no("install", "run", json!("npm ci")), "args_invalidos"); // sem shell: sempre lista
    recusa(com("version", json!(1.5)), "tipo_invalido");
    recusa(com("environment", json!({})), "ambiente_invalido");
}

#[test]
fn forma_curta_com_steps() {
    let doc = json!({ "name": "lint", "version": 1, "environment": { "image": "node:22" },
                      "steps": [{ "run": ["npm", "ci"] }, { "run": ["npm", "run", "lint"] }] });
    assert_eq!(aceita(doc).pior_caso, 3);
}

#[test]
fn passo_de_outro_agente_diz_a_versao_exata_e_o_prazo() {
    let com_passo = |campo: &str, valor: Value| {
        let passo = json!({ "agent": "claude-jose", "workflow": "review-ux", "version": 3, "expect_sha256": "a".repeat(64),
                            "params": { "pr": "{pr}" }, "timeout": "30m" });
        let mut doc = com_no("summary", "agent", Value::Null);
        doc["nodes"][5]["agent_step"] = if campo.is_empty() { passo } else { trocar(passo, campo, valor) };
        doc
    };
    aceita(com_passo("", Value::Null));
    recusa(com_passo("timeout", Value::Null), "agent_step_invalido");
    recusa(com_passo("expect_sha256", json!("curto")), "agent_step_invalido");
}

#[test]
fn cadeia_entre_agentes_sem_volta_e_curta() {
    let vale = |cadeia: Value, eu: &str| validar_cadeia(&cadeia, eu).map_err(|e| e.codigo.into_owned());
    assert!(vale(json!(["a:x@1"]), "b:y@1").is_ok());
    assert_eq!(vale(json!(["a:x@1", "b:y@1"]), "a:x@1").unwrap_err(), "cadeia_ciclo");
    assert_eq!(vale(json!(["a:x@1", "b:y@1", "c:z@1"]), "d:w@1").unwrap_err(), "cadeia_longa");
}

#[test]
fn parametros_do_pedido() {
    let f = aceita(fluxo());
    let repos = ["joao/landing".to_owned()];
    let pedido = |repo: &str, pr: Value, navegador: &str| json!({ "repo": repo, "pr": pr, "browsers": [navegador] });
    let ok = validar_parametros(&f, &pedido("joao/landing", json!(12), "firefox"), Some(&repos)).unwrap();
    assert_eq!(ok["pr"], 12);
    let mut a_mais = pedido("joao/landing", json!(12), "firefox");
    a_mais["extra"] = json!(1);
    for ruim in [
        pedido("joao/landing; rm -rf ~", json!(12), "firefox"),
        pedido("joao/landing", json!("12"), "firefox"),
        pedido("joao/landing", json!(0), "firefox"),
        pedido("joao/landing", json!(12), "../etc"),
        a_mais,
    ] {
        assert!(validar_parametros(&f, &ruim, Some(&repos)).is_err(), "{ruim}");
    }
}

/// Planeja a tarefa e revisa o PR, só lendo.
fn de_codigo() -> Value {
    let veredito = json!({ "verdict": { "type": "choice", "from": ["ok", "fix"] } });
    json!({
        "name": "revisar-codigo", "version": 1, "environment": { "image": "alpine:3" },
        "params": { "repo": { "type": "choice", "from": "approved_repos" }, "pr": { "type": "integer", "min": 1 } },
        "nodes": [
            { "id": "pasta", "worktree": "{repo}", "ref": "pull/{pr}/head", "next": "testes" },
            { "id": "testes", "run": ["true"], "outputs": { "exit_code": "integer" }, "next": "plano" },
            { "id": "plano", "code_agent": { "profile": "planner", "access": "read", "prompt": "Planeje.", "context": ["task"] },
              "next": "revisao" },
            { "id": "revisao", "outputs": veredito, "retry": { "times": 1 }, "timeout": "30m", "next": "fim", "code_agent": {
                "profile": "reviewer", "access": "read", "prompt": "Revise o PR {pr}.", "context": ["diff", "plano", "testes"] } },
            { "id": "fim", "end": true },
        ],
    })
}

/// O fluxo de código com um campo do `code_agent` do nó `revisao` trocado.
fn com_agente(campo: &str, valor: Value) -> Value {
    let mut doc = de_codigo();
    doc["nodes"][3]["code_agent"] = trocar(doc["nodes"][3]["code_agent"].take(), campo, valor);
    doc
}

#[test]
fn agente_de_codigo_usa_o_perfil_do_dono() {
    let f = aceita(de_codigo());
    assert_eq!((f.perfis().into_iter().collect::<Vec<_>>(), f.le_a_tarefa(), f.pior_caso), (vec!["planner", "reviewer"], true, 6));
    assert!(!aceita(fluxo()).le_a_tarefa() && aceita(fluxo()).perfis().is_empty());
    for acesso in [json!("admin"), json!(true), Value::Null] {
        recusa(com_agente("access", acesso), "acesso_invalido");
    }
    assert!(!f.escreve() && aceita(com_agente("access", json!("write"))).escreve());
    recusa(com_agente("model", json!("opus")), "chave_desconhecida"); // o modelo é do dono, não do fluxo
    recusa(com_agente("profile", json!("../x")), "perfil_invalido");
    recusa(com_agente("prompt", json!("Revise {segredo}.")), "molde_inexistente");
    recusa(com_agente("prompt", Value::Null), "texto_invalido");
}

#[test]
fn contexto_do_agente_de_codigo_e_uma_lista_fechada() {
    aceita(com_agente("context", Value::Null));
    for ruim in [json!(["nada"]), json!(["pasta"]), json!(["diff", "diff"]), json!([1]), json!("diff")] {
        recusa(com_agente("context", ruim), "contexto_invalido");
    }
    // Um nó chamado `diff` só atrapalha quem cita `diff` no contexto.
    let mut ambiguo = com_agente("context", json!(["diff"]));
    ambiguo["nodes"][1]["id"] = json!("diff");
    ambiguo["nodes"][0]["next"] = json!("diff");
    recusa(ambiguo.clone(), "contexto_invalido");
    ambiguo["nodes"][3]["code_agent"]["context"] = json!([]);
    aceita(ambiguo);
    let mut sem_pasta = de_codigo();
    sem_pasta["nodes"][0] = json!({ "id": "pasta", "clone": "{repo}", "next": "testes" });
    recusa(sem_pasta, "worktree_faltando");
}

#[test]
fn so_sobe_branch_quem_edita() {
    let com_push = |acesso: &str, no: Value| {
        let mut doc = com_agente("access", json!(acesso));
        doc["nodes"][2]["code_agent"]["context"] = json!([]);
        doc["nodes"][3]["next"] = json!("sobe");
        doc["nodes"].as_array_mut().unwrap().push(trocar(trocar(no, "id", json!("sobe")), "next", json!("fim")));
        doc
    };
    let push = |mensagem: &str| json!({ "push_branch": { "message": mensagem } });
    let f = aceita(com_push("write", push("{task_title} (PR {pr})")));
    assert!(f.sobe_branch() && f.le_a_tarefa(), "o título vem da tarefa");
    assert!(!aceita(com_push("write", push("Ajuste"))).le_a_tarefa());
    recusa(com_push("read", push("Ajuste")), "nada_para_subir");
    recusa(com_push("write", push("{branch}")), "molde_inexistente");
    // A branch, a força e o resto não são do fluxo.
    recusa(com_push("write", json!({ "push_branch": { "message": "a", "branch": "main" } })), "chave_desconhecida");
    recusa(com_push("write", json!({ "push_branch": "a" })), "formato_invalido");
    // Fora da mensagem do commit, o título da tarefa não existe: não vira argumento de comando.
    recusa(com_no("install", "run", json!(["echo", "{task_title}"])), "molde_inexistente");
    let mut reservado = com_push("write", push("a"));
    reservado["params"]["task_title"] = json!({ "type": "boolean" });
    recusa(reservado, "params_invalidos");
}

#[test]
fn exemplo_da_documentacao_e_valido() {
    let f = aceita(relay_fluxos::ler_fluxo(include_str!("../../docs/exemplos/implementar-tarefa.json")).unwrap());
    let perfis: Vec<&str> = f.perfis().into_iter().collect();
    assert_eq!(perfis, ["implementer", "planner", "reviewer-architecture", "reviewer-functional"]);
    assert!(f.escreve() && f.sobe_branch() && f.le_a_tarefa());
}
