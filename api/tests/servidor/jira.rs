//! Integração com o Jira contra um Jira falso, que responde como o Cloud nas rotas que o relay usa.

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use crate::base::{campo, servico_falso, Pedido, Relay, Resposta, MESTRE};

/// Id, nome e categoria de cada status.
const STATUS: [(&str, &str, &str); 4] = [
    ("10135", "Tarefas pendentes", "new"),
    ("3", "Em andamento", "indeterminate"),
    ("10136", "Em análise", "indeterminate"),
    ("10134", "Concluído", "done"),
];

struct Falso {
    /// `MÉTODO /caminho` de cada pedido, sem a query.
    chamadas: Vec<String>,
    fora_do_ar: bool,
    sem_sprint: bool,
    /// Status para onde o fluxo não deixa ir.
    proibido: &'static str,
    /// Chave, título, status e responsável, na ordem do board.
    tickets: Vec<(&'static str, &'static str, String, Option<&'static str>)>,
}

impl Falso {
    fn ticket(&self, chave: &str) -> Option<Value> {
        let (chave, titulo, status, responsavel) = self.tickets.iter().find(|t| t.0 == chave)?;
        let (id, nome, categoria) = STATUS.iter().find(|s| s.0 == status)?;
        Some(json!({ "key": chave, "fields": {
            "summary": titulo, "updated": "2026-12-18T10:00:00.000-0300",
            "status": { "id": id, "name": nome, "statusCategory": { "key": categoria } },
            "issuetype": { "name": "Bug" }, "priority": { "name": "High" },
            "assignee": responsavel.map(|r| json!({ "displayName": r })),
        } }))
    }

    fn atender(&mut self, p: &Pedido) -> (u16, Value) {
        let (caminho, busca) = p.alvo.split_once('?').unwrap_or((&p.alvo, ""));
        self.chamadas.push(format!("{} {caminho}", p.metodo));
        if !p.autorizacao.starts_with("Basic ") {
            return (401, json!({}));
        }
        if self.fora_do_ar {
            return (503, json!({}));
        }
        self.responder(&p.metodo, caminho, busca, &p.corpo).map_or((404, json!({})), |v| (200, v))
    }

    fn responder(&mut self, metodo: &str, caminho: &str, busca: &str, corpo: &Value) -> Option<Value> {
        if let Some(resto) = caminho.strip_prefix("/rest/api/3/issue/") {
            let Some((chave, _)) = resto.split_once("/transitions") else { return self.ticket(resto) };
            self.ticket(chave)?;
            if metodo == "GET" {
                let para = STATUS.iter().filter(|s| s.0 != self.proibido).map(|s| json!({ "id": format!("t{}", s.0), "to": { "id": s.0 } }));
                return Some(json!({ "transitions": para.collect::<Vec<_>>() }));
            }
            let destino = corpo["transition"]["id"].as_str().unwrap()[1..].to_owned();
            self.tickets.iter_mut().find(|t| t.0 == chave).unwrap().2 = destino;
            return Some(json!({}));
        }
        Some(match caminho {
            "/rest/agile/1.0/board" => json!({ "values": [{ "id": 104 }] }),
            "/rest/agile/1.0/board/104/configuration" => {
                let nomes = ["To Do", "In Progress", "In Review", "Done"];
                let mut colunas = vec![json!({ "name": "Backlog", "statuses": [] })];
                colunas.extend(nomes.iter().zip(STATUS).map(|(n, s)| json!({ "name": n, "statuses": [{ "id": s.0 }] })));
                json!({ "name": "DEV board", "columnConfig": { "columns": colunas } })
            }
            "/rest/api/3/status" => STATUS.map(|(id, nome, c)| json!({ "id": id, "name": nome, "statusCategory": { "key": c } })).into(),
            "/rest/agile/1.0/board/104/sprint" if self.sem_sprint => json!({ "values": [] }),
            "/rest/agile/1.0/board/104/sprint" => json!({ "values": [{ "id": 533, "name": "DEV Sprint 1" }] }),
            "/rest/agile/1.0/board/104/sprint/533/issue" => {
                // Páginas de 2, para o relay ter de pedir a próxima.
                let inicio: usize = busca.split('&').find_map(|p| p.strip_prefix("startAt=")).unwrap().parse().unwrap();
                let pagina: Vec<Value> = self.tickets.iter().skip(inicio).take(2).filter_map(|t| self.ticket(t.0)).collect();
                json!({ "total": self.tickets.len(), "issues": pagina })
            }
            outro => panic!("o relay pediu {metodo} {outro}"),
        })
    }
}

struct Cena {
    r: Relay,
    falso: Arc<Mutex<Falso>>,
    site: String,
}

impl Cena {
    fn nova() -> Self {
        let tickets = vec![
            ("DEV-12", "Tela de login quebra no Android", "3".to_owned(), Some("João")),
            ("DEV-13", "Cadastro de fornecedor", "10135".to_owned(), None),
            ("DEV-14", "Relatório em PDF", "10134".to_owned(), Some("Julio")),
        ];
        let falso = Arc::new(Mutex::new(Falso { chamadas: vec![], fora_do_ar: false, sem_sprint: false, proibido: "", tickets }));
        let dele = falso.clone();
        let site = servico_falso(move |p| dele.lock().unwrap().atender(&p));
        let r = Relay::com(&[
            ("RELAY_JIRA_SITE", &site),
            ("RELAY_JIRA_EMAIL", "bot@exemplo.com"),
            ("RELAY_JIRA_TOKEN", "x"),
            ("RELAY_JIRA_PROJETOS", "dev, OPS"),
        ]);
        Self { r, falso, site }
    }

    fn chamadas(&self) -> Vec<String> {
        self.falso.lock().unwrap().chamadas.clone()
    }

    fn quadro(&self) -> Value {
        self.r.get(MESTRE, "/jira/quadro").ok(200)
    }

    fn mover(&self, chave: &str, corpo: Value) -> Resposta {
        self.r.post(MESTRE, &format!("/jira/tickets/{chave}/mover"), corpo)
    }
}

const MUDOU_DEV_12: &str = "POST /rest/api/3/issue/DEV-12/transitions";

#[test]
fn desligado_sem_configuracao() {
    let r = Relay::novo();
    assert_eq!(r.get(MESTRE, "/jira").ok(200), json!({ "ligado": false, "projetos": [], "site": null }));
    r.get(MESTRE, "/jira/tickets/DEV-12").erro(503, "jira_desligado");
    r.get(MESTRE, "/jira/quadro").erro(503, "jira_desligado");
    r.post(MESTRE, "/jira/tickets/DEV-12/mover", json!({})).erro(503, "jira_desligado");
}

#[test]
fn ticket_resumido_e_guardado() {
    let c = Cena::nova();
    assert_eq!(c.r.get(MESTRE, "/jira").ok(200), json!({ "ligado": true, "projetos": ["DEV", "OPS"], "site": c.site }));
    let t = c.r.get(MESTRE, "/jira/tickets/dev-12").ok(200); // minúscula vale: é o nome da sala do ticket
    let esperado = json!({ "chave": "DEV-12", "titulo": "Tela de login quebra no Android", "status": "Em andamento", "status_id": "3",
                           "categoria": "indeterminate", "tipo": "Bug", "prioridade": "High", "responsavel": "João",
                           "atualizado": "2026-12-18T10:00:00.000-0300", "url": format!("{}/browse/DEV-12", c.site) });
    assert_eq!(t, esperado);
    c.r.get(MESTRE, "/jira/tickets/DEV-12").ok(200);
    for _ in 0..2 {
        c.r.get(MESTRE, "/jira/tickets/DEV-99").erro(404, "ticket_nao_encontrado");
    }
    assert_eq!(c.chamadas(), ["GET /rest/api/3/issue/DEV-12", "GET /rest/api/3/issue/DEV-99"], "o que existe e o que não existe vão para o cache");
}

#[test]
fn chave_de_fora_nem_chega_no_jira() {
    let c = Cena::nova();
    for chave in ["ABC-1", "DEV-0", "DEV-1%2F..", "DEV", "D-1"] {
        c.r.get(MESTRE, &format!("/jira/tickets/{chave}")).erro(400, "chave_invalida");
    }
    for (metodo, caminho) in [("GET", "/jira"), ("GET", "/jira/tickets/DEV-12"), ("GET", "/jira/quadro"), ("POST", "/jira/tickets/DEV-12/mover")] {
        c.r.pedir("errado", metodo, caminho, Some(json!({ "coluna": "3" }))).erro(401, "token_invalido");
    }
    assert!(c.chamadas().is_empty());
}

#[test]
fn jira_fora_do_ar_nao_vai_para_o_cache() {
    let c = Cena::nova();
    c.falso.lock().unwrap().fora_do_ar = true;
    c.r.get(MESTRE, "/jira/tickets/DEV-12").erro(502, "jira_indisponivel");
    c.falso.lock().unwrap().fora_do_ar = false;
    c.r.get(MESTRE, "/jira/tickets/DEV-12").ok(200);
}

#[test]
fn abrir_a_sala_do_ticket() {
    let c = Cena::nova();
    let abrir = |chave: &str| c.r.post(MESTRE, &format!("/jira/tickets/{chave}/sala"), json!({}));
    let nova = abrir("dev-12").ok(201);
    assert_eq!((&nova["sala"], &nova["criada"], &nova["ticket"]["chave"]), (&json!("dev-12"), &json!(true), &json!("DEV-12")));
    assert_eq!(abrir("DEV-12").ok(200)["criada"], false);
    let msgs = c.r.ler(MESTRE, "dev-12");
    assert_eq!((msgs.len(), &msgs[0]["de"]), (1, &json!("relay")));
    assert!(msgs[0]["texto"].as_str().unwrap().contains(&format!("[DEV-12]({}/browse/DEV-12)", c.site)));
    abrir("DEV-98").erro(404, "ticket_nao_encontrado");
    assert_eq!(campo(&c.r.get(MESTRE, "/salas").ok(200), "sala"), ["dev-12"]);
}

#[test]
fn quadro_do_sprint() {
    let c = Cena::nova();
    let q = c.quadro();
    assert_eq!((&q["board"], &q["sprint"]["nome"], &q["site"]), (&json!(104), &json!("DEV Sprint 1"), &json!(c.site)));
    // Coluna sem status fica de fora; o nome é o do status, no idioma da conta, não o da coluna.
    let colunas: Vec<(Value, Value, Value)> =
        q["colunas"].as_array().unwrap().iter().map(|k| (k["id"].clone(), k["nome"].clone(), k["categoria"].clone())).collect();
    assert_eq!(colunas, STATUS.map(|(id, nome, categoria)| (json!(id), json!(nome), json!(categoria))));
    let tickets: Vec<Vec<Value>> = q["colunas"].as_array().unwrap().iter().map(|k| campo(&k["tickets"], "chave")).collect();
    assert_eq!(json!(tickets), json!([["DEV-13"], ["DEV-12"], [], ["DEV-14"]]));

    let antes = c.chamadas().len();
    c.quadro();
    assert_eq!(c.chamadas().len(), antes, "veio do cache");
    c.r.get(MESTRE, "/jira/quadro?atualizar=1").ok(200);
    let depois = c.chamadas().split_off(antes);
    assert!(depois.contains(&"GET /rest/agile/1.0/board/104/sprint".to_owned()));
    assert!(!depois.contains(&"GET /rest/agile/1.0/board/104/configuration".to_owned()), "as colunas mudam pouco e seguem no cache");
}

#[test]
fn quadro_sem_sprint_ativo() {
    let c = Cena::nova();
    c.falso.lock().unwrap().sem_sprint = true;
    let q = c.quadro();
    assert_eq!(q["sprint"], Value::Null);
    assert!(q["colunas"].as_array().unwrap().iter().all(|k| k["tickets"] == json!([])));
}

#[test]
fn mover_muda_no_jira_e_avisa_a_sala() {
    let c = Cena::nova();
    c.r.post(MESTRE, "/jira/tickets/DEV-13/sala", json!({})).ok(201);
    c.quadro();
    let t = c.mover("dev-13", json!({ "coluna": "10136" })).ok(200);
    assert_eq!((&t["status"], &t["categoria"]), (&json!("Em análise"), &json!("indeterminate")));
    assert_eq!(campo(&c.quadro()["colunas"][2]["tickets"], "chave"), ["DEV-13"], "o quadro guardado foi descartado");
    let ultima = c.r.ler(MESTRE, "dev-13").pop().unwrap();
    assert_eq!(ultima["de"], "relay");
    assert!(ultima["texto"].as_str().unwrap().contains("Tarefas pendentes → **Em análise**"));
}

#[test]
fn mover_recusado() {
    let c = Cena::nova();
    c.mover("DEV-12", json!({ "coluna": "999" })).erro(409, "jira_recusou");
    c.falso.lock().unwrap().proibido = "10134";
    c.mover("DEV-12", json!({ "coluna": "10134" })).erro(409, "jira_recusou");
    c.mover("DEV-12", json!({})).erro(400, "coluna_invalida");
    assert!(!c.chamadas().contains(&MUDOU_DEV_12.to_owned()));
}
