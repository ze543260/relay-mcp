//! A fila de cada agente: ordem, quem pode mexer, pegar a próxima e os pedidos de fluxo que entram nela.

use serde_json::{json, Value};

use crate::base::{campo, id, Relay, Resposta, MESTRE};
use crate::fluxos::{pedir, publicar};

fn tarefa(r: &Relay, sala: &str, titulo: &str, responsavel: &str, extra: Value) -> i64 {
    let mut corpo = json!({ "sala": sala, "de": "lume", "titulo": titulo, "responsavel": responsavel });
    corpo.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    id(&r.post(MESTRE, "/tarefas", corpo).ok(201))
}

fn pilha(r: &Relay, agente: &str) -> Value {
    r.get(MESTRE, &format!("/pilha?agente={agente}")).ok(200)["itens"].clone()
}

fn titulos(r: &Relay, agente: &str) -> Vec<Value> {
    campo(&pilha(r, agente), "titulo")
}

fn mover(r: &Relay, token: &str, tarefa: i64, para: Value) -> Resposta {
    let mut corpo = json!({ "tarefa": tarefa });
    corpo.as_object_mut().unwrap().extend(para.as_object().unwrap().clone());
    r.post(token, "/pilha/mover", corpo)
}

#[test]
fn junta_as_salas_por_prioridade_e_depois_idade() {
    let r = Relay::novo();
    tarefa(&r, "um", "A", "bot", json!({}));
    tarefa(&r, "dois", "B", "bot", json!({ "prioridade": "urgente" }));
    tarefa(&r, "um", "C", "bot", json!({}));
    tarefa(&r, "um", "de outro", "bia", json!({}));
    let feita = tarefa(&r, "um", "feita", "bot", json!({}));
    r.patch(MESTRE, &format!("/tarefas/{feita}"), json!({ "status": "feito", "de": "lume" })).ok(200);
    assert_eq!(titulos(&r, "bot"), ["B", "A", "C"]);
    assert_eq!(campo(&pilha(&r, "bot"), "posicao"), [1, 2, 3]);
    assert_eq!(campo(&r.get(MESTRE, "/pilha?agente=bot&sala=um").ok(200)["itens"], "titulo"), ["A", "C"]);
}

#[test]
fn mudar_de_lugar() {
    let r = Relay::novo();
    let [a, b, c] = ["a", "b", "c"].map(|t| tarefa(&r, "geral", t, "bot", json!({})));
    let ordem = |quem: i64, para: Value| campo(&mover(&r, MESTRE, quem, para).ok(200)["itens"], "titulo");
    assert_eq!(ordem(c, json!({ "topo": true })), ["c", "a", "b"]);
    assert_eq!(ordem(c, json!({ "depois_de": a })), ["a", "c", "b"]);
    assert_eq!(ordem(a, json!({ "fundo": true })), ["c", "b", "a"]);
    assert_eq!(ordem(a, json!({ "antes_de": c })), ["a", "c", "b"]);
    mover(&r, MESTRE, b, json!({ "antes_de": 999_999 })).erro(400, "referencia_invalida");
    mover(&r, MESTRE, b, json!({})).erro(400, "posicao_invalida");
    mover(&r, MESTRE, 999_999, json!({ "topo": true })).erro(404, "tarefa_inexistente");
    tarefa(&r, "geral", "já no topo", "bot", json!({ "topo": true }));
    assert_eq!(titulos(&r, "bot")[0], "já no topo");
}

#[test]
fn quem_pode_mexer() {
    let r = Relay::novo();
    let (bot, outra, gente) = (r.agente("bot", "ia"), r.agente("outra", "ia"), r.agente("bia", "humano"));
    let t = tarefa(&r, "geral", "minha", "bot", json!({}));
    mover(&r, &outra, t, json!({ "topo": true })).erro(403, "proibido");
    mover(&r, &bot, t, json!({ "topo": true })).ok(200);
    mover(&r, &gente, t, json!({ "fundo": true })).ok(200);
    r.post(&outra, "/pilha/proxima", json!({ "agente": "bot" })).erro(403, "proibido");
}

#[test]
fn proxima_uma_de_cada_vez() {
    let r = Relay::novo();
    let bot = r.agente("bot", "ia");
    let proxima = || r.post(&bot, "/pilha/proxima", json!({})).ok(200);
    assert_eq!(proxima(), json!({ "tarefa": null, "ja_fazendo": false }));
    let primeira = tarefa(&r, "geral", "primeira", "bot", json!({}));
    tarefa(&r, "geral", "segunda", "bot", json!({}));
    let pega = proxima();
    assert_eq!((&pega["tarefa"]["id"], &pega["tarefa"]["status"], &pega["ja_fazendo"]), (&json!(primeira), &json!("fazendo"), &json!(false)));
    let de_novo = proxima();
    assert_eq!((&de_novo["tarefa"]["id"], &de_novo["ja_fazendo"]), (&json!(primeira), &json!(true)));
}

#[test]
fn responsavel_novo_recebe_no_fim() {
    let r = Relay::novo();
    tarefa(&r, "geral", "x", "novo", json!({}));
    let t = tarefa(&r, "geral", "y", "velho", json!({ "topo": true }));
    r.patch(MESTRE, &format!("/tarefas/{t}"), json!({ "responsavel": "novo", "de": "lume" })).ok(200);
    assert_eq!(titulos(&r, "novo"), ["x", "y"]);
    assert!(titulos(&r, "velho").is_empty());
}

// ---------- pedidos de fluxo na fila ----------

struct Fila {
    r: Relay,
    ana: String,
    bot: String,
}

impl Fila {
    fn nova() -> Self {
        let r = Relay::novo();
        let (ana, bot) = (r.agente("ana", "humano"), r.agente("bot", "ia"));
        publicar(&r, &ana, "geral");
        Self { r, ana, bot }
    }

    fn pedir(&self) -> i64 {
        pedir(&self.r, &self.ana, "geral", "bot", json!({ "pr": 7 }))
    }

    fn mudar(&self, token: &str, pedido: i64, corpo: Value) {
        self.r.post(token, &format!("/fluxos/pedidos/{pedido}/estado"), corpo).ok(200);
    }

    fn item(&self, pedido: i64) -> Option<Value> {
        pilha(&self.r, "bot").as_array().unwrap().iter().find(|i| i["pedido"]["id"] == pedido).cloned()
    }
}

#[test]
fn pedido_vira_tarefa_e_segue_o_estado() {
    let f = Fila::nova();
    let corpo = json!({ "sala": "geral", "agente": "bot", "nome": "test-pr", "versao": 4, "params": { "pr": 7 }, "prioridade": "alta" });
    let p = id(&f.r.post(&f.ana, "/fluxos/pedidos", corpo).ok(201));
    let item = f.item(p).unwrap();
    assert_eq!((&item["status"], &item["prioridade"], &item["sala"]), (&json!("a_fazer"), &json!("alta"), &json!("geral")));
    assert!(item["titulo"].as_str().unwrap().contains("test-pr@4"));
    assert_eq!(item["pedido"]["estado"], "pendente");
    f.mudar(&f.bot, p, json!({ "estado": "aceito" }));
    assert_eq!(f.item(p).unwrap()["status"], "fazendo");
    f.mudar(&f.bot, p, json!({ "estado": "falhou", "motivo": "npm ci" }));
    assert_eq!(f.item(p).unwrap()["status"], "revisao");
    let completa = f.r.get(MESTRE, &format!("/tarefas/{}", id(&item))).ok(200);
    let anotado = completa["atividade"].as_array().unwrap().iter().any(|a| a["campo"] == "pedido" && a["depois"].to_string().contains("falhou: npm ci"));
    assert!(anotado, "{completa}");
}

#[test]
fn concluido_e_cancelado_saem_da_fila() {
    let f = Fila::nova();
    let (feito, desistido) = (f.pedir(), f.pedir());
    f.mudar(&f.bot, feito, json!({ "estado": "aceito" }));
    f.mudar(&f.bot, feito, json!({ "estado": "concluido" }));
    f.mudar(&f.ana, desistido, json!({ "estado": "cancelado" }));
    assert!(f.item(feito).is_none() && f.item(desistido).is_none());
}

#[test]
fn executor_atende_na_ordem_da_fila() {
    let f = Fila::nova();
    let (primeiro, segundo) = (f.pedir(), f.pedir());
    mover(&f.r, &f.bot, id(&f.item(segundo).unwrap()), json!({ "topo": true })).ok(200);
    let ids = |extra: &str| campo(&f.r.get(&f.bot, &format!("/fluxos/pedidos?agente=bot&estado=pendente{extra}")).ok(200), "id");
    assert_eq!(ids(""), [primeiro, segundo]);
    assert_eq!(ids("&ordem=pilha"), [segundo, primeiro]);
}

#[test]
fn proxima_deixa_o_pedido_para_o_executor() {
    let f = Fila::nova();
    f.pedir();
    assert_eq!(f.r.post(&f.bot, "/pilha/proxima", json!({})).ok(200)["tarefa"], Value::Null);
}

#[test]
fn tarefa_que_ja_existe_roda_por_fluxo() {
    let f = Fila::nova();
    let t = tarefa(&f.r, "geral", "Rodar a suíte do PR 7", "bia", json!({}));
    let rodar = || f.r.post(&f.ana, &format!("/tarefas/{t}/fluxo"), json!({ "agente": "bot", "nome": "test-pr", "versao": 4, "params": { "pr": 7 } }));
    let pedido = rodar().ok(201);
    let p = id(&pedido);
    // É por aqui que o executor acha o texto da tarefa.
    assert_eq!(pedido["tarefa_id"], t);
    assert_eq!(f.r.get(&f.bot, "/fluxos/pedidos?agente=bot&ordem=pilha").ok(200)[0]["tarefa_id"], t);
    let item = f.item(p).unwrap();
    assert_eq!((&item["id"], &item["titulo"], &item["responsavel"]), (&json!(t), &json!("Rodar a suíte do PR 7"), &json!("bot")));
    rodar().erro(409, "tarefa_com_pedido");
}

#[test]
fn pedido_vencido_expira_ao_ler() {
    let f = Fila::nova();
    let p = f.pedir();
    f.r.banco().execute("UPDATE fluxo_pedido SET expira=1 WHERE id=?", [p]).unwrap();
    assert!(f.item(p).is_none());
    assert_eq!(f.r.get(&f.ana, &format!("/fluxos/pedidos/{p}")).ok(200)["estado"], "expirado");
    let avisou = f.r.ler(MESTRE, "geral").iter().any(|m| {
        let texto = m["texto"].as_str().unwrap();
        texto.contains(&format!("[[pedido:{p}]]")) && texto.contains("expirou")
    });
    assert!(avisou);
}
