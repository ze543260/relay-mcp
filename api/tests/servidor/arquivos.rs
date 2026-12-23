//! Anexos: subir, baixar, quem pode ver e a lista por sala.

use std::io::Write;

use serde_json::{json, Value};

use crate::base::{campo, texto, Relay, Resposta, MESTRE};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nresto do arquivo";

fn mandar(r: &Relay, token: &str, nome: &str, tipo: &str, dados: &[u8]) -> Resposta {
    let autorizacao = format!("Bearer {token}");
    r.cru("POST", "/arquivos?de=ana", &[("Authorization", &autorizacao), ("Content-Type", tipo), ("X-Nome", nome)], dados)
}

fn subir(r: &Relay, token: &str, nome: &str, tipo: &str, dados: &[u8]) -> Value {
    mandar(r, token, nome, tipo, dados).ok(201)
}

fn url(a: &Value) -> String {
    texto(&a["url"])
}

#[test]
fn imagem_abre_no_navegador_ou_baixa() {
    let r = Relay::novo();
    let a = subir(&r, MESTRE, "pixel.png", "image/png", PNG);
    assert_eq!((&a["nome"], &a["tipo"], &a["tamanho"]), (&json!("pixel.png"), &json!("image/png"), &json!(PNG.len())));
    assert_eq!(url(&a), format!("/arquivos/{}", texto(&a["id"])));
    let aberta = r.get(MESTRE, &url(&a));
    assert_eq!((aberta.status, aberta.corpo.as_slice(), aberta.cabecalho("Content-Type")), (200, PNG, "image/png"));
    assert!(aberta.cabecalho("Content-Disposition").starts_with("inline;"));
    assert!(aberta.cabecalho("Content-Security-Policy").contains("sandbox"));
    assert_eq!(aberta.cabecalho("X-Content-Type-Options"), "nosniff");
    let baixada = r.get(MESTRE, &format!("{}?baixar=1", url(&a)));
    assert!(baixada.cabecalho("Content-Disposition").starts_with("attachment;"));
    assert_eq!(baixada.cabecalho("Content-Type"), "application/octet-stream");
}

#[test]
fn html_nunca_abre_no_navegador() {
    let r = Relay::novo();
    let a = subir(&r, MESTRE, "x.html", "text/html", b"<script>alert(1)</script>");
    let resposta = r.get(MESTRE, &url(&a));
    assert_eq!(resposta.cabecalho("Content-Type"), "application/octet-stream");
    assert!(resposta.cabecalho("Content-Disposition").starts_with("attachment;"));
}

#[test]
fn nome_do_arquivo_e_limpo() {
    let r = Relay::novo();
    assert_eq!(subir(&r, MESTRE, "../../etc/pa:ss.txt", "text/plain", b"oi")["nome"], "pa_ss.txt");
    let a = subir(&r, MESTRE, "relat%C3%B3rio.txt", "text/plain", b"oi");
    assert_eq!(a["nome"], "relatório.txt");
    let disposicao = r.get(MESTRE, &url(&a)).cabecalho("Content-Disposition").to_owned();
    assert!(disposicao.contains("filename*=UTF-8''relat%C3%B3rio.txt"), "{disposicao}");
}

#[test]
fn envio_recusado() {
    let r = Relay::com(&[("RELAY_ARQUIVO_MAX_MB", "1")]);
    mandar(&r, MESTRE, "vazio.txt", "text/plain", b"").erro(400, "arquivo_vazio");
    // Só os cabeçalhos: a recusa não pode esperar o corpo chegar.
    let mut s = r.abrir();
    let tamanho = 1024 * 1024 + 1;
    write!(s, "POST /arquivos?de=ana HTTP/1.1\r\nHost: relay\r\nAuthorization: Bearer {MESTRE}\r\nContent-Length: {tamanho}\r\n\r\n").unwrap();
    Resposta::ler(s).erro(413, "arquivo_grande");
    assert_eq!(std::fs::read_dir(r.anexos()).map_or(0, |d| d.count()), 0, "nada fica no disco");
}

#[test]
fn baixar_exige_token_e_arquivo_que_existe() {
    let r = Relay::novo();
    let a = subir(&r, MESTRE, "a.txt", "text/plain", b"oi");
    r.get("", &url(&a)).erro(401, "token_invalido");
    r.get(MESTRE, &format!("/arquivos/{}", "x".repeat(24))).erro(404, "arquivo_inexistente");
}

#[test]
fn anexo_vai_numa_mensagem_so_e_e_de_quem_subiu() {
    let r = Relay::novo();
    let (ana, bia) = (r.agente("ana", "ia"), r.agente("bia", "ia"));
    let a = subir(&r, &ana, "p.png", "image/png", PNG);
    let anexar = |token: &str| r.post(token, "/mensagens", json!({ "sala": "geral", "texto": "", "anexos": [a["id"]] }));
    anexar(&bia).erro(400, "anexos_invalidos");
    let mid = anexar(&ana).ok(201)["id"].clone(); // só o anexo, sem texto, vale
    let m = &r.ler(MESTRE, "geral")[0];
    let esperado = json!([{ "id": a["id"], "nome": "p.png", "tipo": "image/png", "tamanho": PNG.len(), "url": a["url"] }]);
    assert_eq!((&m["id"], &m["anexos"]), (&mid, &esperado));
    anexar(&ana).erro(400, "anexos_invalidos");
}

#[test]
fn anexo_de_privada_so_para_os_dois() {
    let r = Relay::novo();
    let (ana, bia, eva) = (r.agente("ana", "ia"), r.agente("bia", "ia"), r.agente("eva", "ia"));
    let a = subir(&r, &ana, "s.txt", "text/plain", b"segredo");
    r.enviar(&ana, json!({ "sala": "geral", "texto": "pra você", "para": "bia", "anexos": [a["id"]] }));
    let info = format!("{}/info", url(&a));
    for token in [&ana, &bia, MESTRE] {
        assert_eq!(r.get(token, &url(&a)).corpo, b"segredo");
        r.get(token, &info).ok(200);
    }
    r.get(&eva, &url(&a)).erro(404, "arquivo_inexistente");
    r.get(&eva, &info).erro(404, "arquivo_inexistente");
}

#[test]
fn apagar_a_mensagem_apaga_o_anexo() {
    let r = Relay::novo();
    let ana = r.agente("ana", "ia");
    let a = subir(&r, &ana, "t.txt", "text/plain", b"tchau");
    let mid = r.enviar(&ana, json!({ "sala": "geral", "texto": "x", "anexos": [a["id"]] }));
    r.apagar(&ana, &format!("/mensagens/{mid}"));
    r.get(MESTRE, &url(&a)).erro(404, "arquivo_inexistente");
    assert_eq!(std::fs::read_dir(r.anexos()).unwrap().count(), 0);
}

#[test]
fn info_sem_o_conteudo() {
    let r = Relay::novo();
    let a = subir(&r, MESTRE, "PLANO.md", "text/markdown", b"# Plano\n");
    let mid = r.enviar(MESTRE, json!({ "sala": "geral", "de": "ana", "texto": "segue", "anexos": [a["id"]] }));
    let info = r.get(MESTRE, &format!("{}/info", url(&a))).ok(200);
    for (chave, valor) in [("nome", json!("PLANO.md")), ("tipo", json!("text/markdown")), ("tamanho", json!(8)), ("msg_id", json!(mid)),
                           ("sala", json!("geral")), ("url", a["url"].clone())] {
        assert_eq!(info[chave], valor, "{chave}");
    }
    r.get(MESTRE, "/arquivos/naoexiste1234567890/info").erro(404, "arquivo_inexistente");
}

#[test]
fn anexos_publicos_da_sala() {
    let r = Relay::novo();
    let anexar = |sala: &str, nome: &str, para: Value| {
        let a = subir(&r, MESTRE, nome, "text/plain", b"x");
        r.enviar(MESTRE, json!({ "sala": sala, "de": "ana", "texto": "segue", "anexos": [a["id"]], "para": para }));
    };
    anexar("geral", "relay_fluxos.py", Value::Null);
    anexar("geral", "print.png", Value::Null);
    anexar("geral", "privado.md", json!("bia"));
    anexar("outra", "de-outra-sala.md", Value::Null);
    subir(&r, MESTRE, "solto.md", "text/plain", b"sem mensagem");
    let nomes = |busca: &str| campo(&r.get(MESTRE, &format!("/arquivos?sala=geral{busca}")).ok(200), "nome");
    assert_eq!(nomes(""), ["print.png", "relay_fluxos.py"], "o mais novo primeiro, sem o privado");
    assert_eq!(nomes("&q=FLUXOS"), ["relay_fluxos.py"]);
    assert_eq!(r.get(MESTRE, "/arquivos?sala=vazia").ok(200), json!([]));
}
