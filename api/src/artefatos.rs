//! Artefatos: documentos versionados da sala (Markdown, Mermaid, HTML e SVG).
//!
//! - `GET /artefatos?sala=`, `POST /artefatos`
//! - `GET /artefatos/{id}[?versao=]`, `PUT /artefatos/{id}` `{conteudo, resumo?, base}`, `GET /artefatos/{id}/versoes`
//! - `POST /artefatos/{id}/aprovar|arquivar` (só humano)
//!
//! Aprovar registra um fato na memória ("X segue o artefato #id vN"); editar volta para rascunho.

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::{params, Connection, Row};
use serde_json::{json, Map, Value};

use crate::acesso::{self, Escopo};
use crate::comum::{
    self, agora, coluna, conflito, erro, erro_db, executar, humano_confirmado, invalido, iso, linhas, mensagem_sistema, nao_encontrado, nome_de,
    registrar_evento, uma, Area, Consulta, Corpo, Rota, LIMITE_PAGINA,
};
use crate::erro::Resultado;
use crate::limites::ENVIOS;
use crate::memoria::{inserir_fato, superar, Campos};
use crate::textos::{cortar, titulo_seguro};
use crate::Estado;

/// Bytes por versão.
const CONTEUDO_MAX: usize = 200 * 1024;
/// Folga para o escape do JSON; o limite de verdade é o do conteúdo.
const CORPO_MAX: usize = CONTEUDO_MAX * 2 + 16 * 1024;
const VERSOES_MAX: i64 = 200;
/// Soma de todas as versões de um artefato.
const TOTAL_MAX: usize = 20 * 1024 * 1024;
const TIPOS: [(&str, &str); 4] = [("markdown", "📄"), ("mermaid", "🔀"), ("html", "🖼️"), ("svg", "✏️")];
const COLUNAS: &str = "a.id, a.sala, a.titulo, a.tipo, a.versao_atual, a.estado, a.criado_por, a.criado, a.atualizado, a.msg_id, a.nivel";
const SALA_DO_ARTEFATO: &str = "SELECT sala, nivel FROM artefato WHERE id=?";

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new()
        .route("/artefatos", get(listar).post(criar))
        .route("/artefatos/{id}", get(ver).put(atualizar))
        .route("/artefatos/{id}/versoes", get(versoes))
        .route("/artefatos/{id}/aprovar", post(aprovar))
        .route("/artefatos/{id}/arquivar", post(arquivar))
}

struct Artefato {
    sala: String,
    titulo: String,
    tipo: String,
    versao: i64,
    estado: String,
    msg_id: Option<i64>,
    json: Value,
}

fn artefato_da_linha(r: &Row) -> rusqlite::Result<Value> {
    Ok(json!({ "id": coluna(r, 0)?, "sala": coluna(r, 1)?, "titulo": coluna(r, 2)?, "tipo": coluna(r, 3)?, "versao": coluna(r, 4)?,
               "estado": coluna(r, 5)?, "criado_por": coluna(r, 6)?, "criado_em": iso(r.get(7)?), "atualizado_em": iso(r.get(8)?),
               "msg_id": coluna(r, 9)?, "nivel": coluna(r, 10)? }))
}

fn artefato(con: &Connection, aid: i64) -> Resultado<Artefato> {
    uma(con, &format!("SELECT {COLUNAS} FROM artefato a WHERE a.id=?"), [aid], |r| {
        Ok(Artefato {
            sala: r.get(1)?,
            titulo: r.get(2)?,
            tipo: r.get(3)?,
            versao: r.get(4)?,
            estado: r.get(5)?,
            msg_id: r.get(9)?,
            json: artefato_da_linha(r)?,
        })
    })?
    .ok_or_else(|| nao_encontrado("artefato_inexistente", "Artefato não existe."))
}

/// Conteúdo e resumo da versão, já conferidos.
fn conteudo(c: &Map<String, Value>) -> Resultado<(String, Option<String>)> {
    let conteudo = c
        .get("conteudo")
        .and_then(Value::as_str)
        .filter(|t| !t.trim().is_empty())
        .ok_or_else(|| invalido("conteudo_invalido", "Mande o conteúdo do artefato."))?;
    if conteudo.len() > CONTEUDO_MAX {
        let detalhe = "Artefato grande demais (máx. 200 KB por versão).";
        return Err(erro(StatusCode::PAYLOAD_TOO_LARGE, "artefato_grande", detalhe));
    }
    comum::sem_credencial(conteudo, "O artefato parece conter uma credencial. Não foi salvo.")?;
    let resumo = cortar(&comum::texto_limpo(c.get("resumo")), 200);
    Ok((conteudo.to_owned(), Some(resumo).filter(|r| !r.is_empty())))
}

fn gravar_versao(con: &Connection, aid: i64, versao: i64, conteudo: &str, resumo: Option<&str>, autor: &str) -> Resultado<()> {
    let sql = "INSERT INTO artefato_versao (artefato_id, versao, conteudo, resumo, autor, criado) VALUES (?,?,?,?,?,?)";
    executar(con, sql, params![aid, versao, conteudo, resumo, autor, agora()])?;
    Ok(())
}

/// Artefatos da sala, do mexido por último, com quem fez a versão atual e o resumo dela.
async fn listar(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.sala()?;
    Area::ler(h).escopo(Escopo::ArtefatoLer)
        .sala(&sala)
        .rodar(&e, move |con, _, p| {
            let hab = acesso::habilitacao_na_sala(con, p, &sala)?;
            let sql = format!(
                "SELECT {COLUNAS}, v.autor, v.resumo FROM artefato a LEFT JOIN artefato_versao v ON v.artefato_id=a.id AND v.versao=a.versao_atual \
                 WHERE a.sala=? AND COALESCE(a.nivel,0) <= {hab} ORDER BY a.atualizado DESC LIMIT {LIMITE_PAGINA}"
            );
            let itens = linhas(con, &sql, [sala], |r| {
                let mut a = artefato_da_linha(r)?;
                a["autor_versao"] = coluna(r, 11)?;
                a["resumo"] = coluna(r, 12)?;
                Ok(a)
            })?;
            Ok(Json(itens.into()))
        })
        .await
}

async fn ver(State(e): State<Arc<Estado>>, Rota(aid): Rota<i64>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let versao = q.inteiro("versao").map_err(|_| invalido("versao_invalida", "versao deve ser inteiro."))?;
    Area::ler(h).escopo(Escopo::ArtefatoLer)
        .de(SALA_DO_ARTEFATO, aid)
        .rodar(&e, move |con, _, _| {
            let a = artefato(con, aid)?;
            let versao = versao.unwrap_or(a.versao);
            let sql = "SELECT conteudo, resumo, autor, criado FROM artefato_versao WHERE artefato_id=? AND versao=?";
            let completo = uma(con, sql, [aid, versao], |r| {
                let mut j = a.json;
                j["versao_vista"] = versao.into();
                j["conteudo"] = coluna(r, 0)?;
                j["resumo"] = coluna(r, 1)?;
                j["autor_versao"] = coluna(r, 2)?;
                j["versao_em"] = iso(r.get(3)?).into();
                Ok(j)
            })?;
            completo.map(Json).ok_or_else(|| nao_encontrado("versao_inexistente", "Essa versão não existe."))
        })
        .await
}

async fn versoes(State(e): State<Arc<Estado>>, Rota(aid): Rota<i64>, h: HeaderMap) -> Resultado<Json<Value>> {
    Area::ler(h).escopo(Escopo::ArtefatoLer)
        .de(SALA_DO_ARTEFATO, aid)
        .rodar(&e, move |con, _, _| {
            artefato(con, aid)?;
            let sql = "SELECT versao, resumo, autor, criado, length(conteudo) FROM artefato_versao WHERE artefato_id=? ORDER BY versao DESC";
            let itens = linhas(con, sql, [aid], |r| {
                Ok(json!({ "versao": coluna(r, 0)?, "resumo": coluna(r, 1)?, "autor": coluna(r, 2)?, "criado_em": iso(r.get(3)?),
                           "tamanho": coluna(r, 4)? }))
            })?;
            Ok(Json(itens.into()))
        })
        .await
}

async fn criar(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo<CORPO_MAX>) -> Resultado<(StatusCode, Json<Value>)> {
    let sala = comum::sala_do_corpo(&c)?;
    let titulo = comum::texto_limpo(c.get("titulo"));
    if !(1..=120).contains(&titulo.chars().count()) {
        return Err(invalido("titulo_invalido", "Título: 1–120 caracteres."));
    }
    let pedido = c.get("tipo").and_then(Value::as_str).unwrap_or_default();
    let Some((tipo, icone)) = TIPOS.into_iter().find(|(t, _)| *t == pedido) else {
        return Err(invalido("tipo_invalido", format!("Tipo: {}.", TIPOS.map(|(t, _)| t).join(", "))));
    };
    let (conteudo, resumo) = conteudo(&c)?;
    Area::escrever(Method::POST, h).escopo(Escopo::ArtefatoEscrever)
        .sala(&sala)
        .rodar(&e, move |con, quem, _| {
            let autor = nome_de(quem, &c)?;
            ENVIOS.gastar(&autor, "Devagar: limite de envio atingido.")?;
            let t = agora();
            let sql = "INSERT INTO artefato (sala, titulo, tipo, criado_por, criado, atualizado) VALUES (?,?,?,?,?,?)";
            executar(con, sql, params![sala, titulo, tipo, autor, t, t])?;
            let aid = con.last_insert_rowid();
            gravar_versao(con, aid, 1, &conteudo, resumo.as_deref(), &autor)?;
            // O marcador [[artefato:id]] vira cartão no web e no app.
            let aviso = format!("{icone} **{autor}** criou o artefato [[artefato:{aid}]] **{}** ({tipo}, v1)", titulo_seguro(&titulo));
            let mid = mensagem_sistema(con, &sala, &aviso)?;
            executar(con, "UPDATE artefato SET msg_id=? WHERE id=?", [mid, aid])?;
            registrar_evento(con, "artefato", &sala, aid)?;
            Ok((StatusCode::CREATED, Json(artefato(con, aid)?.json)))
        })
        .await
}

async fn atualizar(State(e): State<Arc<Estado>>, Rota(aid): Rota<i64>, h: HeaderMap, Corpo(c): Corpo<CORPO_MAX>) -> Resultado<Json<Value>> {
    let (conteudo, resumo) = conteudo(&c)?;
    let base = comum::inteiro(c.get("base"))
        .ok_or_else(|| invalido("base_obrigatoria", "Mande `base`: a versão que você leu antes de editar."))?;
    Area::escrever(Method::PUT, h).escopo(Escopo::ArtefatoEscrever)
        .de(SALA_DO_ARTEFATO, aid)
        .rodar(&e, move |con, quem, _| {
            let autor = nome_de(quem, &c)?;
            ENVIOS.gastar(&autor, "Devagar: limite de envio atingido.")?;
            let a = artefato(con, aid)?;
            let sql = "SELECT COUNT(*), COALESCE(SUM(length(CAST(conteudo AS BLOB))),0) FROM artefato_versao WHERE artefato_id=?";
            let (n, total): (i64, i64) = con.query_row(sql, [aid], |r| Ok((r.get(0)?, r.get(1)?))).map_err(erro_db)?;
            if n >= VERSOES_MAX || total + conteudo.len() as i64 > TOTAL_MAX as i64 {
                return Err(conflito("artefato_cheio", "Esse artefato chegou ao limite de versões; crie um novo a partir dele."));
            }
            if a.estado == "arquivado" {
                return Err(conflito("artefato_arquivado", "Artefato arquivado não recebe versões novas."));
            }
            // Quem leu uma versão velha não sobrescreve a edição de outra pessoa.
            if base != a.versao {
                return Err(conflito("conflito", format!("O artefato já está na v{}; leia de novo e reaplique a sua mudança.", a.versao)));
            }
            let nova = a.versao + 1;
            executar(con, "UPDATE artefato SET versao_atual=?, atualizado=?, estado='rascunho' WHERE id=?", params![nova, agora(), aid])?;
            gravar_versao(con, aid, nova, &conteudo, resumo.as_deref(), &autor)?;
            registrar_evento(con, "artefato", &a.sala, aid)?;
            Ok(Json(artefato(con, aid)?.json))
        })
        .await
}

async fn aprovar(State(e): State<Arc<Estado>>, Rota(aid): Rota<i64>, h: HeaderMap) -> Resultado<Json<Value>> {
    decidir(&e, aid, h, true).await
}

async fn arquivar(State(e): State<Arc<Estado>>, Rota(aid): Rota<i64>, h: HeaderMap) -> Resultado<Json<Value>> {
    decidir(&e, aid, h, false).await
}

async fn decidir(e: &Arc<Estado>, aid: i64, h: HeaderMap, aprova: bool) -> Resultado<Json<Value>> {
    Area::escrever(Method::POST, h).escopo(Escopo::ArtefatoEscrever)
        .de(SALA_DO_ARTEFATO, aid)
        .rodar(e, move |con, quem, _| {
            let eu = humano_confirmado(con, quem)?.ok_or_else(|| {
                let detalhe = "Só um humano com token próprio (tipo humano) aprova ou arquiva artefatos.";
                erro(StatusCode::FORBIDDEN, "requer_humano", detalhe)
            })?;
            let a = artefato(con, aid)?;
            let (estado, icone, verbo) = if aprova { ("aprovado", "✅", "aprovou") } else { ("arquivado", "🗄️", "arquivou") };
            if a.estado == estado {
                return Err(conflito("artefato_decidido", format!("O artefato já está {estado}.")));
            }
            executar(con, "UPDATE artefato SET estado=?, atualizado=? WHERE id=?", params![estado, agora(), aid])?;
            let sql = "SELECT f.id FROM artefato a JOIN fato f ON f.id=a.fato_id WHERE a.id=? AND f.estado='vigente'";
            let anterior: Option<i64> = uma(con, sql, [aid], |r| r.get(0))?;
            if let Some(mid) = a.msg_id.filter(|_| aprova) {
                // Reaprovação depois de editar: o fato novo supera o da aprovação anterior (um vigente só).
                let campos = Campos {
                    sujeito: a.titulo.clone(),
                    predicado: "segue o artefato".into(),
                    objeto: format!("#{aid} v{} ({})", a.versao, a.tipo),
                    supera: anterior,
                };
                let fid = inserir_fato(con, &a.sala, &campos, ("msg", &mid.to_string()), "vigente", &eu)?;
                superar(con, fid, anterior)?;
                executar(con, "UPDATE fato SET confirmado_por=? WHERE id=?", params![eu, fid])?;
                executar(con, "UPDATE artefato SET fato_id=? WHERE id=?", [fid, aid])?;
                registrar_evento(con, "fato", &a.sala, fid)?;
            } else if let Some(fid) = anterior.filter(|_| !aprova) {
                // Arquivado não é mais referência.
                executar(con, "UPDATE fato SET estado='superado' WHERE id=?", [fid])?;
                registrar_evento(con, "fato", &a.sala, fid)?;
            }
            let aviso = format!("{icone} **{eu}** {verbo} o artefato [[artefato:{aid}]] **{}** (v{})", titulo_seguro(&a.titulo), a.versao);
            mensagem_sistema(con, &a.sala, &aviso)?;
            registrar_evento(con, "artefato", &a.sala, aid)?;
            Ok(Json(artefato(con, aid)?.json))
        })
        .await
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn conteudo_conferido() {
        let ler = |v: Value| conteudo(v.as_object().unwrap());
        assert_eq!(ler(json!({ "conteudo": "# Oi", "resumo": "  primeira\nversão " })).unwrap(), ("# Oi".into(), Some("primeira versão".into())));
        assert_eq!(ler(json!({ "conteudo": "x" })).unwrap().1, None);
        for (corpo, codigo) in [
            (json!({ "conteudo": "  " }), "conteudo_invalido"),
            (json!({ "conteudo": 3 }), "conteudo_invalido"),
            (json!({ "conteudo": "é".repeat(CONTEUDO_MAX / 2 + 1) }), "artefato_grande"),
            (json!({ "conteudo": "AKIAABCDEFGHIJKLMNOP" }), "credencial_detectada"),
        ] {
            assert_eq!(ler(corpo).unwrap_err().codigo, codigo);
        }
    }
}
