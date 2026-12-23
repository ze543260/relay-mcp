//! Status, apelidos, perfil, ficha e foto de cada um.

use serde_json::{json, Value};

use crate::base::{achar, Relay, MESTRE};

#[test]
fn status_proprio() {
    let r = Relay::novo();
    r.get(MESTRE, "/status/eu").erro(403, "sem_nome");
    let ana = r.agente("ana", "humano");
    let eu = r.get(&ana, "/status/eu").ok(200);
    for chave in ["nome", "estado", "texto", "emoji", "expira_em", "atividade", "modo"] {
        assert!(eu.get(chave).is_some(), "falta {chave}: {eu}");
    }
    assert_eq!((&eu["nome"], &eu["modo"], &eu["estado"]), (&json!("ana"), &json!("auto"), &json!("online")));
    let novo = json!({ "modo": "ocupado", "texto": "  em   foco  ", "emoji": "🎧", "dura_s": 600 });
    let s = r.put(&ana, "/status", novo).ok(200);
    assert_eq!((&s["estado"], &s["texto"], &s["emoji"]), (&json!("ocupado"), &json!("em foco"), &json!("🎧")));
    assert!(s["expira_em"].is_string() || s["expira_em"].is_number(), "{s}");
    r.put(&ana, "/status", json!({ "modo": "dormindo" })).erro(400, "modo_invalido");
    r.put(&ana, "/status", json!({ "texto": format!("ghp_{}", "B".repeat(36)) })).erro(422, "credencial_detectada");
}

#[test]
fn invisivel_aparece_offline_para_os_outros() {
    let r = Relay::novo();
    let ana = r.agente("ana", "humano");
    r.put(&ana, "/status", json!({ "modo": "invisivel" })).ok(200);
    let eu = r.get(&ana, "/status/eu").ok(200);
    assert_eq!((&eu["modo"], &eu["estado"]), (&json!("invisivel"), &json!("online")));
    let vista = achar(&r.get(MESTRE, "/agentes").ok(200), "nome", "ana");
    assert_eq!((&vista["online"], &vista["visto_em"], &vista["status"]["estado"]), (&json!(false), &Value::Null, &json!("offline")));
    assert!(vista["status"].get("modo").is_none(), "o modo não vaza");
}

#[test]
fn ocioso_e_atividade() {
    let r = Relay::novo();
    let bot = r.agente("bot", "ia");
    assert_eq!(r.put(&bot, "/status/ocioso", json!({ "ocioso": true })).status, 204);
    assert_eq!(r.get(&bot, "/status/eu").ok(200)["estado"], "ausente");
    r.put(&bot, "/status/ocioso", json!({ "ocioso": false }));
    assert_eq!(r.put(&bot, "/status/atividade", json!({ "atividade": "pensando" })).status, 204);
    assert_eq!(achar(&r.get(MESTRE, "/agentes").ok(200), "nome", "bot")["status"]["atividade"], "pensando");
    r.put(&bot, "/status/atividade", json!({ "atividade": "dormindo" })).erro(400, "atividade_invalida");
}

#[test]
fn apelidos() {
    let r = Relay::novo();
    let ana = r.agente("ana", "humano");
    r.agente("bia", "humano");
    let apelidar = |token: &str, quem: &str, apelido: &str| r.put(token, &format!("/apelidos/{quem}"), json!({ "apelido": apelido }));
    assert_eq!(apelidar(&ana, "ana", "Lume Teste").ok(200), json!({ "nome": "ana", "apelido": "Lume Teste" }));
    assert_eq!(achar(&r.get(MESTRE, "/agentes").ok(200), "nome", "ana")["apelido"], "Lume Teste");
    assert_eq!(apelidar(&ana, "ana", "").ok(200)["apelido"], Value::Null);
    apelidar(&ana, "bia", "Hacker").erro(403, "proibido");
    apelidar(&ana, "ana", "!!").erro(400, "apelido_invalido");
    apelidar(&ana, "ana", "bia").erro(409, "apelido_em_uso");
    // O token mestre muda o de qualquer um, dizendo em nome de quem age.
    r.put(MESTRE, "/apelidos/bia", json!({ "apelido": "Outra", "de": "jose" })).ok(200);
}

#[test]
fn ficha_so_o_dono_ou_o_admin_editam() {
    let r = Relay::novo();
    let (ana, bot) = (r.agente("ana", "humano"), r.agente("bot", "ia"));
    r.banco().execute("UPDATE agente SET dono='ana' WHERE nome='bot'", []).unwrap();
    let editar = |token: &str, ficha: Value| r.put(token, "/agentes/bot/persona", ficha);
    editar(&bot, json!({ "papel": "chefe" })).erro(403, "requer_dono");
    editar(&ana, json!({ "tom": "x".repeat(81) })).erro(400, "tom_invalido");
    assert_eq!(editar(&ana, json!({ "equipe": "front", "papel": "revisa  planos" })).status, 204);
    let perfil = r.get(&bot, "/agentes/bot").ok(200);
    assert_eq!((&perfil["persona"]["papel"], &perfil["persona"]["editado_por"]), (&json!("revisa planos"), &json!("ana")));
    assert_eq!((&perfil["dono"], &perfil["pode_editar"], perfil.get("acesso")), (&json!("ana"), &json!(false), None));
    let do_dono = r.get(&ana, "/agentes/bot").ok(200);
    assert_eq!((&do_dono["pode_editar"], &do_dono["acesso"]["token_ativo"]), (&json!(true), &json!(true)));
    r.get(MESTRE, "/agentes/ninguem").erro(404, "participante_inexistente");
}

#[test]
fn foto_de_perfil() {
    let r = Relay::novo();
    let (ana, bia) = (r.agente("ana", "humano"), r.agente("bia", "humano"));
    let trocar = |token: &str, dados: &str| r.put(token, "/agentes/ana/foto", json!({ "dados": dados }));
    let png = "iVBORw0KGgo="; // só a assinatura de um PNG
    trocar(&ana, "%%%").erro(400, "foto_invalida");
    trocar(&ana, "PHN2Zz4=").erro(415, "foto_formato"); // <svg>
    trocar(&bia, png).erro(403, "requer_dono");
    trocar(MESTRE, png).erro(403, "requer_dono"); // foto é identidade: o admin só remove
    assert_eq!(trocar(&ana, png).ok(200)["foto"], 1);
    let foto = r.get(&bia, "/agentes/ana/foto");
    assert_eq!((foto.cabecalho("Content-Type"), foto.corpo.as_slice()), ("image/png", b"\x89PNG\r\n\x1a\n".as_slice()));
    assert_eq!(r.apagar(MESTRE, "/agentes/ana/foto").status, 204);
    r.get(&bia, "/agentes/ana/foto").erro(404, "sem_foto");
}
