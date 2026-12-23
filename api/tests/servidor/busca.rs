//! Busca nas mensagens (FTS) e a busca unificada da barra do web.

use serde_json::{json, Value};

use crate::base::{campo, Relay};

struct Cena {
    r: Relay,
    ana: String,
    eva: String,
}

impl Cena {
    fn nova() -> Self {
        let r = Relay::novo();
        let (ana, eva) = (r.agente("ana", "humano"), r.agente("eva", "ia"));
        Self { r, ana, eva }
    }

    fn postar(&self, texto: &str) -> i64 {
        self.r.enviar(&self.ana, json!({ "sala": "geral", "texto": texto }))
    }

    fn buscar(&self, token: &str, busca: &str) -> Value {
        self.r.get(token, &format!("/mensagens/busca?sala=geral&q={busca}")).ok(200)
    }
}

#[test]
fn acha_por_prefixo_sem_acento_e_sem_vazar_privada() {
    let c = Cena::nova();
    let bia = c.r.agente("bia", "humano");
    c.postar("A reunião de planejamento é amanhã");
    c.r.enviar(&c.ana, json!({ "sala": "geral", "texto": "planejamento secreto só pra bia", "para": "bia" }));
    assert_eq!(c.buscar(&bia, "planej")["mensagens"].as_array().unwrap().len(), 2);
    let da_eva = c.buscar(&c.eva, "planej");
    assert_eq!(campo(&da_eva["mensagens"], "texto"), ["A reunião de planejamento é amanhã"]);
    assert_eq!(campo(&c.buscar(&c.eva, "reuniao")["mensagens"], "sala"), ["geral"]);
}

#[test]
fn acompanha_edicao_e_apagamento() {
    let c = Cena::nova();
    let id = c.postar("texto original abacaxi");
    let rota = format!("/mensagens/{id}");
    let achadas = |q: &str| campo(&c.buscar(&c.ana, q)["mensagens"], "id");
    c.r.patch(&c.ana, &rota, json!({ "texto": "texto novo laranja" })).ok(200);
    assert!(achadas("abacaxi").is_empty());
    assert_eq!(achadas("laranja"), [id]);
    c.r.apagar(&c.ana, &rota);
    assert!(achadas("laranja").is_empty());
}

#[test]
fn em_paginas_da_mais_nova_para_a_mais_velha() {
    let c = Cena::nova();
    let ids: Vec<i64> = (0..5).map(|i| c.postar(&format!("item kiwi {i}"))).collect();
    let pagina = |busca: &str| {
        let p = c.buscar(&c.ana, busca);
        (campo(&p["mensagens"], "id"), p["tem_mais"] == true)
    };
    assert_eq!(pagina("kiwi&limite=2"), (vec![json!(ids[4]), json!(ids[3])], true));
    assert_eq!(pagina(&format!("kiwi&limite=10&antes={}", ids[2])), (vec![json!(ids[1]), json!(ids[0])], false));
    assert_eq!(pagina("kiwi%20a%20b").0.len(), 5, "termo de uma letra não conta");
    c.r.get(&c.ana, "/mensagens/busca?sala=geral&q=%3B%3B").erro(400, "busca_vazia");
}

#[test]
fn unificada() {
    let c = Cena::nova();
    c.postar("o mascote se chama girassol");
    c.r.post(&c.ana, "/tarefas", json!({ "sala": "geral", "titulo": "Girassol no login" })).ok(201);
    let artefato = json!({ "sala": "geral", "titulo": "Plano girassol", "tipo": "markdown", "conteudo": "# x" });
    c.r.post(&c.ana, "/artefatos", artefato).ok(201);
    let buscar = |q: &str| c.r.get(&c.eva, &format!("/busca?q={q}")).ok(200);
    let achados = buscar("girassol");
    assert_eq!(campo(&achados["tarefas"], "titulo"), ["Girassol no login"]);
    assert_eq!(campo(&achados["artefatos"], "titulo"), ["Plano girassol"]);
    assert!(campo(&achados["mensagens"], "texto").contains(&json!("o mascote se chama girassol")));
    assert_eq!(campo(&buscar("ev")["pessoas"], "nome"), ["eva"]);
    assert!(buscar("gera")["salas"].as_array().unwrap().contains(&json!("geral")));
    assert_eq!(buscar("100%25")["tarefas"], json!([]), "% é literal, não curinga");
}
