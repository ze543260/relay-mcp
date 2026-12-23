//! Memória da equipe: fatos com origem, candidatos de ata, apelidos de entidades (aliases) e o grafo.

use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

use crate::base::{achar, campo, id, Relay, Resposta, MESTRE};

fn fato(r: &Relay, origem: i64, extra: Value) -> Resposta {
    let mut corpo = json!({ "sala": "geral", "de": "claude", "sujeito": "relay", "predicado": "usa", "objeto": "SSE para tempo real",
                            "origem_tipo": "msg", "origem_id": origem.to_string() });
    corpo.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    r.post(MESTRE, "/fatos", corpo)
}

/// Fatos vigentes direto no banco: os testes de grafo precisam de dezenas, e o limite de taxa não é o assunto.
fn semear(r: &Relay, autor: &str, fatos: &[(&str, &str, &str)]) {
    let origem = r.mensagem("geral", &format!("semente-{autor}"), "origem");
    for (n, (sujeito, predicado, objeto)) in fatos.iter().enumerate() {
        // Um autor por lote de 15, abaixo da rajada de cada um; `registrado por` só importa no grafo do agente.
        let de = if fatos.len() > 15 { format!("{autor}-{}", n / 15) } else { autor.to_owned() };
        fato(r, origem, json!({ "de": de, "sujeito": sujeito, "predicado": predicado, "objeto": objeto })).ok(201);
    }
}

fn fatos(r: &Relay, filtro: &str) -> Value {
    r.get(MESTRE, &format!("/fatos?sala=geral{filtro}")).ok(200)
}

fn reuniao_encerrada(r: &Relay, participantes: &[&str], propostos: Value) -> Value {
    let aberta = r.post(MESTRE, "/reunioes", json!({ "sala": "geral", "de": "jose", "participantes": participantes })).ok(201);
    r.post(MESTRE, &format!("/reunioes/{}/encerrar", id(&aberta)), json!({ "de": "jose", "ata": "decidimos", "fatos": propostos })).ok(200)
}

#[test]
fn registra_e_busca_com_origem() {
    let r = Relay::novo();
    let origem = r.mensagem("geral", "ana", "decidido: SSE");
    let f = fato(&r, origem, json!({})).ok(201);
    assert_eq!((&f["origem"], &f["autor"]), (&json!({ "tipo": "msg", "id": origem.to_string() }), &json!("claude")));
    assert_eq!(campo(&fatos(&r, "&q=sse"), "id"), [f["id"].clone()]);
}

#[test]
fn origem_precisa_existir_e_ser_publica_da_mesma_sala() {
    let r = Relay::novo();
    r.post(MESTRE, "/fatos", json!({ "sala": "geral", "de": "x", "sujeito": "a", "predicado": "b", "objeto": "c" })).erro(400, "origem_obrigatoria");
    fato(&r, 999_999, json!({})).erro(400, "origem_inexistente");
    fato(&r, r.mensagem("outra", "ana", "oi"), json!({})).erro(400, "origem_outra_sala");
    let privada = r.enviar(MESTRE, json!({ "sala": "geral", "de": "ana", "texto": "segredo", "para": "claude" }));
    fato(&r, privada, json!({})).erro(400, "origem_privada");
    fato(&r, 424_242, json!({ "origem_tipo": "ata" })).erro(400, "origem_inexistente");
    let origem = r.mensagem("geral", "ana", "x");
    fato(&r, origem, json!({ "objeto": format!("token ghp_{}", "a".repeat(36)) })).erro(422, "credencial_detectada");
}

#[test]
fn superar_guarda_a_historia() {
    let r = Relay::novo();
    let origem = r.mensagem("geral", "ana", "agora é WebSocket");
    let antigo = id(&fato(&r, origem, json!({})).ok(201));
    let novo = id(&fato(&r, origem, json!({ "objeto": "WebSocket", "supera": antigo })).ok(201));
    assert_eq!(campo(&fatos(&r, "&sujeito=RELAY"), "id"), [novo]);
    let todos = fatos(&r, "&historico=1");
    assert_eq!((&achar(&todos, "id", novo)["estado"], &achar(&todos, "id", antigo)["estado"]), (&json!("vigente"), &json!("superado")));
    let ver = |f: i64| r.get(MESTRE, &format!("/fatos/{f}")).ok(200);
    assert_eq!(campo(&ver(novo)["versoes_anteriores"], "id"), [antigo]);
    assert_eq!(campo(&ver(antigo)["versoes_seguintes"], "id"), [novo]);
    // Superar de novo é conflito, e a recusa não deixa um fato solto para trás.
    fato(&r, origem, json!({ "objeto": "v3", "supera": antigo })).erro(409, "fato_nao_vigente");
    assert_eq!(fatos(&r, "&historico=1").as_array().unwrap().len(), 2);
}

#[test]
fn busca_sem_acento_e_por_prefixo() {
    let r = Relay::novo();
    fato(&r, r.mensagem("geral", "ana", "x"), json!({ "sujeito": "reunião diária", "predicado": "acontece", "objeto": "às 9h" })).ok(201);
    for termo in ["reuniao", "REUNI%C3%83O", "reun", "diaria"] {
        assert_eq!(fatos(&r, &format!("&q={termo}")).as_array().unwrap().len(), 1, "{termo}");
    }
    fatos(&r, "&q=%22OR%20NEAR(%20*)%20AND"); // operadores da busca são texto, não quebram
    assert_eq!(fatos(&r, "&q=%3F%3F%3F"), json!([]), "só símbolos não lista tudo");
    assert_eq!(fatos(&r, "").as_array().unwrap().len(), 1);
}

#[test]
fn ata_propoe_e_gente_confirma() {
    let r = Relay::novo();
    let (ana, bia, claude) = (r.agente("ana", "humano"), r.agente("bia", "humano"), r.agente("claude", "ia"));
    let reuniao = reuniao_encerrada(&r, &["ana", "claude"], json!([{ "sujeito": "web", "predicado": "usa", "objeto": "React" }]));
    let candidatos = r.get(MESTRE, "/fatos/candidatos?sala=geral").ok(200);
    assert_eq!(json!(campo(&candidatos, "id")), reuniao["fatos_candidatos"]);
    assert_eq!(candidatos[0]["origem"], json!({ "tipo": "ata", "id": id(&reuniao).to_string() }));
    assert_eq!(fatos(&r, "&q=react"), json!([]), "candidato ainda não é memória");

    let rota = format!("/fatos/{}/confirmar", id(&candidatos[0]));
    r.post(MESTRE, &rota, json!({ "de": "ana" })).erro(403, "requer_humano"); // o token mestre não prova quem é
    r.post(&claude, &rota, json!({})).erro(403, "requer_humano");
    r.post(&bia, &rota, json!({})).erro(403, "proibido"); // não participou
    // Sessão aberta com o token mestre também não prova, mesmo dizendo ser a ana.
    let cookie = r.post("", "/sessao", json!({ "token": MESTRE, "nome": "ana" })).cookie();
    let cabecalhos = [("Cookie", cookie.as_str()), ("X-Relay", "1"), ("Content-Type", "application/json")];
    r.cru("POST", &rota, &cabecalhos, b"{}").erro(403, "requer_humano");

    let f = r.post(&ana, &rota, json!({})).ok(200);
    assert_eq!((&f["estado"], &f["confirmado_por"]), (&json!("vigente"), &json!("ana")));
    assert_eq!(campo(&fatos(&r, "&q=react"), "id"), [f["id"].clone()]);
    r.post(&ana, &rota, json!({})).erro(409, "fato_decidido");
}

#[test]
fn rejeitar_e_confirmar_superando() {
    let r = Relay::novo();
    let ana = r.agente("ana", "humano");
    let antigo = id(&fato(&r, r.mensagem("geral", "ana", "antes era X"), json!({ "objeto": "X" })).ok(201));
    let reuniao = reuniao_encerrada(&r, &["ana"], json!([
        { "sujeito": "relay", "predicado": "usa", "objeto": "Y", "supera": antigo },
        { "sujeito": "relay", "predicado": "usa", "objeto": "Z" },
    ]));
    let decidir = |n: usize, acao: &str| r.post(&ana, &format!("/fatos/{}/{acao}", reuniao["fatos_candidatos"][n]), json!({})).ok(200);
    assert_eq!(decidir(1, "rejeitar")["estado"], "rejeitado");
    let novo = decidir(0, "confirmar");
    assert_eq!(novo["estado"], "vigente");
    let velho = r.get(MESTRE, &format!("/fatos/{antigo}")).ok(200);
    assert_eq!((&velho["estado"], &velho["superado_por"]), (&json!("superado"), &novo["id"]));
}

// ---------- aliases ----------

#[test]
fn nomes_iguais_sem_caixa_nem_acento_se_juntam() {
    let r = Relay::novo();
    semear(&r, "ana", &[("Relay", "usa", "SSE"), ("relay", "guarda em", "SQLite"), ("Reunião", "acontece", "às 9h")]);
    assert_eq!(fatos(&r, "&sujeito=RELAY").as_array().unwrap().len(), 2);
    assert_eq!(fatos(&r, "&sujeito=reuniao").as_array().unwrap().len(), 1);
}

#[test]
fn artigo_vira_sugestao_e_nao_se_junta_sozinho() {
    let r = Relay::novo();
    semear(&r, "ana", &[("o relay", "usa", "SSE"), ("relay", "usa", "FTS5"), ("relay", "roda em", "Tailscale"),
                        ("A Fazer", "é", "coluna do quadro"), ("fazer", "é", "verbo")]);
    assert_eq!(fatos(&r, "&sujeito=relay").as_array().unwrap().len(), 2);
    let sugestoes = r.get(MESTRE, "/memoria/aliases/sugestoes?sala=geral").ok(200);
    assert_eq!(achar(&sugestoes, "nome", "o relay")["canonico"], "relay");
    assert_eq!(campo(&fatos(&r, "&sujeito=fazer"), "objeto"), ["verbo"]);
}

#[test]
fn alias_junta_na_leitura_e_apagar_separa() {
    let r = Relay::novo();
    let ana = r.agente("ana", "humano");
    semear(&r, "bia", &[("relay", "usa", "SSE"), ("relay-mcp", "expõe", "buscar_memoria")]);
    let a = r.post(&ana, "/memoria/aliases", json!({ "sala": "geral", "nome": "relay-mcp", "canonico": "relay" })).ok(201);
    assert_eq!(a["estado"], "vigente");
    for nome in ["relay", "Relay-MCP"] {
        assert_eq!(fatos(&r, &format!("&sujeito={nome}")).as_array().unwrap().len(), 2, "{nome}");
    }
    assert_eq!(r.apagar(&ana, "/memoria/aliases?sala=geral&nome=relay-mcp").status, 204);
    assert_eq!(fatos(&r, "&sujeito=relay").as_array().unwrap().len(), 1, "nenhum fato some; os nomes só voltam a se separar");
}

#[test]
fn regras_de_alias() {
    let r = Relay::novo();
    let ana = r.agente("ana", "humano");
    semear(&r, "bia", &[("relay", "usa", "SSE")]);
    let criar = |nome: &str, canonico: &str| r.post(&ana, "/memoria/aliases", json!({ "sala": "geral", "nome": nome, "canonico": canonico }));
    criar("relay-mcp", "relay").ok(201);
    assert_eq!(criar("rmcp", "relay-mcp").ok(201)["canonico"], "relay", "alias de alias aponta para a raiz");
    criar("relay", "outro").erro(409, "alias_e_canonico"); // senão daria A→B e B→A
    criar("RELAY", "relay").erro(400, "alias_igual");
    criar("relay-mcp", "x").erro(409, "alias_existe");
}

#[test]
fn agente_so_junta_nomes_pequenos_sozinho() {
    let r = Relay::novo();
    let ana = r.agente("ana", "humano");
    let itens: Vec<String> = (0..20).map(|i| format!("item {i}")).collect();
    let muitos: Vec<(&str, &str, &str)> = itens.iter().map(|i| ("relay", "tem", i.as_str())).collect();
    semear(&r, "bia", &muitos);
    semear(&r, "eva", &[("app", "usa", "Compose"), ("web", "usa", "React")]);
    let juntar = |nome: &str, canonico: &str| {
        r.post(MESTRE, "/memoria/aliases", json!({ "sala": "geral", "de": "claude", "nome": nome, "canonico": canonico })).ok(201)["estado"].clone()
    };
    assert_eq!(juntar("relay-mcp", "relay"), "candidato", "o nó já é grande");
    assert_eq!(fatos(&r, "&sujeito=relay-mcp"), json!([]), "candidato ainda não junta");
    assert_eq!(juntar("app", "web"), "candidato", "o nome já tem fatos próprios");
    assert_eq!(juntar("frontend", "web"), "vigente");
    let decidir = |token: &str| r.post(token, "/memoria/aliases/decidir", json!({ "sala": "geral", "nome": "relay-mcp", "acao": "confirmar", "de": "jose" }));
    decidir(MESTRE).erro(403, "requer_humano");
    assert_eq!(decidir(&ana).status, 204);
    let confirmado = achar(&r.get(MESTRE, "/memoria/aliases?sala=geral").ok(200), "nome", "relay-mcp");
    assert_eq!((&confirmado["estado"], &confirmado["confirmado_por"]), (&json!("vigente"), &json!("ana")));
}

// ---------- grafo ----------

fn arestas(r: &Relay, busca: &str) -> HashSet<(String, String, bool)> {
    let g = r.get(MESTRE, &format!("/memoria/grafo?sala=geral{busca}")).ok(200);
    let texto = |v: &Value| v.as_str().unwrap().to_owned();
    g["arestas"].as_array().unwrap().iter().map(|a| (texto(&a["de"]), texto(&a["para"]), a["folha"].as_bool().unwrap())).collect()
}

fn aresta(de: &str, para: &str, folha: bool) -> (String, String, bool) {
    (de.into(), para.into(), folha)
}

#[test]
fn vizinhanca_nos_dois_sentidos() {
    let r = Relay::novo();
    semear(&r, "ana", &[("relay", "usa", "SSE"), ("relay", "é responsabilidade de", "José"), ("app Android", "depende de", "relay"),
                        ("SSE", "roda sobre", "HTTP"), ("José", "mora em", "Minas")]);
    // Entre nós, a aresta usa a chave normalizada; numa folha, o texto como foi escrito.
    let perto = [aresta("relay", "sse", false), aresta("relay", "jose", false), aresta("app android", "relay", false)];
    assert_eq!(arestas(&r, "&sujeito=Relay"), perto.iter().cloned().collect());
    let longe = arestas(&r, "&sujeito=relay&profundidade=2");
    assert!(longe.contains(&aresta("sse", "HTTP", true)) && longe.contains(&aresta("jose", "Minas", true)));
    let g = r.get(MESTRE, "/memoria/grafo?sala=geral&sujeito=Relay").ok(200);
    assert_eq!((&g["centro"], &achar(&g["nos"], "nome", "jose")["rotulo"]), (&json!("relay"), &json!("José")));
}

#[test]
fn grafo_do_agente() {
    let r = Relay::novo();
    r.agente("claude-joao", "ia");
    r.put(MESTRE, "/apelidos/claude-joao", json!({ "apelido": "Claudio", "de": "jose" })).ok(200);
    semear(&r, "lume", &[("claude-joao", "cuida de", "back"), ("Claudio", "revisa", "PRs"), ("web", "usa", "React")]);
    semear(&r, "claude-joao", &[("relay", "usa", "FTS5")]); // registrado por ele
    let objetos: HashSet<String> = arestas(&r, "&centro=agente:claude-joao").into_iter().map(|(_, para, _)| para).collect();
    assert_eq!(objetos, HashSet::from(["back", "PRs", "FTS5"].map(String::from)));
}

#[test]
fn superado_nao_entra_no_grafo() {
    let r = Relay::novo();
    let origem = r.mensagem("geral", "ana", "trocamos");
    let velho = id(&fato(&r, origem, json!({ "objeto": "polling" })).ok(201));
    fato(&r, origem, json!({ "objeto": "SSE", "supera": velho })).ok(201);
    assert_eq!(arestas(&r, "&sujeito=relay"), HashSet::from([aresta("relay", "SSE", true)]));
}

#[test]
fn fatos_por_sala() {
    let r = Relay::novo();
    semear(&r, "ana", &[("relay", "usa", "SSE")]);
    let contagem: HashMap<&str, usize> =
        ["geral", "outra"].map(|s| (s, r.get(MESTRE, &format!("/fatos?sala={s}")).ok(200).as_array().unwrap().len())).into();
    assert_eq!(contagem, HashMap::from([("geral", 1), ("outra", 0)]));
}
