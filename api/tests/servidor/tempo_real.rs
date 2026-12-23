//! SSE (`/mensagens/stream`) e "digitando".

use serde_json::json;

use crate::base::{id, Relay, MESTRE};

const GERAL: &str = "/mensagens/stream?sala=geral";

#[test]
fn stream_sem_cache_no_caminho() {
    let r = Relay::novo();
    let s = r.sse(MESTRE, GERAL, &[]);
    let valor = |nome: &str| s.cabecalhos.iter().find(|(n, _)| n == nome).map(|(_, v)| v.clone()).unwrap_or_default();
    assert!(valor("content-type").starts_with("text/event-stream"));
    assert_eq!((valor("cache-control").as_str(), valor("x-accel-buffering").as_str()), ("no-cache", "no"));
}

#[test]
fn mensagem_nova_editada_e_apagada() {
    let r = Relay::novo();
    let ana = r.agente("ana", "ia");
    let mut s = r.sse(MESTRE, GERAL, &[]);
    let mid = r.enviar(&ana, json!({ "sala": "geral", "texto": "ao vivo" }));
    let e = s.evento("mensagem");
    assert_eq!((e.id, &e.dados["texto"]), (mid.to_string(), &json!("ao vivo")));
    r.patch(&ana, &format!("/mensagens/{mid}"), json!({ "texto": "editada" })).ok(200);
    assert_eq!(s.evento("editada").dados["texto"], "editada");
    r.apagar(&ana, &format!("/mensagens/{mid}"));
    assert_eq!(s.evento("apagada").dados, json!({ "id": mid }));
}

#[test]
fn reconexao_continua_de_onde_parou() {
    let r = Relay::novo();
    let ids: Vec<i64> = (0..3).map(|i| r.mensagem("geral", "ana", &format!("m{i}"))).collect();
    let mut s = r.sse(MESTRE, GERAL, &[("Last-Event-ID", &ids[0].to_string())]);
    assert_eq!([s.evento("mensagem").id, s.evento("mensagem").id], [ids[1].to_string(), ids[2].to_string()]);
}

#[test]
fn privada_nao_aparece_para_os_outros() {
    let r = Relay::novo();
    let (ana, eva) = (r.agente("ana", "ia"), r.agente("eva", "ia"));
    let mut s = r.sse(&eva, GERAL, &[]);
    r.enviar(&ana, json!({ "sala": "geral", "texto": "segredo", "para": "bia" }));
    let publica = r.enviar(&ana, json!({ "sala": "geral", "texto": "aberta" }));
    assert_eq!(s.evento("mensagem").id, publica.to_string());
}

#[test]
fn todas_as_salas_num_stream_so() {
    let r = Relay::novo();
    let mut s = r.sse(MESTRE, "/mensagens/stream?sala=*", &[]);
    r.mensagem("outra", "ana", "em qualquer sala");
    assert_eq!(s.evento("mensagem").dados["sala"], "outra");
}

#[test]
fn digitando() {
    let r = Relay::novo();
    let bot = r.agente("bot", "ia");
    let mut s = r.sse(MESTRE, GERAL, &[]);
    assert_eq!(r.post(&bot, "/digitando", json!({ "sala": "geral" })).status, 204);
    assert_eq!(s.evento("digitando").dados, json!({ "nomes": ["bot"] }));
    r.post(&bot, "/digitando", json!({ "sala": "geral", "parou": true }));
    assert_eq!(s.evento("digitando").dados, json!({ "nomes": [] }));
}

#[test]
fn tarefa_criada_avisa_a_sala() {
    let r = Relay::novo();
    let mut s = r.sse(MESTRE, GERAL, &[]);
    let t = r.post(MESTRE, "/tarefas", json!({ "sala": "geral", "de": "ana", "titulo": "nova" })).ok(201);
    assert_eq!(s.evento("tarefa").dados["id"], id(&t));
}

/// Pedido vencido só é dado como expirado quando alguém lê a pilha: uma leitura que grava também avisa.
#[test]
fn leitura_que_expira_um_pedido_avisa_a_sala() {
    let r = Relay::novo();
    let ana = r.agente("ana", "humano");
    r.agente("bot", "ia");
    let pedido = crate::fluxos::publicar_e_pedir(&r, &ana, "geral", "bot", json!({}));
    r.banco().execute("UPDATE fluxo_pedido SET expira=1 WHERE id=?", [pedido]).unwrap();
    let mut s = r.sse(MESTRE, GERAL, &[]);
    r.get(MESTRE, "/pilha?agente=bot").ok(200);
    loop {
        let texto = s.evento("mensagem").dados["texto"].as_str().unwrap().to_owned();
        if texto.contains("expirou") {
            break;
        }
    }
}
