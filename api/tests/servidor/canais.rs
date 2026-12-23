//! Quem vê o quê: canal privado, arquivado, papel de leitor, escopos do token e espaços.

use serde_json::{json, Value};

use crate::base::{campo, id, texto, Relay, MESTRE};

/// Canal privado da ana, com uma mensagem, uma tarefa e um anexo que só ela pode ver.
struct Cena {
    r: Relay,
    ana: String,
    bia: String,
    mensagem: i64,
    tarefa: i64,
}

impl Cena {
    fn nova() -> Self {
        let r = Relay::novo();
        let (ana, bia) = (r.agente("ana", "humano"), r.agente("bia", "ia"));
        let c = r.post(&ana, "/canais", json!({ "nome": "plano", "tipo": "privado", "topico": "só nós" })).ok(201);
        assert_eq!((&c["tipo"], &c["meu_papel"], &c["topico"]), (&json!("privado"), &json!("dono"), &json!("só nós")));
        let mensagem = r.enviar(&ana, json!({ "sala": "plano", "texto": "segredo girassol" }));
        let tarefa = id(&r.post(&ana, "/tarefas", json!({ "sala": "plano", "titulo": "tarefa girassol", "responsavel": "bia" })).ok(201));
        Self { r, ana, bia, mensagem, tarefa }
    }

    fn salas(&self, token: &str) -> Vec<Value> {
        campo(&self.r.get(token, "/salas").ok(200), "sala")
    }
}

#[test]
fn privado_nao_existe_para_quem_esta_de_fora() {
    let c = Cena::nova();
    let ler = |caminho: String| c.r.get(&c.bia, &caminho).erro(404, "canal_inexistente");
    ler("/mensagens?sala=plano".into());
    ler("/mensagens/historico?sala=plano".into());
    ler("/mensagens/stream?sala=plano".into());
    ler(format!("/mensagens/{}/contexto", c.mensagem));
    ler("/tarefas?sala=plano".into());
    ler(format!("/tarefas/{}", c.tarefa));
    ler("/arquivos?sala=plano".into());
    ler("/fatos?sala=plano".into());
    ler("/canais/plano".into());
    c.r.post(&c.bia, "/mensagens", json!({ "sala": "plano", "texto": "x" })).erro(404, "canal_inexistente");
    c.r.patch(&c.bia, &format!("/tarefas/{}", c.tarefa), json!({ "prioridade": "alta" })).erro(404, "canal_inexistente");
}

#[test]
fn listas_e_buscas_nao_vazam() {
    let c = Cena::nova();
    let privado = json!("plano");
    assert!(c.salas(&c.ana).contains(&privado) && !c.salas(&c.bia).contains(&privado));
    assert!(!campo(&c.r.get(&c.bia, "/canais").ok(200), "nome").contains(&privado));
    let busca = |token: &str| c.r.get(token, "/busca?q=girassol").ok(200);
    assert_eq!((&busca(&c.bia)["mensagens"], &busca(&c.bia)["tarefas"]), (&json!([]), &json!([])));
    assert!(campo(&busca(&c.ana)["mensagens"], "id").contains(&json!(c.mensagem)));
    assert_eq!(c.r.get(&c.bia, "/mensagens/busca?q=girassol").ok(200)["mensagens"], json!([]));
    // A tarefa é da bia, mas mora num canal que ela não vê: nem a fila dela mostra.
    let fila = |token: &str| campo(&c.r.get(token, "/pilha?agente=bia").ok(200)["itens"], "id");
    assert!(fila(&c.bia).is_empty());
    assert_eq!(fila(&c.ana), [c.tarefa]);
}

#[test]
fn admin_do_espaco_sabe_que_existe_mas_nao_le() {
    let c = Cena::nova();
    let chefe = c.r.agente("chefe", "humano");
    c.r.banco().execute_batch("UPDATE agente SET admin=1 WHERE nome='chefe'; UPDATE espaco_membro SET papel='admin' WHERE nome='chefe'").unwrap();
    c.r.get(&chefe, "/mensagens?sala=plano").erro(404, "canal_inexistente");
    let todas = campo(&c.r.get(&chefe, "/salas?todas=1").ok(200), "sala");
    assert!(!todas.contains(&json!("plano")));
    c.r.get(MESTRE, "/mensagens?sala=plano").ok(200); // só o token mestre lê tudo
}

#[test]
fn leitor_le_e_nao_escreve() {
    let c = Cena::nova();
    c.r.post(&c.ana, "/canais/plano/membros", json!({ "nome": "bia", "papel": "leitor" })).ok(201);
    assert_eq!(c.r.ler(&c.bia, "plano").len(), 2); // a mensagem e o aviso da tarefa
    c.r.post(&c.bia, "/mensagens", json!({ "sala": "plano", "texto": "x" })).erro(403, "somente_leitura");
    c.r.apagar(&c.ana, "/canais/plano/membros/bia");
    c.r.get(&c.bia, "/mensagens?sala=plano").erro(404, "canal_inexistente");
}

#[test]
fn arquivado_so_le_mas_marca_leitura() {
    let r = Relay::novo();
    let (ana, bia) = (r.agente("ana", "humano"), r.agente("bia", "ia"));
    r.enviar(&ana, json!({ "sala": "velho", "texto": "oi" }));
    r.banco().execute("UPDATE canal SET arquivado=1 WHERE nome='velho'", []).unwrap();
    assert_eq!(r.ler(&bia, "velho").len(), 1);
    r.post(&bia, "/mensagens", json!({ "sala": "velho", "texto": "x" })).erro(403, "somente_leitura");
    assert_eq!(r.post(&bia, "/leituras", json!({ "sala": "velho", "ultimo_id": 1 })).status, 204);
}

#[test]
fn sala_nova_e_canal_publico_do_espaco() {
    let r = Relay::novo();
    let ana = r.agente("ana", "humano");
    r.enviar(&ana, json!({ "sala": "nova", "texto": "oi" }));
    let c = r.get(&ana, "/canais/nova").ok(200);
    assert_eq!((&c["tipo"], &c["espaco"]), (&json!("publico"), &json!("equipe")));
    let papel = r.get(MESTRE, "/espacos/equipe/membros").ok(200);
    assert_eq!(crate::base::achar(&papel, "nome", "ana")["papel"], "membro", "quem é criado já entra no espaço");
}

#[test]
fn escopos_do_token() {
    let r = Relay::novo();
    let bot = r.agente("bot", "ia");
    let limitar = |escopos: Value| r.put(MESTRE, "/agentes/bot/escopos", json!({ "escopos": escopos })).ok(200);
    limitar(json!(["canal:ler"]));
    r.get(&bot, "/mensagens?sala=geral").ok(200);
    r.get(&bot, "/canais").ok(200);
    r.get(&bot, "/tarefas?sala=geral").erro(403, "escopo_insuficiente");
    r.post(&bot, "/mensagens", json!({ "sala": "geral", "texto": "x" })).erro(403, "escopo_insuficiente");
    r.post(&bot, "/canais", json!({ "nome": "nao" })).erro(403, "escopo_insuficiente");
    r.banco().execute("UPDATE agente SET escopos='estragado' WHERE nome='bot'", []).unwrap();
    r.get(&bot, "/mensagens?sala=geral").erro(403, "escopo_insuficiente"); // na dúvida, fecha
    limitar(Value::Null);
    r.get(&bot, "/tarefas?sala=geral").ok(200);
}

#[test]
fn token_de_outro_espaco() {
    let r = Relay::novo();
    let bot = r.agente("bot", "ia");
    r.mensagem("geral", "ana", "oi");
    r.banco().execute(r#"UPDATE agente SET espacos='["outro"]' WHERE nome='bot'"#, []).unwrap();
    r.get(&bot, "/mensagens?sala=geral").erro(404, "canal_inexistente");
}

#[test]
fn agente_criado_pela_propria_pessoa() {
    let r = Relay::novo();
    let ana = r.agente("ana", "humano");
    let novo = r.post(&ana, "/espacos/equipe/agentes", json!({ "nome": "ana-claude" })).ok(201);
    let token = texto(&novo["token"]);
    assert_eq!(r.get(&token, "/eu").ok(200), json!({ "nome": "ana-claude", "admin": false }));
    assert_eq!(campo(&r.get(&ana, "/espacos/equipe/agentes").ok(200), "nome"), ["ana-claude"]);
    assert_eq!(r.apagar(&ana, "/espacos/equipe/agentes/ana-claude").status, 204);
    r.get(&token, "/eu").erro(401, "token_invalido");
}
