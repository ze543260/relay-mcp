//! O programa em si: subir, parar, o web que ele serve e os comandos de manutenção.

use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::json;

use crate::base::{comando, Relay, MESTRE};

fn recusa(c: &mut Command) -> String {
    let saida = c.output().unwrap();
    assert!(!saida.status.success());
    String::from_utf8(saida.stderr).unwrap()
}

#[test]
fn sem_token_so_escuta_na_propria_maquina() {
    let pasta = tempfile::tempdir().unwrap();
    let motivo = recusa(comando(pasta.path()).env_remove("RELAY_TOKEN").args(["--host", "0.0.0.0", "--porta", "0"]));
    assert!(motivo.contains("RELAY_TOKEN"), "{motivo}");
}

#[test]
fn configuracao_errada_diz_o_que_e() {
    let pasta = tempfile::tempdir().unwrap();
    let motivo = recusa(comando(pasta.path()).env("RELAY_ARQUIVO_MAX_MB", "muito").args(["--porta", "0"]));
    assert!(motivo.contains("RELAY_ARQUIVO_MAX_MB"), "{motivo}");
    let motivo = recusa(comando(pasta.path()).env("RELAY_API_ENDERECO", "localhost"));
    assert!(motivo.contains("RELAY_API_ENDERECO"), "{motivo}");
}

#[test]
fn para_logo_e_os_dados_ficam() {
    let mut r = Relay::novo();
    r.mensagem("geral", "ana", "guardada");
    let _aberta = r.sse(MESTRE, "/mensagens/stream?sala=geral", &[]);
    let inicio = Instant::now();
    assert!(r.parar().success());
    assert!(inicio.elapsed() < Duration::from_secs(10), "uma conexão aberta não pode segurar a parada: {:?}", inicio.elapsed());
    let pasta = std::mem::replace(&mut r.pasta, tempfile::tempdir().unwrap());
    let r = Relay::na_pasta(pasta, &[]);
    assert_eq!(r.ler(MESTRE, "geral")[0]["texto"], "guardada");
}

#[test]
fn saude() {
    let r = Relay::novo();
    let porta = r.porta.to_string();
    assert_eq!(r.get("", "/chamadas/saude").ok(200)["ok"], true);
    r.comando(&["--porta", &porta, "saude"]);
    // Nada escuta na porta 1.
    recusa(comando(r.pasta.path()).args(["--porta", "1", "saude"]));
}

#[test]
fn copia_com_o_servidor_no_ar() {
    let r = Relay::novo();
    r.mensagem("geral", "ana", "na cópia");
    let mut processo = comando(r.pasta.path()).arg("backup").stdout(Stdio::piped()).spawn().unwrap();
    let mut copia = Vec::new();
    processo.stdout.take().unwrap().read_to_end(&mut copia).unwrap();
    assert!(processo.wait().unwrap().success());

    let restaurada = tempfile::tempdir().unwrap();
    let mut tar = Command::new("tar").args(["-xzf", "-", "-C"]).arg(restaurada.path()).stdin(Stdio::piped()).spawn().unwrap();
    tar.stdin.take().unwrap().write_all(&copia).unwrap();
    assert!(tar.wait().unwrap().success());
    assert_eq!(Relay::na_pasta(restaurada, &[]).ler(MESTRE, "geral")[0]["texto"], "na cópia");
}

#[test]
fn web_no_mesmo_endereco() {
    let r = Relay::novo();
    assert!(r.get("", "/").texto().contains("<html"), "sem build, o painel simples");

    let web = r.pasta.path().join("web");
    std::fs::create_dir_all(web.join("assets")).unwrap();
    std::fs::write(web.join("index.html"), "<!doctype html><title>app</title>").unwrap();
    std::fs::write(web.join("assets/app-1.js"), "js").unwrap();
    for rota in ["/", "/entrar", "/s/geral"] {
        let pagina = r.get("", rota);
        assert!(pagina.texto().contains("<title>app"), "{rota}");
        assert!(pagina.cabecalho("Content-Security-Policy").contains("frame-ancestors 'none'"));
        assert_eq!(pagina.cabecalho("Cache-Control"), "no-cache");
    }
    assert!(r.get("", "/assets/app-1.js").cabecalho("Cache-Control").contains("immutable"));
    r.get("", "/../relay.sqlite").erro(404, "rota");
    r.get("", "/nada.js").erro(404, "rota");
    r.pedir("", "PUT", "/", Some(json!({}))).erro(404, "rota");
}
