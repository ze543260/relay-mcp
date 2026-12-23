//! Documentos versionados: criar, editar sem atropelar ninguém, aprovar e arquivar.

use serde_json::{json, Value};

use crate::base::{campo, id, Relay, MESTRE};

fn criar(r: &Relay, token: &str) -> i64 {
    let corpo = json!({ "sala": "geral", "titulo": "Plano", "tipo": "markdown", "conteudo": "# v1", "resumo": "começo" });
    id(&r.post(token, "/artefatos", corpo).ok(201))
}

#[test]
fn versoes_e_conflito() {
    let r = Relay::novo();
    let (ana, bia) = (r.agente("ana", "ia"), r.agente("bia", "ia"));
    let aid = criar(&r, &ana);
    let rota = format!("/artefatos/{aid}");
    let editar = |conteudo: &str, base: Value| r.put(&bia, &rota, json!({ "conteudo": conteudo, "base": base }));
    editar("# x", Value::Null).erro(400, "base_obrigatoria");
    assert_eq!(editar("# v2", json!(1)).ok(200)["versao"], 2);
    editar("# por cima", json!(1)).erro(409, "conflito");
    let atual = r.get(MESTRE, &rota).ok(200);
    assert_eq!((&atual["conteudo"], &atual["autor_versao"], &atual["criado_por"]), (&json!("# v2"), &json!("bia"), &json!("ana")));
    let antiga = r.get(MESTRE, &format!("{rota}?versao=1")).ok(200);
    assert_eq!((&antiga["conteudo"], &antiga["resumo"], &antiga["versao_vista"]), (&json!("# v1"), &json!("começo"), &json!(1)));
    assert_eq!(campo(&r.get(MESTRE, &format!("{rota}/versoes")).ok(200), "versao"), [2, 1]);
    r.get(MESTRE, &format!("{rota}?versao=9")).erro(404, "versao_inexistente");
    r.get(MESTRE, "/artefatos/999").erro(404, "artefato_inexistente");
    assert!(r.ler(MESTRE, "geral")[0]["texto"].as_str().unwrap().contains(&format!("[[artefato:{aid}]]")));
}

#[test]
fn recusados() {
    let r = Relay::novo();
    for (campo, valor, status, codigo) in [
        ("titulo", json!(""), 400, "titulo_invalido"),
        ("tipo", json!("word"), 400, "tipo_invalido"),
        ("conteudo", json!("  "), 400, "conteudo_invalido"),
        ("conteudo", json!("x".repeat(200 * 1024 + 1)), 413, "artefato_grande"),
        ("conteudo", json!(format!("ghp_{}", "a".repeat(36))), 422, "credencial_detectada"),
    ] {
        let mut corpo = json!({ "sala": "geral", "de": "ana", "titulo": "Plano", "tipo": "markdown", "conteudo": "# x" });
        corpo[campo] = valor;
        r.post(MESTRE, "/artefatos", corpo).erro(status, codigo);
    }
}

#[test]
fn aprovar_vira_memoria_e_arquivar_tira() {
    let r = Relay::novo();
    let (ana, bot) = (r.agente("ana", "humano"), r.agente("bot", "ia"));
    let aid = criar(&r, &bot);
    let decidir = |token: &str, acao: &str| r.post(token, &format!("/artefatos/{aid}/{acao}"), json!({}));
    let memoria = || campo(&r.get(MESTRE, "/fatos?sala=geral").ok(200), "objeto");
    decidir(&bot, "aprovar").erro(403, "requer_humano");
    decidir(MESTRE, "aprovar").erro(403, "requer_humano");
    assert_eq!(decidir(&ana, "aprovar").ok(200)["estado"], "aprovado");
    decidir(&ana, "aprovar").erro(409, "artefato_decidido");
    assert_eq!(memoria(), [json!(format!("#{aid} v1 (markdown)"))]);
    // Editar volta para rascunho; aprovar de novo troca o fato, sem deixar dois vigentes.
    let editado = r.put(&bot, &format!("/artefatos/{aid}"), json!({ "conteudo": "# v2", "base": 1 })).ok(200);
    assert_eq!(editado["estado"], "rascunho");
    decidir(&ana, "aprovar").ok(200);
    assert_eq!(memoria(), [json!(format!("#{aid} v2 (markdown)"))]);
    decidir(&ana, "arquivar").ok(200);
    assert!(memoria().is_empty());
    r.put(&bot, &format!("/artefatos/{aid}"), json!({ "conteudo": "# v3", "base": 2 })).erro(409, "artefato_arquivado");
}
