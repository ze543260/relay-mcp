//! Catálogo de fluxos e a vida de um pedido. As regras do documento são testadas no crate `relay-fluxos`.

use serde_json::{json, Value};

use crate::base::{campo, id, texto, Relay, MESTRE};

pub fn documento() -> Value {
    json!({
        "name": "test-pr", "version": 4, "environment": { "image": "node:22-bookworm" },
        "params": { "pr": { "type": "integer", "min": 1 } },
        "limits": { "max_steps": 40, "timeout": "20m" },
        "nodes": [
            { "id": "install", "run": ["npm", "ci"], "outputs": { "exit_code": "integer" }, "next": "install_ok" },
            { "id": "install_ok", "if": "install.exit_code == 0", "then": "summary", "else": "failed" },
            { "id": "summary", "agent": "Resuma os testes do PR {pr}.",
              "outputs": { "verdict": { "type": "choice", "from": ["approved", "changes", "blocked"] } }, "next": "done" },
            { "id": "failed", "fail": "npm ci failed" },
            { "id": "done", "end": true },
        ],
        "layout": { "install": [0, 0], "install_ok": [0, 120] },
    })
}

pub fn publicar(r: &Relay, token: &str, sala: &str) -> Value {
    r.post(token, "/fluxos", json!({ "sala": sala, "fluxo": documento() })).ok(201)
}

pub fn pedir(r: &Relay, token: &str, sala: &str, agente: &str, params: Value) -> i64 {
    id(&r.post(token, "/fluxos/pedidos", json!({ "sala": sala, "agente": agente, "nome": "test-pr", "versao": 4, "params": params })).ok(201))
}

pub fn publicar_e_pedir(r: &Relay, token: &str, sala: &str, agente: &str, params: Value) -> i64 {
    publicar(r, token, sala);
    pedir(r, token, sala, agente, params)
}

#[test]
fn publicar_e_baixar() {
    let r = Relay::novo();
    let ana = r.agente("ana", "humano");
    let publicado = publicar(&r, &ana, "geral");
    let publicar_de_novo = |doc: Value| r.post(&ana, "/fluxos", json!({ "sala": "geral", "fluxo": doc }));
    publicar_de_novo(documento()).ok(200);
    // O desenho não entra no hash: mexer nele não é outro fluxo.
    let mut arrumado = documento();
    arrumado["layout"] = json!({ "install": [9, 9] });
    assert_eq!(publicar_de_novo(arrumado).ok(200)["sha256"], publicado["sha256"]);
    let mut outro = documento();
    outro["nodes"][0]["run"] = json!(["npm", "i"]);
    publicar_de_novo(outro).erro(409, "versao_publicada");

    let baixado = r.get(MESTRE, "/fluxos/test-pr?sala=geral").ok(200);
    assert_eq!(baixado["sha256"], publicado["sha256"]);
    let conteudo: Value = serde_json::from_str(&texto(&baixado["conteudo"])).unwrap();
    assert_eq!((&conteudo["nodes"], conteudo.get("layout")), (&documento()["nodes"], None));
    assert!(baixado["layout"].is_object());
    assert_eq!(campo(&r.get(MESTRE, "/fluxos?sala=geral").ok(200), "nome"), ["test-pr"]);
    r.get(MESTRE, "/fluxos/nao-existe?sala=geral").erro(404, "fluxo_inexistente");
}

#[test]
fn documento_invalido_nao_entra() {
    let r = Relay::novo();
    let mut em_ciclo = documento();
    em_ciclo["nodes"][2]["next"] = json!("install");
    r.post(MESTRE, "/fluxos", json!({ "sala": "geral", "de": "ana", "fluxo": em_ciclo })).erro(422, "ciclo_sem_laco");
}

#[test]
fn vida_do_pedido() {
    let r = Relay::novo();
    let (ana, bot, eva) = (r.agente("ana", "humano"), r.agente("bot", "ia"), r.agente("eva", "ia"));
    publicar(&r, &ana, "geral");
    let corpo = json!({ "sala": "geral", "agente": "bot", "nome": "test-pr", "versao": 4, "params": { "pr": 1 } });
    let p = r.post(&ana, "/fluxos/pedidos", corpo).ok(201);
    assert_eq!((&p["estado"], &p["de"]), (&json!("pendente"), &json!("ana")));
    let rota = format!("/fluxos/pedidos/{}", id(&p));
    let mudar = |token: &str, corpo: Value| r.post(token, &format!("{rota}/estado"), corpo);
    mudar(&ana, json!({ "estado": "aceito" })).erro(403, "proibido"); // só o agente pedido aceita
    mudar(&bot, json!({ "estado": "concluido" })).erro(409, "pedido_decidido"); // antes de aceitar
    mudar(&bot, json!({ "estado": "voando" })).erro(400, "estado_invalido");
    mudar(&bot, json!({ "estado": "aceito" })).ok(200);
    let grande = json!({ "log": "x".repeat(17_000) });
    mudar(&bot, json!({ "estado": "concluido", "resultado": grande })).erro(413, "resultado_grande");
    let fim = mudar(&bot, json!({ "estado": "concluido", "resultado": { "outputs": { "verdict": "approved" } } })).ok(200);
    assert_eq!((&fim["estado"], &fim["resultado"]["outputs"]["verdict"]), (&json!("concluido"), &json!("approved")));
    assert_eq!(campo(&r.get(&bot, "/fluxos/pedidos?agente=bot").ok(200), "id"), [p["id"].clone()]);
    r.get(&eva, &rota).erro(404, "pedido_inexistente");
    assert_eq!(r.get(&eva, "/fluxos/pedidos").ok(200), json!([]));
}

#[test]
fn etapas_aparecem_na_tarefa() {
    let r = Relay::novo();
    let (ana, bot, eva) = (r.agente("ana", "humano"), r.agente("bot", "ia"), r.agente("eva", "ia"));
    let p = publicar_e_pedir(&r, &ana, "geral", "bot", json!({ "pr": 1 }));
    let etapa = |state: &str| json!({ "etapas": [{ "node": "plano", "label": "Planejar", "type": "code_agent", "state": state, "round": 2,
        "started_at": "2026-12-24T10:00:00Z", "duration_s": 3.5, "note": "verdict: ok", "extra": "fora" }] });
    let contar = |token: &str, corpo: Value| r.post(token, &format!("/fluxos/pedidos/{p}/etapas"), corpo);
    contar(&bot, etapa("rodando")).erro(409, "pedido_decidido"); // ainda não aceitou
    r.post(&bot, &format!("/fluxos/pedidos/{p}/estado"), json!({ "estado": "aceito" })).ok(200);
    contar(&ana, etapa("ok")).erro(403, "proibido");
    contar(&eva, etapa("ok")).erro(404, "pedido_inexistente");
    contar(&bot, etapa("voando")).erro(400, "etapas_invalidas");
    contar(&bot, json!({ "etapas": "x" })).erro(400, "etapas_invalidas");
    let mut vaza = etapa("ok");
    vaza["etapas"][0]["note"] = json!(format!("ghp_{}", "a1B2".repeat(9)));
    contar(&bot, vaza).erro(422, "credencial_detectada");
    contar(&bot, etapa("rodando")).ok(200);
    contar(&bot, etapa("ok")).ok(200);

    // Quem lê a sala acompanha pela tarefa, mesmo sem ver o pedido.
    let pedido = r.get(&ana, &format!("/fluxos/pedidos/{p}")).ok(200);
    let fluxo = r.get(&eva, &format!("/tarefas/{}", pedido["tarefa_id"])).ok(200)["fluxo"].clone();
    assert_eq!((&fluxo["pedido"], &fluxo["estado"], &fluxo["etapas"]), (&json!(p), &json!("aceito"), &pedido["etapas"]));
    let mut esperado = etapa("ok")["etapas"][0].clone();
    esperado.as_object_mut().unwrap().remove("extra");
    assert_eq!(fluxo["etapas"], json!([esperado]));

    let solta = id(&r.post(&ana, "/tarefas", json!({ "sala": "geral", "titulo": "sem fluxo" })).ok(201));
    assert_eq!(r.get(&ana, &format!("/tarefas/{solta}")).ok(200)["fluxo"], Value::Null);
}

#[test]
fn pedido_recusado_na_entrada() {
    let r = Relay::novo();
    let ana = r.agente("ana", "humano");
    r.agente("bot", "ia");
    publicar(&r, &ana, "geral");
    for (extra, status, codigo) in [
        (json!({ "versao": 9 }), 404, "fluxo_inexistente"),
        (json!({ "expect_sha256": "c".repeat(64) }), 409, "hash_diferente"),
        (json!({ "chain": ["a:x@1", "b:y@1", "c:z@1"] }), 422, "cadeia_longa"),
        (json!({ "chain": ["bot:test-pr@4"] }), 422, "cadeia_ciclo"),
        (json!({ "prioridade": "agora" }), 400, "prioridade_invalida"),
    ] {
        let mut corpo = json!({ "sala": "geral", "agente": "bot", "nome": "test-pr", "versao": 4 });
        corpo.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        r.post(&ana, "/fluxos/pedidos", corpo).erro(status, codigo);
    }
}
