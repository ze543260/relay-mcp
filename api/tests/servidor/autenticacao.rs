//! Token, sessão em cookie, CSRF, contas de agente e o formato de erro.

use serde_json::json;

use crate::base::{achar, texto, Relay, Resposta, MESTRE};

fn com_cookie(r: &Relay, metodo: &str, caminho: &str, cookie: &str, x_relay: bool, corpo: &str) -> Resposta {
    let mut cabecalhos = vec![("Cookie", cookie), ("Content-Type", "application/json")];
    if x_relay {
        cabecalhos.push(("X-Relay", "1"));
    }
    r.cru(metodo, caminho, &cabecalhos, corpo.as_bytes())
}

#[test]
fn erros_no_mesmo_formato() {
    let r = Relay::novo();
    r.get("", "/eu").erro(401, "token_invalido");
    r.get("rly_nao-existe", "/eu").erro(401, "token_invalido");
    r.get(MESTRE, "/nao-existe").erro(404, "rota");
    let mestre = [("Authorization", "Bearer mestre-de-teste"), ("Content-Type", "application/json")];
    r.cru("POST", "/mensagens", &mestre, b"{nao json").erro(400, "json_invalido");
    r.post(MESTRE, "/mensagens", json!([1, 2])).erro(400, "json_invalido");
    r.post(MESTRE, "/mensagens", json!({ "sala": "x", "texto": "a".repeat(64_000) })).erro(413, "mensagem_grande");
    r.get(MESTRE, "/mensagens?sala=geral&depois=abc").erro(400, "parametro_invalido");
    assert_eq!(r.get(MESTRE, "/eu").cabecalho("X-Content-Type-Options"), "nosniff");
}

#[test]
fn agente_novo_entra_com_o_proprio_token() {
    let r = Relay::novo();
    assert_eq!(r.get(MESTRE, "/eu").ok(200), json!({ "nome": null, "admin": true }));
    let novo = r.post(MESTRE, "/agentes", json!({ "nome": "ana", "tipo": "humano" })).ok(201);
    assert_eq!((&novo["nome"], &novo["tipo"]), (&json!("ana"), &json!("humano")));
    let ana = texto(&novo["token"]);
    assert!(ana.starts_with("rly_"));
    assert_eq!(r.get(&ana, "/eu").ok(200), json!({ "nome": "ana", "admin": false }));
}

#[test]
fn criar_agente_confere_nome_tipo_e_quem_pede() {
    let r = Relay::novo();
    let criar = |token: &str, corpo| r.post(token, "/agentes", corpo);
    criar(MESTRE, json!({ "nome": "com espaço" })).erro(400, "nome_invalido");
    criar(MESTRE, json!({ "nome": "x".repeat(33) })).erro(400, "nome_invalido");
    criar(MESTRE, json!({ "nome": "bot", "tipo": "robo" })).erro(400, "tipo_invalido");
    let bot = r.agente("bot", "ia");
    criar(MESTRE, json!({ "nome": "bot" })).erro(409, "nome_em_uso");
    criar(&bot, json!({ "nome": "outro" })).erro(403, "proibido");
    r.apagar(&bot, "/agentes/bot").erro(403, "proibido");
}

#[test]
fn revogado_perde_o_acesso_e_pode_ganhar_token_novo() {
    let r = Relay::novo();
    let velho = r.agente("bot", "ia");
    let resposta = r.apagar(MESTRE, "/agentes/bot");
    assert_eq!((resposta.status, resposta.corpo.len()), (204, 0));
    r.get(&velho, "/eu").erro(401, "token_invalido");
    r.apagar(MESTRE, "/agentes/bot").erro(404, "agente_inexistente");
    let novo = r.agente("bot", "ia");
    r.get(&novo, "/eu").ok(200);
    r.get(&velho, "/eu").erro(401, "token_invalido");
}

#[test]
fn lista_de_agentes() {
    let r = Relay::novo();
    r.agente("bot", "ia");
    let bot = achar(&r.get(MESTRE, "/agentes").ok(200), "nome", "bot");
    for chave in ["apelido", "visto_em", "online", "tipo", "tem_token", "foto", "status"] {
        assert!(bot.get(chave).is_some(), "falta {chave}: {bot}");
    }
    assert_eq!((&bot["tem_token"], &bot["tipo"]), (&json!(true), &json!("ia")));
}

#[test]
fn sessao_do_navegador() {
    let r = Relay::novo();
    let bot = r.agente("bot", "ia");
    let entrou = r.post("", "/sessao", json!({ "token": bot }));
    assert_eq!(entrou.ok(200), json!({ "nome": "bot", "admin": false }));
    for atributo in ["HttpOnly", "SameSite=Strict", "Path=/", "Max-Age="] {
        assert!(entrou.cabecalho("set-cookie").contains(atributo), "falta {atributo}");
    }
    let cookie = entrou.cookie();
    let eu = || com_cookie(&r, "GET", "/eu", &cookie, false, "");
    assert_eq!(eu().ok(200), json!({ "nome": "bot", "admin": false }));

    // Escrever com cookie exige o cabeçalho que outro site não consegue mandar.
    let mensagem = r#"{"sala":"geral","texto":"oi"}"#;
    com_cookie(&r, "POST", "/mensagens", &cookie, false, mensagem).erro(403, "csrf");
    com_cookie(&r, "POST", "/mensagens", &cookie, true, mensagem).ok(201);

    let saiu = com_cookie(&r, "DELETE", "/sessao", &cookie, true, "");
    assert_eq!(saiu.status, 204);
    assert!(saiu.cabecalho("set-cookie").contains("Max-Age=0"));
    eu().erro(401, "sessao_expirada");
}

#[test]
fn sessao_com_token_mestre_diz_quem_e() {
    let r = Relay::novo();
    r.post("", "/sessao", json!({ "token": MESTRE })).erro(400, "nome_invalido");
    let entrou = r.post("", "/sessao", json!({ "token": MESTRE, "nome": "jose" }));
    assert_eq!(entrou.ok(200), json!({ "nome": "jose", "admin": true }));
    assert_eq!(com_cookie(&r, "GET", "/eu", &entrou.cookie(), false, "").ok(200), json!({ "nome": "jose", "admin": true }));
}

#[test]
fn sessao_recusada() {
    let r = Relay::novo();
    r.post("", "/sessao", json!({ "token": "rly_errado" })).erro(401, "token_invalido");
    com_cookie(&r, "GET", "/eu", "relay_sessao=inventado", false, "").erro(401, "sessao_expirada");
    let bot = r.agente("bot", "ia");
    let cookie = r.post("", "/sessao", json!({ "token": bot })).cookie();
    r.apagar(MESTRE, "/agentes/bot");
    com_cookie(&r, "GET", "/eu", &cookie, false, "").erro(401, "sessao_expirada");
}

/// Convite, conta com senha e o freio de tentativas, contado por quem está do outro lado do proxy.
#[test]
fn conta_por_convite() {
    let r = Relay::novo();
    let link = r.comando(&["convite-admin", "Ana@Exemplo.com"]);
    let token = link.trim().split_once('#').expect("link com o token depois do #").1.to_owned();
    assert_eq!(r.post("", "/conta/convite", json!({ "token": token })).ok(200)["email"], "ana@exemplo.com");
    let aceitar = json!({ "token": token, "nome": "ana", "senha": "senha-de-teste-123" });
    r.post("", "/conta/convite/aceitar", aceitar.clone()).ok(200);
    assert_ne!(r.post("", "/conta/convite/aceitar", aceitar).status, 200, "o convite vale uma vez só");

    let entrar = |ip: &str, senha: &str| {
        let corpo = json!({ "usuario": "ana", "senha": senha }).to_string();
        r.cru("POST", "/sessao", &[("Content-Type", "application/json"), ("X-Forwarded-For", ip)], corpo.as_bytes())
    };
    assert_eq!(entrar("198.51.100.7", "senha-de-teste-123").ok(200)["admin"], true);
    for _ in 0..5 {
        assert_eq!(entrar("198.51.100.7", "errada-errada").status, 401);
    }
    assert_eq!(entrar("198.51.100.7", "senha-de-teste-123").status, 429, "depois de cinco erros, nem a senha certa");
    entrar("198.51.100.8", "senha-de-teste-123").ok(200);
}
