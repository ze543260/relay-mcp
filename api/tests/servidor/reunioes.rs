//! Reunião com pauta e turnos: canal próprio, vez, prazo, ata e as tarefas que saem dela.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::base::{campo, id, texto, Relay, Resposta};

struct Cena {
    r: Relay,
    ana: String,
    bia: String,
    rid: i64,
    canal: String,
}

impl Cena {
    fn nova(extra: Value) -> Self {
        let r = Relay::novo();
        let (ana, bia) = (r.agente("ana", "ia"), r.agente("bia", "ia"));
        let mut corpo = json!({ "sala": "geral", "titulo": "Alinhamento", "pauta": ["Login", "Prazo"], "participantes": ["ana", "bia"] });
        corpo.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let aberta = r.post(&ana, "/reunioes", corpo).ok(201);
        assert_eq!((&aberta["estado"], &aberta["vez"], &aberta["item_atual"]), (&json!("aberta"), &json!("ana"), &json!("Login")));
        Self { ana, bia, rid: id(&aberta), canal: texto(&aberta["canal"]), r }
    }

    fn passar(&self, token: &str) -> Resposta {
        self.r.post(token, &format!("/reunioes/{}/passar", self.rid), json!({}))
    }

    fn vez(&self, token: &str, espera: u32) -> Value {
        self.r.get(token, &format!("/reunioes/{}/vez?espera={espera}", self.rid)).ok(200)
    }
}

#[test]
fn vez_roda_item_por_item() {
    let c = Cena::nova(json!({}));
    assert_eq!(c.canal, format!("geral.reuniao-{}", c.rid));
    assert_eq!((c.r.ler(&c.ana, "geral").len(), c.r.ler(&c.ana, &c.canal).len()), (1, 1), "convite na sala, abertura no canal");
    c.passar(&c.r.agente("eva", "ia")).erro(403, "nao_e_sua_vez");
    let estado = |v: &Value| (v["vez"].clone(), v["item_atual"].clone(), v["estado"].clone());
    assert_eq!(estado(&c.passar(&c.ana).ok(200)), (json!("bia"), json!("Login"), json!("aberta")));
    assert_eq!(estado(&c.passar(&c.bia).ok(200)), (json!("ana"), json!("Prazo"), json!("aberta")));
    c.passar(&c.ana).ok(200);
    assert_eq!(estado(&c.passar(&c.bia).ok(200)), (Value::Null, Value::Null, json!("ata")));
    c.passar(&c.ana).erro(409, "reuniao_fechada");
}

#[test]
fn esperar_a_vez() {
    let c = Cena::nova(json!({}));
    assert_eq!(c.vez(&c.ana, 10)["sua_vez"], true, "já é a vez: responde na hora");
    assert_eq!(c.vez(&c.bia, 0)["sua_vez"], false);
    let inicio = Instant::now();
    let v = std::thread::scope(|s| {
        let espera = s.spawn(|| c.vez(&c.bia, 15));
        std::thread::sleep(Duration::from_millis(300));
        c.passar(&c.ana).ok(200);
        espera.join().unwrap()
    });
    assert_eq!(v["sua_vez"], true);
    assert!(inicio.elapsed() < Duration::from_secs(5), "{:?}", inicio.elapsed());
}

#[test]
fn prazo_acaba_e_falta_a_ata() {
    let c = Cena::nova(json!({ "minutos": 10 }));
    c.r.banco().execute("UPDATE reuniao SET limite=1", []).unwrap();
    assert_eq!(c.r.get(&c.ana, &format!("/reunioes/{}", c.rid)).ok(200)["estado"], "ata");
    let ultima = c.r.ler(&c.ana, &c.canal).pop().unwrap();
    assert!(ultima["texto"].as_str().unwrap().contains("esgotado"));
}

#[test]
fn encerrar_com_ata_e_acoes() {
    let c = Cena::nova(json!({}));
    let rota = format!("/reunioes/{}/encerrar", c.rid);
    c.r.post(&c.ana, &rota, json!({ "ata": " " })).erro(400, "ata_vazia");
    c.r.post(&c.r.agente("eva", "ia"), &rota, json!({ "ata": "x" })).erro(403, "proibido");
    let acoes = json!([{ "titulo": "deploy", "responsavel": "bia" }, { "titulo": "  " }]);
    let fim = c.r.post(&c.ana, &rota, json!({ "ata": "Vamos na sexta.", "acoes": acoes })).ok(200);
    assert_eq!((&fim["estado"], &fim["ata"]), (&json!("encerrada"), &json!("Vamos na sexta.")));
    let tarefas = c.r.get(&c.ana, "/tarefas?sala=geral").ok(200);
    assert_eq!(json!(campo(&tarefas, "id")), fim["tarefas_criadas"]);
    assert_eq!((&tarefas[0]["titulo"], &tarefas[0]["responsavel"], &tarefas[0]["prioridade"]), (&json!("deploy"), &json!("bia"), &json!("nenhuma")));
    c.r.post(&c.ana, &rota, json!({ "ata": "de novo" })).erro(409, "reuniao_fechada");
}

#[test]
fn ata_com_fato_invalido_nao_encerra_nada() {
    let c = Cena::nova(json!({}));
    let fatos = json!([{ "sujeito": "a", "predicado": "b", "objeto": "c", "supera": 999_999 }]);
    let corpo = json!({ "ata": "x", "acoes": [{ "titulo": "deploy" }], "fatos": fatos });
    c.r.post(&c.ana, &format!("/reunioes/{}/encerrar", c.rid), corpo).erro(400, "supera_inexistente");
    assert_eq!(c.r.get(&c.ana, &format!("/reunioes/{}", c.rid)).ok(200)["estado"], "aberta");
    assert_eq!(c.r.get(&c.ana, "/tarefas?sala=geral").ok(200), json!([]));
}

#[test]
fn uma_por_vez_e_com_dados_validos() {
    let c = Cena::nova(json!({}));
    let abrir = |sala: &str, extra: Value| {
        let mut corpo = json!({ "sala": sala, "participantes": ["ana"] });
        corpo.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        c.r.post(&c.ana, "/reunioes", corpo)
    };
    abrir("geral", json!({})).erro(409, "reuniao_em_andamento");
    abrir(&c.canal, json!({})).erro(400, "sala_invalida");
    abrir("outra", json!({ "formato": "festa" })).erro(400, "formato_invalido");
    abrir("outra", json!({ "pauta": ["  "] })).erro(400, "pauta_vazia");
    abrir("outra", json!({ "participantes": [] })).erro(400, "participantes_invalidos");
    let daily = abrir("outra", json!({ "formato": "daily" })).ok(201);
    assert_eq!((&daily["titulo"], daily["pauta"].as_array().unwrap().len()), (&json!("Daily"), 3));
    c.r.get(&c.ana, "/reunioes/999").erro(404, "reuniao_inexistente");
}
