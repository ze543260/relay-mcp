//! Kanban: campos da tarefa, filtros, checklist, etiquetas, atividade e sprints.

use serde_json::{json, Value};

use crate::base::{achar, campo, id, Relay, MESTRE};

fn tarefa(r: &Relay, extra: Value) -> Value {
    let mut corpo = json!({ "sala": "geral", "de": "ana", "titulo": "Fazer o login" });
    corpo.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    r.post(MESTRE, "/tarefas", corpo).ok(201)
}

fn rota(t: &Value) -> String {
    format!("/tarefas/{}", id(t))
}

fn ordenados(mut v: Vec<Value>) -> Value {
    v.sort_by_key(|i| i.to_string());
    v.into()
}

#[test]
fn cria_com_todos_os_campos() {
    let r = Relay::novo();
    let t = tarefa(&r, json!({ "prioridade": "alta", "estimativa": 3, "prazo": "2026-11-05", "etiquetas": ["front", "Front", "bug"],
                               "descricao": "## Passos\n- [ ] tela" }));
    assert_eq!((&t["prioridade"], &t["estimativa"]), (&json!("alta"), &json!(3)));
    assert!(t["prazo"].as_str().unwrap().starts_with("2026-11-05"));
    assert_eq!(ordenados(campo(&t["etiquetas"], "nome")), json!(["bug", "front"]), "sem repetir por caixa");
    assert_eq!(t["checklist"], json!({ "feitos": 0, "total": 0 }));
    assert_eq!(t["atividade"].as_array().unwrap().last().unwrap()["campo"], "criada");
}

#[test]
fn campos_invalidos() {
    let r = Relay::novo();
    let t = tarefa(&r, json!({}));
    for (campo, valor, codigo) in [
        ("prioridade", json!("altissima"), "prioridade_invalida"),
        ("estimativa", json!(4), "estimativa_invalida"),
        ("prazo", json!("amanhã"), "prazo_invalido"),
        ("titulo", json!(""), "titulo_invalido"),
        ("ordem", json!("1"), "ordem_invalida"),
        ("descricao", json!("x".repeat(20_001)), "descricao_invalida"),
        ("etiquetas", json!(vec!["x"; 11]), "etiquetas_invalidas"),
    ] {
        r.patch(MESTRE, &rota(&t), json!({ "de": "ana", campo: valor })).erro(400, codigo);
    }
    r.patch(MESTRE, "/tarefas/999999", json!({ "de": "ana", "titulo": "x" })).erro(404, "tarefa_inexistente");
}

#[test]
fn atividade_so_do_que_mudou() {
    let r = Relay::novo();
    let t = tarefa(&r, json!({}));
    r.patch(MESTRE, &rota(&t), json!({ "de": "bia", "prioridade": "urgente", "status": "a_fazer" })).ok(200);
    let depois = r.patch(MESTRE, &rota(&t), json!({ "de": "bia", "prioridade": "urgente" })).ok(200);
    let campos = campo(&depois["atividade"], "campo");
    assert_eq!(campos.iter().filter(|c| **c == "prioridade").count(), 1);
    assert!(!campos.contains(&json!("status")));
    let mudanca = achar(&depois["atividade"], "campo", "prioridade");
    assert_eq!((&mudanca["de"], &mudanca["antes"], &mudanca["depois"]), (&json!("bia"), &json!("nenhuma"), &json!("urgente")));
}

#[test]
fn filtros_e_ordem_da_fila() {
    let r = Relay::novo();
    let baixa = tarefa(&r, json!({ "titulo": "baixa", "prioridade": "baixa" }));
    let urgente = tarefa(&r, json!({ "titulo": "urgente", "prioridade": "urgente", "etiquetas": ["back"] }));
    let manual = tarefa(&r, json!({ "titulo": "manual", "prioridade": "nenhuma", "ordem": 1 }));
    let ids = |filtro: &str| campo(&r.get(MESTRE, &format!("/tarefas?sala=geral{filtro}")).ok(200), "id");
    assert_eq!(ids(""), [manual["id"].clone(), urgente["id"].clone(), baixa["id"].clone()], "a posta à mão vem antes da prioridade");
    assert_eq!(ids("&etiqueta=BACK"), [urgente["id"].clone()]);
    assert_eq!(ids("&q=urg"), [urgente["id"].clone()]);
    assert!(ids("&q=%25").is_empty(), "% é literal, não curinga");
    r.get(MESTRE, "/tarefas?sala=geral&prioridade=x").erro(400, "prioridade_invalido");
}

#[test]
fn checklist() {
    let r = Relay::novo();
    let t = tarefa(&r, json!({}));
    let itens = format!("{}/checklist", rota(&t));
    let por = |texto: &str| r.post(MESTRE, &itens, json!({ "de": "ana", "texto": texto })).ok(201);
    por("tela de login");
    let item = |t: &Value, i: usize| format!("{itens}/{}", id(&t["itens"][i]));
    let t2 = por("testes");
    let feito = r.patch(MESTRE, &item(&t2, 0), json!({ "de": "ana", "feito": true })).ok(200);
    assert_eq!(feito["checklist"], json!({ "feitos": 1, "total": 2 }));
    assert_eq!(r.get(MESTRE, "/tarefas?sala=geral").ok(200)[0]["checklist"], json!({ "feitos": 1, "total": 2 }));
    let resto = r.pedir(MESTRE, "DELETE", &item(&t2, 0), Some(json!({ "de": "ana" }))).ok(200);
    assert_eq!(resto["checklist"], json!({ "feitos": 0, "total": 1 }));
    // O item é desta tarefa; por outra, não existe.
    let outra = tarefa(&r, json!({}));
    let errado = format!("{}/checklist/{}", rota(&outra), id(&resto["itens"][0]));
    r.patch(MESTRE, &errado, json!({ "de": "ana", "feito": true })).erro(404, "item_inexistente");
}

#[test]
fn checklist_tem_teto() {
    let r = Relay::novo();
    let itens = format!("{}/checklist", rota(&tarefa(&r, json!({}))));
    let por = || r.post(MESTRE, &itens, json!({ "de": "ana", "texto": "mais um" }));
    for _ in 0..50 {
        por().ok(201);
    }
    por().erro(409, "checklist_cheio");
}

#[test]
fn etiquetas_da_sala() {
    let r = Relay::novo();
    let a = tarefa(&r, json!({ "etiquetas": ["front"] }));
    tarefa(&r, json!({ "etiquetas": ["front", "infra"] }));
    let todas = || r.get(MESTRE, "/etiquetas?sala=geral").ok(200);
    let (front, infra) = (achar(&todas(), "nome", "front"), achar(&todas(), "nome", "infra"));
    assert_eq!((&front["tarefas"], &infra["tarefas"]), (&json!(2), &json!(1)));
    let rota_de = |e: &Value| format!("/etiquetas/{}", id(e));
    r.patch(MESTRE, &rota_de(&front), json!({ "cor": 9 })).erro(400, "etiqueta_invalida");
    r.patch(MESTRE, &rota_de(&front), json!({ "nome": "INFRA" })).erro(409, "etiqueta_em_uso");
    assert_eq!(r.apagar(MESTRE, &rota_de(&infra)).status, 204);
    assert_eq!(campo(&todas(), "nome"), ["front"]);
    assert_eq!(campo(&r.get(MESTRE, &rota(&a)).ok(200)["etiquetas"], "nome"), ["front"]);
}

#[test]
fn apagar_leva_tudo_junto() {
    let r = Relay::novo();
    let t = tarefa(&r, json!({ "etiquetas": ["x"] }));
    r.post(MESTRE, &format!("{}/checklist", rota(&t)), json!({ "de": "ana", "texto": "a" })).ok(201);
    assert_eq!(r.apagar(MESTRE, &rota(&t)).status, 204);
    r.get(MESTRE, &rota(&t)).erro(404, "tarefa_inexistente");
    for tabela in ["checklist", "tarefa_etiqueta", "atividade"] {
        let sobrou: i64 = r.banco().query_row(&format!("SELECT COUNT(*) FROM {tabela}"), [], |l| l.get(0)).unwrap();
        assert_eq!(sobrou, 0, "{tabela}");
    }
}

#[test]
fn uma_sprint_ativa_por_sala() {
    let r = Relay::novo();
    let abrir = |nome: &str| id(&r.post(MESTRE, "/sprints", json!({ "sala": "geral", "de": "ana", "nome": nome, "objetivo": "login no ar" })).ok(201));
    let primeira = abrir("Sprint 1");
    let t = tarefa(&r, json!({ "sprint_id": primeira }));
    r.patch(MESTRE, &rota(&t), json!({ "de": "ana", "status": "feito" })).ok(200);
    tarefa(&r, json!({ "sprint_id": primeira }));
    let segunda = abrir("Sprint 2");
    let sprints = r.get(MESTRE, "/sprints?sala=geral").ok(200);
    let (velha, nova) = (achar(&sprints, "id", primeira), achar(&sprints, "id", segunda));
    assert_eq!((&velha["ativa"], &velha["total"], &velha["feitas"]), (&json!(false), &json!(2), &json!(1)));
    assert_eq!((&nova["ativa"], &nova["objetivo"]), (&json!(true), &json!("login no ar")));
    assert_eq!(r.patch(MESTRE, &format!("/sprints/{segunda}"), json!({ "nome": "Outra", "ativa": false })).status, 204);
    assert_eq!(achar(&r.get(MESTRE, "/sprints?sala=geral").ok(200), "id", segunda)["nome"], "Outra");
    r.patch(MESTRE, "/sprints/999", json!({ "nome": "x" })).erro(404, "sprint_inexistente");
}
