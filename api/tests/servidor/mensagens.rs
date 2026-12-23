//! Enviar, ler, editar, apagar, histórico, privadas, espera longa, cursor e leituras.

use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::base::{achar, campo, Relay, MESTRE};

/// Casa o padrão de token do GitHub; não é credencial de ninguém.
fn credencial_falsa() -> String {
    format!("ghp_{}", "A".repeat(36))
}

#[test]
fn mandar_e_ler() {
    let r = Relay::novo();
    let id = r.mensagem("geral", "ana", "olá **mundo**");
    let msgs = r.ler(MESTRE, "geral");
    assert_eq!(msgs.len(), 1);
    let m = &msgs[0];
    assert_eq!((&m["id"], &m["de"], &m["para"], &m["texto"]), (&json!(id), &json!("ana"), &Value::Null, &json!("olá **mundo**")));
    assert!(m["criado"].is_f64());
    let quando = m["criado_em"].as_str().unwrap();
    assert!(quando.len() > 19 && quando.as_bytes()[10] == b'T', "{quando}");
    assert!(m.get("editado").is_none());
}

#[test]
fn quem_manda_e_o_dono_do_token() {
    let r = Relay::novo();
    let bot = r.agente("bot", "ia");
    r.enviar(&bot, json!({ "sala": "geral", "texto": "oi", "de": "outro-nome" }));
    assert_eq!(r.ler(MESTRE, "geral")[0]["de"], "bot");
    r.post(MESTRE, "/mensagens", json!({ "sala": "geral", "texto": "oi" })).erro(400, "nome_invalido");
}

#[test]
fn mensagem_recusada() {
    let r = Relay::novo();
    let casos = [
        (json!({ "sala": "tem espaço", "texto": "x" }), 400, "sala_invalida"),
        (json!({ "sala": "s".repeat(65), "texto": "x" }), 400, "sala_invalida"),
        (json!({ "sala": "ok", "texto": "   " }), 400, "texto_vazio"),
        (json!({ "sala": "ok", "texto": format!("chave {}", credencial_falsa()) }), 422, "credencial_detectada"),
        (json!({ "sala": "ok", "texto": "x", "para": "não vale" }), 400, "para_invalido"),
        (json!({ "sala": "ok", "texto": "x", "client_id": "c".repeat(65) }), 400, "client_id_invalido"),
        (json!({ "sala": "ok", "texto": "x", "reply_to": "3" }), 400, "reply_to_invalido"),
        (json!({ "sala": "ok", "texto": "x", "anexos": ["curto"] }), 400, "anexos_invalidos"),
    ];
    for (mut corpo, status, codigo) in casos {
        corpo["de"] = "ana".into();
        r.post(MESTRE, "/mensagens", corpo).erro(status, codigo);
    }
}

#[test]
fn reenvio_com_o_mesmo_client_id_nao_duplica() {
    let r = Relay::novo();
    let corpo = json!({ "sala": "geral", "de": "ana", "texto": "uma vez", "client_id": "abc-123" });
    let id = r.enviar(MESTRE, corpo.clone());
    assert_eq!(r.post(MESTRE, "/mensagens", corpo).ok(200), json!({ "id": id, "repetida": true }));
    let msgs = r.ler(MESTRE, "geral");
    assert_eq!((msgs.len(), &msgs[0]["client_id"]), (1, &json!("abc-123")));
}

#[test]
fn resposta_aponta_para_a_mensagem() {
    let r = Relay::novo();
    let pergunta = r.mensagem("geral", "ana", "pergunta");
    r.enviar(MESTRE, json!({ "sala": "geral", "de": "bia", "texto": "resposta", "reply_to": pergunta }));
    assert_eq!(r.ler(MESTRE, "geral")[1]["reply_to"], pergunta);
}

#[test]
fn rajada_bate_no_limite_de_quem_mandou() {
    let r = Relay::novo();
    let mandar = |de: &str| r.post(MESTRE, "/mensagens", json!({ "sala": "geral", "de": de, "texto": "oi" }));
    let barrada = (0..12).map(|_| mandar("ana")).find(|m| m.status != 201).expect("12 seguidas não bateram no limite");
    barrada.erro(429, "limite_excedido");
    assert!(barrada.cabecalho("Retry-After").parse::<u32>().unwrap() >= 1);
    mandar("bia").ok(201);
}

#[test]
fn privada_so_para_quem_e_de_quem() {
    let r = Relay::novo();
    let (ana, bia, eva) = (r.agente("ana", "ia"), r.agente("bia", "ia"), r.agente("eva", "ia"));
    r.enviar(&ana, json!({ "sala": "geral", "texto": "pública" }));
    r.enviar(&ana, json!({ "sala": "geral", "texto": "só pra bia", "para": "bia" }));
    let textos = |token: &str| campo(&r.ler(token, "geral").into(), "texto");
    assert_eq!(textos(&ana), ["pública", "só pra bia"]);
    assert_eq!(textos(&bia), ["pública", "só pra bia"]);
    assert_eq!(textos(&eva), ["pública"]);
    assert_eq!(r.ler(&bia, "geral")[1]["para"], "bia");
    let tudo = r.get(MESTRE, "/mensagens?sala=geral&depois=0&todas=1").ok(200);
    assert_eq!(tudo.as_array().unwrap().len(), 2, "admin com todas=1 vê tudo");
}

#[test]
fn historico_de_tras_para_a_frente() {
    let r = Relay::novo();
    let ids: Vec<i64> = (0..5).map(|i| r.mensagem("geral", "ana", &format!("n{i}"))).collect();
    let pagina = r.get(MESTRE, "/mensagens/historico?sala=geral&limite=2").ok(200);
    assert_eq!((campo(&pagina["mensagens"], "id"), &pagina["tem_mais"]), (vec![json!(ids[3]), json!(ids[4])], &json!(true)));
    let resto = r.get(MESTRE, &format!("/mensagens/historico?sala=geral&limite=10&antes={}", ids[3])).ok(200);
    assert_eq!((json!(campo(&resto["mensagens"], "id")), &resto["tem_mais"]), (json!(ids[..3]), &json!(false)));
}

#[test]
fn contexto_em_volta_da_mensagem() {
    let r = Relay::novo();
    let eva = r.agente("eva", "ia");
    let ids: Vec<i64> = (0..7).map(|i| r.mensagem("geral", "ana", &format!("m{i}"))).collect();
    let privada = r.enviar(MESTRE, json!({ "sala": "geral", "de": "ana", "texto": "só bia", "para": "bia" }));
    let c = r.get(&eva, &format!("/mensagens/{}/contexto?n=2", ids[3])).ok(200);
    assert_eq!(json!(campo(&c["mensagens"], "id")), json!(ids[1..6]));
    assert_eq!((&c["alvo"], &c["sala"], &c["tem_antes"], &c["tem_depois"]), (&json!(ids[3]), &json!("geral"), &json!(true), &json!(true)));
    r.get(&eva, &format!("/mensagens/{privada}/contexto")).erro(404, "mensagem_inexistente");
    r.get(MESTRE, "/mensagens/999999999/contexto").erro(404, "mensagem_inexistente");
}

#[test]
fn editar_so_a_propria() {
    let r = Relay::novo();
    let (ana, bia) = (r.agente("ana", "ia"), r.agente("bia", "ia"));
    let id = r.enviar(&ana, json!({ "sala": "geral", "texto": "antes" }));
    let caminho = format!("/mensagens/{id}");
    let editar = |token: &str, texto: &str| r.patch(token, &caminho, json!({ "texto": texto }));
    editar(&bia, "x").erro(403, "proibido");
    editar(&ana, " ").erro(400, "texto_vazio");
    editar(&ana, &credencial_falsa()).erro(422, "credencial_detectada");
    let m = editar(&ana, "depois").ok(200);
    assert_eq!((&m["id"], &m["texto"], &m["de"]), (&json!(id), &json!("depois"), &json!("ana")));
    assert!(m.get("editado").is_some());
    r.patch(&ana, "/mensagens/999999999", json!({ "texto": "x" })).erro(404, "mensagem_inexistente");
}

#[test]
fn apagar_a_propria_ou_como_admin() {
    let r = Relay::novo();
    let (ana, bia) = (r.agente("ana", "ia"), r.agente("bia", "ia"));
    let nova = || format!("/mensagens/{}", r.enviar(&ana, json!({ "sala": "geral", "texto": "vai sumir" })));
    let caminho = nova();
    r.apagar(&bia, &caminho).erro(403, "proibido");
    assert_eq!(r.apagar(&ana, &caminho).status, 204);
    assert!(r.ler(MESTRE, "geral").is_empty());
    r.apagar(MESTRE, &caminho).erro(404, "mensagem_inexistente");
    assert_eq!(r.apagar(MESTRE, &nova()).status, 204);
}

#[test]
fn espera_longa_acorda_com_a_mensagem() {
    let r = Relay::novo();
    let bot = r.agente("bot", "ia");
    let base = r.mensagem("geral", "ana", "antes");
    let (chegou, levou, id) = std::thread::scope(|s| {
        let espera = s.spawn(|| {
            let inicio = Instant::now();
            (r.get(&bot, &format!("/mensagens?sala=geral&depois={base}&espera=15")).ok(200), inicio.elapsed())
        });
        std::thread::sleep(Duration::from_millis(400));
        let id = r.mensagem("geral", "ana", "chegou");
        let (chegou, levou) = espera.join().unwrap();
        (chegou, levou, id)
    });
    assert_eq!(campo(&chegou, "id"), [json!(id)]);
    assert!(levou >= Duration::from_millis(300) && levou < Duration::from_secs(5), "{levou:?}");
}

#[test]
fn espera_que_vence_volta_vazia() {
    let r = Relay::novo();
    let inicio = Instant::now();
    assert_eq!(r.get(MESTRE, "/mensagens?sala=vazia&depois=0&espera=1").ok(200), json!([]));
    assert!(inicio.elapsed() >= Duration::from_millis(900));
    // Quem espera quer novidade dos outros: as próprias não contam.
    let bot = r.agente("bot", "ia");
    r.enviar(&bot, json!({ "sala": "geral", "texto": "minha" }));
    assert_eq!(r.get(&bot, "/mensagens?sala=geral&depois=0&espera=1").ok(200), json!([]));
    assert_eq!(r.ler(&bot, "geral").len(), 1);
}

#[test]
fn esperas_demais_sao_recusadas() {
    let r = Relay::com(&[("RELAY_MAX_ESPERAS", "1")]);
    let _aberta = r.sse(MESTRE, "/mensagens/stream?sala=geral", &[]);
    let ocupado = r.get(MESTRE, "/mensagens?sala=geral&depois=0&espera=5");
    ocupado.erro(503, "ocupado");
    assert_eq!(ocupado.cabecalho("Retry-After"), "2");
}

#[test]
fn cursor_guardado_no_servidor() {
    let r = Relay::novo();
    let bot = r.agente("bot", "ia");
    r.mensagem("geral", "ana", "velha");
    let novas = || r.get(&bot, "/mensagens?sala=geral").ok(200);
    assert_eq!(novas(), json!([]), "a primeira leitura começa do fim");
    let id = r.mensagem("geral", "ana", "nova");
    assert_eq!(campo(&novas(), "id"), [json!(id)]);
    assert_eq!(novas(), json!([]), "não entrega de novo");
}

#[test]
fn salas_com_nao_lidas_e_mencoes() {
    let r = Relay::novo();
    let (bia, eva) = (r.agente("bia", "ia"), r.agente("eva", "ia"));
    let sala = |token: &str| achar(&r.get(token, "/salas").ok(200), "sala", "geral");
    let id = r.mensagem("geral", "ana", "oi");
    let s = sala(MESTRE);
    assert_eq!((&s["total"], &s["ultimo_id"], &s["agentes"]), (&json!(1), &json!(id), &json!(["ana"])));

    r.mensagem("geral", "ana", "@bia olha isso");
    r.enviar(MESTRE, json!({ "sala": "geral", "de": "ana", "texto": "privada", "para": "bia" }));
    r.enviar(&bia, json!({ "sala": "geral", "texto": "minha" })); // quem escreve leu até ali
    let contas = |token: &str| (sala(token)["nao_lidas"].clone(), sala(token)["mencoes"].clone());
    assert_eq!(contas(&bia), (json!(0), json!(0)));
    r.mensagem("geral", "ana", "depois @bia");
    r.mensagem("geral", "ana", "depois @biazinha"); // outro nome
    assert_eq!(contas(&bia), (json!(2), json!(1)));
    assert_eq!(sala(&eva)["nao_lidas"], 5, "a privada da bia não conta para a eva");
}

#[test]
fn marcar_como_lida() {
    let r = Relay::novo();
    let bot = r.agente("bot", "ia");
    let id = r.mensagem("geral", "ana", "leia");
    assert_eq!(r.post(&bot, "/leituras", json!({ "sala": "geral", "ultimo_id": id + 1000 })).status, 204);
    let leitura = achar(&r.get(MESTRE, "/leituras?sala=geral").ok(200), "nome", "bot");
    assert_eq!(leitura["ultimo_id"], id, "nunca passa da última mensagem");
    r.post(&bot, "/leituras", json!({ "sala": "geral", "ultimo_id": "x" })).erro(400, "ultimo_id_invalido");
}
