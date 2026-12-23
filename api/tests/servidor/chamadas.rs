//! Chamadas de áudio: entrar, quem está nelas, transcrição e os avisos do LiveKit. LiveKit e escriba são de mentira.

use std::sync::{Arc, Mutex};

use base64::prelude::{Engine, BASE64_STANDARD};
use jsonwebtoken::{Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::base::{campo, servico_falso, texto, Relay, Resposta, MESTRE};

const SEGREDO: &str = "segredo-de-teste-0123456789abcdef";

#[derive(Default)]
struct Fora {
    /// Quem está na chamada da sala `geral`.
    na_chamada: Vec<&'static str>,
    metadados: Vec<String>,
    escriba_fora_do_ar: bool,
    /// `Authorization` e corpo de cada pedido ao escriba.
    escriba: Vec<(String, Value)>,
}

struct Cena {
    r: Relay,
    fora: Arc<Mutex<Fora>>,
    ana: String,
}

impl Cena {
    fn com_gente(na_chamada: &[&'static str]) -> Self {
        let fora = Arc::new(Mutex::new(Fora { na_chamada: na_chamada.to_vec(), ..Default::default() }));
        let dele = fora.clone();
        // Com os nomes de campo que o LiveKit manda: `joined_at`, não `joinedAt`, e int64 como texto.
        let livekit = servico_falso(move |p| {
            let mut f = dele.lock().unwrap();
            let (sala, vazia) = (p.corpo["room"].as_str().unwrap_or_default().to_owned(), f.na_chamada.is_empty());
            match p.alvo.strip_prefix("/twirp/livekit.RoomService/").unwrap() {
                "ListRooms" => (200, json!({ "rooms": [{ "name": "geral", "num_participants": f.na_chamada.len(), "creation_time": "1797988450" },
                                                       { "name": "plano", "num_participants": 1 }, { "name": "vazia", "num_participants": 0 }] })),
                _ if sala != "geral" || vazia => (404, json!({ "code": "not_found" })),
                "ListParticipants" => {
                    let gente = f.na_chamada.iter().enumerate().map(|(i, nome)| {
                        let faixas = json!([{ "source": "MICROPHONE", "muted": i > 0 }]);
                        json!({ "identity": nome, "joined_at": (1_797_988_450 - i).to_string(), "tracks": faixas })
                    });
                    (200, json!({ "participants": gente.collect::<Vec<_>>() }))
                }
                "UpdateRoomMetadata" => {
                    f.metadados.push(texto(&p.corpo["metadata"]));
                    (200, json!({}))
                }
                outro => panic!("o relay pediu {outro}"),
            }
        });
        let dele = fora.clone();
        let escriba = servico_falso(move |p| {
            let mut f = dele.lock().unwrap();
            f.escriba.push((p.autorizacao, p.corpo));
            (if f.escriba_fora_do_ar { 500 } else { 202 }, json!({}))
        });
        let r = Relay::com(&[("LIVEKIT_URL", &livekit), ("LIVEKIT_API_KEY", "relay"), ("LIVEKIT_API_SECRET", SEGREDO), ("RELAY_ESCRIBA_URL", &escriba)]);
        Self { ana: r.agente("ana", "humano"), r, fora }
    }

    fn transcrever(&self, token: &str, ligar: bool) -> Resposta {
        self.r.post(token, "/chamadas/geral/transcricao", json!({ "ligar": ligar }))
    }

    /// Manda um evento assinado como o LiveKit assina.
    fn evento(&self, evento: Value, segredo: &str) -> Resposta {
        let corpo = evento.to_string();
        let assinatura = json!({ "iss": "relay", "exp": 4_102_444_800_u64, "sha256": BASE64_STANDARD.encode(Sha256::digest(&corpo)) });
        let jwt = jsonwebtoken::encode(&Header::default(), &assinatura, &EncodingKey::from_secret(segredo.as_bytes()).unwrap()).unwrap();
        self.r.cru("POST", "/chamadas/webhook", &[("Authorization", &jwt), ("Content-Type", "application/webhook+json")], corpo.as_bytes())
    }

    fn textos(&self) -> Vec<Value> {
        campo(&self.r.ler(MESTRE, "geral").into(), "texto")
    }
}

#[test]
fn sem_livekit_a_rota_nem_existe() {
    let r = Relay::novo();
    r.get(MESTRE, "/chamadas").erro(404, "rota");
    r.get("", "/chamadas/saude").ok(200);
}

#[test]
fn entrar_da_um_token_so_para_aquela_sala() {
    let c = Cena::com_gente(&[]);
    c.r.put(&c.ana, "/apelidos/ana", json!({ "apelido": "Ana Teste" })).ok(200);
    let e = c.r.post(&c.ana, "/chamadas/geral/entrar", json!({})).ok(200);
    assert_eq!((&e["url"], &e["identidade"], &e["nome_exibicao"]), (&json!("/lk"), &json!("ana"), &json!("Ana Teste")));
    let mut regras = Validation::new(Algorithm::HS256);
    regras.set_issuer(&["relay"]);
    let t = jsonwebtoken::decode::<Value>(texto(&e["token"]), &DecodingKey::from_secret(SEGREDO.as_bytes()).unwrap(), &regras).unwrap().claims;
    assert_eq!((&t["sub"], &t["name"]), (&json!("ana"), &json!("Ana Teste")));
    assert_eq!((&t["video"]["room"], &t["video"]["roomJoin"], t["video"].get("roomAdmin")), (&json!("geral"), &json!(true), None));
}

#[test]
fn quem_esta_em_chamada() {
    let c = Cena::com_gente(&["ana", "bia"]);
    let v = c.r.get(&c.ana, "/chamadas/geral").ok(200);
    let esperado = json!([
        { "nome": "bia", "desde": 1_797_988_449, "microfone_aberto": false, "compartilhando_tela": false },
        { "nome": "ana", "desde": 1_797_988_450, "microfone_aberto": true, "compartilhando_tela": false },
    ]);
    assert_eq!((&v["ativa"], &v["participantes"]), (&json!(true), &esperado), "quem entrou antes vem primeiro");
    assert_eq!(c.r.get(&c.ana, "/chamadas/outra").ok(200), json!({ "sala": "outra", "ativa": false, "participantes": [] }));

    // `plano` tem gente, mas é um canal privado de outra pessoa.
    let bia = c.r.agente("bia", "humano");
    c.r.post(&bia, "/canais", json!({ "nome": "plano", "tipo": "privado" })).ok(201);
    assert_eq!(c.r.get(&c.ana, "/chamadas").ok(200), json!([{ "sala": "geral", "participantes": 2 }]));
    assert_eq!(campo(&c.r.get(&bia, "/chamadas").ok(200), "sala"), ["geral", "plano"]);
    c.r.get(&c.ana, "/chamadas/plano").erro(404, "canal_inexistente");
    c.r.post(&c.ana, "/chamadas/plano/entrar", json!({})).erro(404, "canal_inexistente");
}

#[test]
fn transcricao_so_por_quem_esta_na_chamada() {
    let c = Cena::com_gente(&["ana"]);
    let bia = c.r.agente("bia", "humano");
    c.transcrever(&bia, true).erro(403, "fora_da_chamada");
    assert_eq!(c.transcrever(&c.ana, true).status, 204);
    assert_eq!(c.transcrever(&c.ana, false).status, 204);
    let f = c.fora.lock().unwrap();
    assert_eq!(f.escriba, [(format!("Bearer {MESTRE}"), json!({ "sala": "geral" }))]);
    let ligada: Value = serde_json::from_str(&f.metadados[0]).unwrap();
    assert_eq!((&ligada["transcricao"]["por"], f.metadados[1].as_str()), (&json!("ana"), "{}"));
    let avisos = c.textos();
    assert!(avisos[0].as_str().unwrap().contains("ligou a transcrição") && avisos[1].as_str().unwrap().contains("parou a transcrição"));
}

#[test]
fn sem_escriba_ninguem_pensa_que_esta_gravando() {
    let c = Cena::com_gente(&["ana"]);
    c.fora.lock().unwrap().escriba_fora_do_ar = true;
    c.transcrever(&c.ana, true).erro(503, "transcricao_indisponivel");
    assert_eq!(c.fora.lock().unwrap().metadados.last().unwrap(), "{}");
    assert!(c.textos().is_empty());
}

#[test]
fn livekit_avisa_o_comeco_e_o_fim() {
    let c = Cena::com_gente(&["ana"]);
    let sala = json!({ "name": "geral", "creationTime": "1797988450" });
    let entrou = |nome: &str| json!({ "event": "participant_joined", "room": sala, "participant": { "identity": nome, "name": "" } });
    c.evento(entrou("ana"), "outro-segredo-0123456789abcdefghij").erro(401, "webhook_invalido");
    c.r.post("", "/chamadas/webhook", entrou("ana")).erro(401, "webhook_invalido");
    for evento in [json!({ "event": "room_started", "room": sala }), entrou("ana"), entrou("bia"), json!({ "event": "room_finished", "room": sala })] {
        assert_eq!(c.evento(evento, SEGREDO).status, 204);
    }
    assert_eq!(c.textos(), ["📞 **ana** começou uma chamada. Entre pelo 📞 no topo da sala.", "📞 Chamada encerrada (menos de 1 min)."]);
}
