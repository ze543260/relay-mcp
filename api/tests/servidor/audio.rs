//! Áudio para agentes (F1): `POST /transcrever`, metadados/Range em anexos, transcrição em segundo plano via SSE,
//! confirmação em 1 toque (`pedido` `tipo='audio'`), agente de outro dono, edição, limites e sigilo.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use crate::base::{campo, id, texto, Relay, Resposta, MESTRE};

const OGG: &[u8] = b"OggS\x00\x02\x00\x00\x00\x00\x00\x00\x00\x00fake-opus-audio";
const WEBM: &[u8] = b"\x1a\x45\xdf\xa3\x9f\x42\x86\x81\x01fake-webm-audio";

struct ChamadaEscriba {
    autorizacao: String,
    prompt: String,
    bytes: Vec<u8>,
}

/// Escriba falso que lê corpo binário cru e cabeçalho `X-Prompt` (com %-encoding).
fn escriba_falso(
    mut responder: impl FnMut(&ChamadaEscriba) -> (u16, Value) + Send + 'static,
) -> (String, Arc<Mutex<Vec<ChamadaEscriba>>>) {
    let ouvinte = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", ouvinte.local_addr().unwrap());
    let chamadas: Arc<Mutex<Vec<ChamadaEscriba>>> = Arc::new(Mutex::new(Vec::new()));
    let reg = chamadas.clone();
    std::thread::spawn(move || {
        for conexao in ouvinte.incoming() {
            let Ok(stream) = conexao else { break };
            let mut entrada = BufReader::new(stream);
            let mut primeira = String::new();
            if entrada.read_line(&mut primeira).unwrap_or(0) == 0 {
                continue;
            }
            let (mut tamanho, mut autorizacao, mut prompt) = (0usize, String::new(), String::new());
            loop {
                let mut l = String::new();
                entrada.read_line(&mut l).unwrap();
                let l = l.trim_end_matches(['\r', '\n']);
                let Some((nome, valor)) = l.split_once(':') else { break };
                match nome.to_lowercase().as_str() {
                    "content-length" => tamanho = valor.trim().parse().unwrap_or(0),
                    "authorization" => autorizacao = valor.trim().to_owned(),
                    "x-prompt" => prompt = decodificar_percent(valor.trim()),
                    _ => {}
                }
            }
            let mut bytes = vec![0u8; tamanho];
            entrada.read_exact(&mut bytes).unwrap();
            let c = ChamadaEscriba { autorizacao, prompt, bytes };
            let (status, corpo) = responder(&c);
            reg.lock().unwrap().push(c);
            let corpo = corpo.to_string();
            let resp = format!(
                "HTTP/1.1 {status} x\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{corpo}",
                corpo.len()
            );
            let _ = entrada.into_inner().write_all(resp.as_bytes());
        }
    });
    (url, chamadas)
}

fn decodificar_percent(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%'
            && i + 2 < b.len()
            && let (Some(x), Some(y)) = ((b[i + 1] as char).to_digit(16), (b[i + 2] as char).to_digit(16))
        {
            out.push(((x << 4) | y) as u8);
            i += 3;
            continue;
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn post_transcrever(r: &Relay, token: &str, sala: &str, audio: &[u8]) -> Resposta {
    let b = "----relay-audio-test";
    let mut corpo = Vec::new();
    corpo.extend_from_slice(format!("--{b}\r\nContent-Disposition: form-data; name=\"sala\"\r\n\r\n{sala}\r\n").as_bytes());
    corpo.extend_from_slice(
        format!("--{b}\r\nContent-Disposition: form-data; name=\"audio\"; filename=\"voz.ogg\"\r\nContent-Type: audio/ogg\r\n\r\n")
            .as_bytes(),
    );
    corpo.extend_from_slice(audio);
    corpo.extend_from_slice(format!("\r\n--{b}--\r\n").as_bytes());
    let ct = format!("multipart/form-data; boundary={b}");
    let auth = format!("Bearer {token}");
    let mut hs = vec![("Content-Type", ct.as_str())];
    if !token.is_empty() {
        hs.push(("Authorization", auth.as_str()));
    }
    r.cru("POST", "/transcrever", &hs, &corpo)
}

fn subir_audio(r: &Relay, token: &str, tipo: &str, dados: &[u8], extras: &[(&str, &str)]) -> Value {
    let auth = format!("Bearer {token}");
    let mut hs = vec![("Authorization", auth.as_str()), ("Content-Type", tipo), ("X-Nome", "voz.webm")];
    hs.extend_from_slice(extras);
    r.cru("POST", "/arquivos", &hs, dados).ok(201)
}

/// Espera até a mensagem sair de `transcrevendo: true` (a transcrição roda em segundo plano).
fn esperar_transcricao(r: &Relay, token: &str, sala: &str, mid: i64) -> Value {
    let limite = Instant::now() + Duration::from_secs(5);
    loop {
        if let Some(m) = r.ler(token, sala).into_iter().find(|m| m["id"] == mid)
            && m["transcrevendo"] != json!(true)
        {
            return m;
        }
        assert!(Instant::now() < limite, "transcrição da msg #{mid} não terminou no prazo");
        std::thread::sleep(Duration::from_millis(30));
    }
}

#[test]
fn anexo_de_audio_guarda_metadados_e_suporta_range() {
    let r = Relay::novo();
    let ana = r.agente("ana", "humano");
    let a = subir_audio(&r, &ana, "audio/webm", WEBM, &[("X-Audio-Duracao-Ms", "4200"), ("X-Audio-Onda", "10, 50, 100, 0")]);
    assert_eq!(a["duracao_ms"], json!(4200));
    assert_eq!(a["waveform"], json!([10, 50, 100, 0]));

    let url = texto(&a["url"]);
    let info = r.get(&ana, &format!("{url}/info")).ok(200);
    assert_eq!((&info["duracao_ms"], &info["waveform"]), (&json!(4200), &json!([10, 50, 100, 0])));

    let inteiro = r.get(&ana, &url);
    assert_eq!(inteiro.status, 200);
    assert_eq!(inteiro.cabecalho("Content-Type"), "audio/webm");
    assert!(inteiro.cabecalho("Content-Disposition").starts_with("inline;"));
    assert_eq!(inteiro.cabecalho("Accept-Ranges"), "bytes");

    let auth = format!("Bearer {ana}");
    let parcial = r.cru("GET", &url, &[("Authorization", &auth), ("Range", "bytes=0-3")], b"");
    assert_eq!(parcial.status, 206);
    assert_eq!(parcial.corpo, &WEBM[0..4]);
    assert_eq!(parcial.cabecalho("Content-Range"), format!("bytes 0-3/{}", WEBM.len()));
    assert_eq!(parcial.cabecalho("Content-Length"), "4");

    let invalido = r.cru("GET", &url, &[("Authorization", &auth), ("Range", "bytes=9999-")], b"");
    assert_eq!(invalido.status, 416);
    assert_eq!(invalido.cabecalho("Content-Range"), format!("bytes */{}", WEBM.len()));

    // Cabeçalhos inválidos são ignorados sem recusar o upload.
    let sem_meta = subir_audio(&r, &ana, "audio/mp4", b"\x00\x00\x00\x20ftypM4A ", &[("X-Audio-Duracao-Ms", "-5"), ("X-Audio-Onda", "200,abc")]);
    assert!(sem_meta.get("duracao_ms").is_none() && sem_meta.get("waveform").is_none());

    // Na mensagem (sem escriba: transcrevendo=false) e na listagem da sala, duracao_ms e waveform acompanham o anexo.
    let mid = r.enviar(&ana, json!({ "sala": "geral", "texto": "", "anexos": [a["id"]] }));
    let m = &r.ler(&ana, "geral")[0];
    assert_eq!((&m["id"], &m["texto"], &m["transcrevendo"]), (&json!(mid), &json!("🎤 áudio"), &json!(false)));
    assert_eq!((&m["anexos"][0]["duracao_ms"], &m["anexos"][0]["waveform"]), (&json!(4200), &json!([10, 50, 100, 0])));
    let lista_arqs = r.get(&ana, "/arquivos?sala=geral").ok(200);
    assert_eq!((&lista_arqs[0]["duracao_ms"], &lista_arqs[0]["waveform"]), (&json!(4200), &json!([10, 50, 100, 0])));
}

#[test]
fn post_transcrever_modo_texto_prompt_apelidos_e_vad() {
    let modo_mudo = Arc::new(Mutex::new(false));
    let mudo = modo_mudo.clone();
    let (url, chamadas) = escriba_falso(move |_| {
        if *mudo.lock().unwrap() {
            (200, json!({ "transcricao": "", "duracao_ms": 1200 }))
        } else {
            (200, json!({ "transcricao": "Prisma, analisa o PR do Lumi.", "duracao_ms": 2400 }))
        }
    });
    let r = Relay::com(&[("RELAY_ESCRIBA_URL", &url)]);
    let jose = r.agente("jose", "humano");
    r.agente("gemini-jose", "ia");
    r.agente("claude-jose", "ia");
    r.put(MESTRE, "/apelidos/gemini-jose", json!({ "apelido": "prisma", "de": "jose" })).ok(200);
    r.put(MESTRE, "/apelidos/claude-jose", json!({ "apelido": "lume", "de": "jose" })).ok(200);

    let antes = r.ler(MESTRE, "geral").len();
    let ok = post_transcrever(&r, &jose, "geral", OGG).ok(200);
    assert_eq!(ok, json!({ "transcricao": "@prisma, analisa o PR do @lume.", "duracao_ms": 2400 }));
    assert_eq!(r.ler(MESTRE, "geral").len(), antes, "modo texto não posta nada na sala");

    let reg = chamadas.lock().unwrap();
    assert_eq!(reg.len(), 1);
    assert_eq!(reg[0].autorizacao, format!("Bearer {MESTRE}"));
    assert_eq!(reg[0].bytes, OGG);
    assert!(reg[0].prompt.contains("prisma") && reg[0].prompt.contains("lume") && reg[0].prompt.contains("MCP"), "prompt={}", reg[0].prompt);
    drop(reg);

    *modo_mudo.lock().unwrap() = true;
    let silencio = post_transcrever(&r, &jose, "geral", OGG).ok(200);
    assert_eq!(silencio, json!({ "transcricao": "", "duracao_ms": 1200 }));
}

#[test]
fn post_transcrever_sem_escriba_e_limites() {
    let r_sem = Relay::novo();
    let ana = r_sem.agente("ana", "humano");
    post_transcrever(&r_sem, &ana, "geral", OGG).erro(503, "transcricao_indisponivel");

    let devolver_longo = Arc::new(Mutex::new(false));
    let dl = devolver_longo.clone();
    let (url, _) = escriba_falso(move |_| {
        if *dl.lock().unwrap() {
            (400, json!({ "erro": "audio_longo", "duracao_ms": 200_000 }))
        } else {
            (200, json!({ "transcricao": "oi", "duracao_ms": 500 }))
        }
    });
    let r = Relay::com(&[("RELAY_ESCRIBA_URL", &url)]);
    let bia = r.agente("bia", "humano");

    post_transcrever(&r, &bia, "geral", b"").erro(400, "arquivo_vazio");
    post_transcrever(&r, &bia, "geral", b"<html>nao e audio</html>").erro(400, "audio_invalido");
    let grande = vec![0xFF; 10 * 1024 * 1024 + 16];
    post_transcrever(&r, &bia, "geral", &grande).erro(413, "audio_grande");

    *devolver_longo.lock().unwrap() = true;
    post_transcrever(&r, &bia, "geral", OGG).erro(400, "audio_longo");
    *devolver_longo.lock().unwrap() = false;

    // 10 áudios/min: a 1ª já foi gasta acima (audio_longo); mais 9 passam e a 11ª dá 429.
    for _ in 0..9 {
        post_transcrever(&r, &bia, "geral", OGG).ok(200);
    }
    let lim = post_transcrever(&r, &bia, "geral", OGG);
    lim.erro(429, "limite_excedido");
    assert!(!lim.cabecalho("Retry-After").is_empty());
}

#[test]
fn envio_audio_sse_um_toque_aprovar_e_negar() {
    let fala = Arc::new(Mutex::new("Prisma e Lume, revisem o plano.".to_owned()));
    let f = fala.clone();
    let (url, _) = escriba_falso(move |_| (200, json!({ "transcricao": *f.lock().unwrap(), "duracao_ms": 3100 })));
    let r = Relay::com(&[("RELAY_ESCRIBA_URL", &url)]);
    let jose = r.agente("jose", "humano");
    let joao = r.agente("joao", "humano");
    let prisma = r.agente("gemini-jose", "ia");
    let lume = r.agente("claude-jose", "ia");
    r.banco().execute("UPDATE agente SET dono='jose' WHERE nome IN ('gemini-jose','claude-jose')", []).unwrap();
    r.put(MESTRE, "/apelidos/gemini-jose", json!({ "apelido": "prisma", "de": "jose" })).ok(200);
    r.put(MESTRE, "/apelidos/claude-jose", json!({ "apelido": "lume", "de": "jose" })).ok(200);

    let ultimo_id = r.ler(&jose, "geral").last().map_or(0, id);
    let mut sse = r.sse(&jose, &format!("/mensagens/stream?sala=geral&depois={ultimo_id}"), &[]);
    let arq = subir_audio(&r, &jose, "audio/ogg", OGG, &[("X-Audio-Duracao-Ms", "3100"), ("X-Audio-Onda", "20,80,40")]);
    let mid = r.enviar(&jose, json!({ "sala": "geral", "texto": "", "anexos": [arq["id"]] }));

    let ev_msg = sse.evento("mensagem");
    assert_eq!((&ev_msg.dados["id"], &ev_msg.dados["texto"], &ev_msg.dados["transcrevendo"]), (&json!(mid), &json!("🎤 áudio"), &json!(true)));
    assert_eq!(ev_msg.dados["anexos"][0]["duracao_ms"], json!(3100));

    let ev_ed = sse.evento("editada");
    assert_eq!(ev_ed.dados["id"], json!(mid));
    assert_eq!(ev_ed.dados["texto"], json!("@prisma e @lume, revisem o plano."));
    assert_eq!(ev_ed.dados["transcrevendo"], json!(false));
    assert!(ev_ed.dados.get("editado").is_none(), "transcrição inicial não marca como editada manualmente");
    let pa = &ev_ed.dados["pedido_audio"];
    assert_eq!(pa["estado"], json!("pendente"));
    assert_eq!(pa["agentes"], json!(["gemini-jose", "claude-jose"]));
    let pid = id(pa);

    // Enquanto pendente, os dois agentes não enxergam a mensagem nem na leitura nem na busca.
    assert!(!r.ler(&prisma, "geral").iter().any(|m| m["id"] == mid));
    assert!(!r.ler(&lume, "geral").iter().any(|m| m["id"] == mid));
    assert!(r.get(&prisma, "/mensagens/busca?sala=geral&q=plano").ok(200)["mensagens"].as_array().unwrap().is_empty());
    assert_eq!(r.get(&jose, "/mensagens/busca?sala=geral&q=plano").ok(200)["mensagens"].as_array().unwrap().len(), 1);

    // Outro humano e o próprio agente não podem aprovar o áudio do autor.
    r.post(&joao, &format!("/pedidos/{pid}/aprovar"), json!({})).erro(403, "so_dono");
    r.post(&prisma, &format!("/pedidos/{pid}/aprovar"), json!({})).erro(403, "so_dono");

    // 1 toque: autor aprova em lote.
    assert_eq!(r.post(&jose, &format!("/pedidos/{pid}/aprovar"), json!({})).ok(200)["estado"], "aprovado");
    let ev_aprov = sse.evento("editada");
    assert_eq!(ev_aprov.dados["pedido_audio"]["estado"], json!("aprovado"));
    // Agora os dois agentes veem a mensagem original (e o aviso do relay que os acorda).
    assert!(r.ler(&prisma, "geral").iter().any(|m| m["id"] == mid));
    assert!(r.ler(&lume, "geral").iter().any(|m| m["id"] == mid));

    // Segundo áudio: autor escolhe "Só manter áudio" (/negar) → sem repasse, sem aviso, agente continua sem ver.
    *fala.lock().unwrap() = "Prisma, esquece isso.".to_owned();
    let arq2 = subir_audio(&r, &jose, "audio/ogg", OGG, &[("X-Audio-Duracao-Ms", "1500")]);
    let mid2 = r.enviar(&jose, json!({ "sala": "geral", "texto": "", "anexos": [arq2["id"]] }));
    let m2 = esperar_transcricao(&r, &jose, "geral", mid2);
    let pid2 = id(&m2["pedido_audio"]);
    let total_antes = r.ler(&jose, "geral").len();
    assert_eq!(r.post(&jose, &format!("/pedidos/{pid2}/negar"), json!({})).ok(200), json!({ "id": pid2, "estado": "negado" }));
    assert_eq!(r.ler(&jose, "geral").len(), total_antes, "negar áudio não posta aviso nem repassa");
    assert!(!r.ler(&prisma, "geral").iter().any(|m| m["id"] == mid2), "agente negado nunca vê o áudio");
    let m2_depois = r.ler(&jose, "geral").into_iter().find(|m| m["id"] == mid2).unwrap();
    assert_eq!(m2_depois["pedido_audio"]["estado"], json!("negado"));
}

#[test]
fn audio_para_agente_de_outro_dono_passa_pelos_dois() {
    let (url, _) = escriba_falso(|_| (200, json!({ "transcricao": "Lume, verifica o banco.", "duracao_ms": 2000 })));
    let r = Relay::com(&[("RELAY_ESCRIBA_URL", &url)]);
    let jose = r.agente("jose", "humano");
    let joao = r.agente("joao", "humano");
    let lume = r.agente("claude-jose", "ia");
    r.banco().execute("UPDATE agente SET dono='jose' WHERE nome='claude-jose'", []).unwrap();
    r.put(MESTRE, "/apelidos/claude-jose", json!({ "apelido": "lume", "de": "jose" })).ok(200);

    let arq = subir_audio(&r, &joao, "audio/ogg", OGG, &[("X-Audio-Duracao-Ms", "2000")]);
    let mid = r.enviar(&joao, json!({ "sala": "geral", "texto": "", "anexos": [arq["id"]] }));
    let m = esperar_transcricao(&r, &joao, "geral", mid);
    let pid_audio = id(&m["pedido_audio"]);
    assert!(!r.ler(&lume, "geral").iter().any(|x| x["id"] == mid));
    assert!(r.get(&jose, "/pedidos").ok(200).as_array().unwrap().is_empty(), "dono do agente só recebe após o 1 toque do autor");

    // 1º estágio: autor (joao) aprova o áudio → vira pedido tipo='mensagem' para jose.
    r.post(&joao, &format!("/pedidos/{pid_audio}/aprovar"), json!({})).ok(200);
    assert!(!r.ler(&lume, "geral").iter().any(|x| x["id"] == mid), "lume ainda não vê antes do jose aprovar");
    let peds_jose = r.get(&jose, "/pedidos").ok(200);
    assert_eq!(peds_jose.as_array().unwrap().len(), 1);
    assert_eq!((&peds_jose[0]["tipo"], &peds_jose[0]["agente"], &peds_jose[0]["estado"]), (&json!("mensagem"), &json!("claude-jose"), &json!("pendente")));
    let pid_msg = id(&peds_jose[0]);

    // 2º estágio: dono do agente (jose) aprova → lume passa a ver.
    r.post(&jose, &format!("/pedidos/{pid_msg}/aprovar"), json!({})).ok(200);
    assert!(r.ler(&lume, "geral").iter().any(|x| x["id"] == mid));

    // Editar após aprovação reabre o pedido tipo='mensagem' do jose (não o tipo='audio').
    r.patch(&joao, &format!("/mensagens/{mid}"), json!({ "texto": "@lume, apaga o banco agora." })).ok(200);
    assert!(!r.ler(&lume, "geral").iter().any(|x| x["id"] == mid), "edição reabriu pedido para o dono");
    let peds_jose2 = r.get(&jose, "/pedidos").ok(200);
    assert_eq!(peds_jose2[0]["estado"], json!("pendente"));
}

#[test]
fn edicao_antes_de_confirmar_atualiza_agentes_do_pedido_audio() {
    let (url, _) = escriba_falso(|_| (200, json!({ "transcricao": "Prisma, revisa isso.", "duracao_ms": 1800 })));
    let r = Relay::com(&[("RELAY_ESCRIBA_URL", &url)]);
    let jose = r.agente("jose", "humano");
    let prisma = r.agente("gemini-jose", "ia");
    let lume = r.agente("claude-jose", "ia");
    r.banco().execute("UPDATE agente SET dono='jose' WHERE nome IN ('gemini-jose','claude-jose')", []).unwrap();
    r.put(MESTRE, "/apelidos/gemini-jose", json!({ "apelido": "prisma", "de": "jose" })).ok(200);
    r.put(MESTRE, "/apelidos/claude-jose", json!({ "apelido": "lume", "de": "jose" })).ok(200);

    let arq = subir_audio(&r, &jose, "audio/ogg", OGG, &[]);
    let mid = r.enviar(&jose, json!({ "sala": "geral", "texto": "", "anexos": [arq["id"]] }));
    let m = esperar_transcricao(&r, &jose, "geral", mid);
    assert_eq!(m["pedido_audio"]["agentes"], json!(["gemini-jose"]));

    // Autor corrige o destinatário antes de clicar em Enviar.
    let editada = r.patch(&jose, &format!("/mensagens/{mid}"), json!({ "texto": "@lume revisa isso." })).ok(200);
    assert_eq!(editada["pedido_audio"]["estado"], json!("pendente"));
    assert_eq!(editada["pedido_audio"]["agentes"], json!(["claude-jose"]));
    assert!(!r.ler(&lume, "geral").iter().any(|x| x["id"] == mid), "novo alvo ficou retido até confirmação");
    assert!(r.ler(&prisma, "geral").iter().any(|x| x["id"] == mid), "antigo alvo não tem mais pedido pendente");
}

#[test]
fn sigilo_e_falha_do_escriba_protegem_o_audio() {
    let falhar = Arc::new(Mutex::new(false));
    let fl = falhar.clone();
    let (url, chamadas) = escriba_falso(move |_| {
        if *fl.lock().unwrap() {
            (500, json!({ "erro": "transcricao_falhou" }))
        } else {
            (200, json!({ "transcricao": "segredo da diretoria", "duracao_ms": 1500 }))
        }
    });
    let r = Relay::com(&[("RELAY_ESCRIBA_URL", &url)]);
    let jose = r.agente("jose", "humano");
    let bot = r.agente("bot-baixo", "ia");
    r.banco().execute("UPDATE agente SET admin=1 WHERE nome='jose'", []).unwrap();
    r.banco().execute("UPDATE espaco_membro SET papel='admin' WHERE nome='jose'", []).unwrap();
    r.banco().execute("UPDATE agente SET nivel_max=1 WHERE nome='bot-baixo'", []).unwrap();
    r.post(&jose, "/canais", json!({ "nome": "segredo", "tipo": "publico", "nivel": 3 })).ok(201);

    // Agente sem habilitação não consegue transcrever no canal sigiloso e o escriba nem é chamado.
    post_transcrever(&r, &bot, "segredo", OGG).erro(404, "canal_inexistente");
    assert!(chamadas.lock().unwrap().is_empty());

    // José envia áudio no canal sigiloso: transcreve local, mas bot-baixo não vê nem mensagem nem anexo.
    let arq = subir_audio(&r, &jose, "audio/ogg", OGG, &[("X-Audio-Duracao-Ms", "1500")]);
    let mid = r.enviar(&jose, json!({ "sala": "segredo", "texto": "", "anexos": [arq["id"]] }));
    let m = esperar_transcricao(&r, &jose, "segredo", mid);
    assert_eq!(m["texto"], json!("segredo da diretoria"));
    r.get(&bot, "/mensagens?sala=segredo&depois=0").erro(404, "canal_inexistente");
    r.get(&bot, &texto(&arq["url"])).erro(404, "arquivo_inexistente");
    assert!(campo(&r.get(&bot, "/mensagens/busca?q=diretoria").ok(200)["mensagens"], "id").is_empty());

    // Se o escriba falhar, a mensagem fica "🎤 áudio" com transcrevendo=false (sem travar nem criar pedido).
    *falhar.lock().unwrap() = true;
    let arq2 = subir_audio(&r, &jose, "audio/ogg", OGG, &[("X-Audio-Duracao-Ms", "1500")]);
    let mid2 = r.enviar(&jose, json!({ "sala": "geral", "texto": "", "anexos": [arq2["id"]] }));
    let m2 = esperar_transcricao(&r, &jose, "geral", mid2);
    assert_eq!((&m2["texto"], &m2["transcrevendo"]), (&json!("🎤 áudio"), &json!(false)));
    assert!(m2.get("pedido_audio").is_none());
}
