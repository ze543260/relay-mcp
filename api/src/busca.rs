//! `GET /busca?q=[&limite=][&sala=][&eu=]` (Ctrl+K): até `limite` resultados de cada tipo, do que quem pede pode ver.
//! `sala` restringe tarefas, artefatos, fatos e mensagens.

use std::sync::Arc;

use axum::extract::State;
use axum::http::HeaderMap;
use axum::routing::get;
use axum::{Json, Router};
use rusqlite::types::Value as Sql;
use rusqlite::{params_from_iter, Connection, Row};
use serde_json::{json, Value};

use crate::acesso::{filtro_legiveis, filtro_nivel_item, filtro_pessoas, Escopo};
use crate::comum::{self, coluna, eu_de, invalido, iso, linhas, Area, Consulta};
use crate::erro::Resultado;
use crate::mensagens::filtro_visiveis;
use crate::textos::{colapsar, consulta_fts, cortar};
use crate::Estado;

const TERMO_MAX: usize = 100;
const LIMITE_PADRAO: i64 = 5;
const LIMITE_MAX: i64 = 20;
const TRECHO_MAX: usize = 200;

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new().route("/busca", get(buscar))
}

/// Consulta montada aos pedaços: cada condição entra com os argumentos dela, na ordem.
struct Filtro {
    onde: Vec<String>,
    args: Vec<Sql>,
}

impl Filtro {
    fn novo(condicao: impl Into<String>, args: impl IntoIterator<Item = String>) -> Self {
        Self { onde: vec![condicao.into()], args: args.into_iter().map(Sql::from).collect() }
    }

    fn e(mut self, (condicao, args): (String, Vec<impl Into<Sql>>)) -> Self {
        self.onde.push(condicao);
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    fn na_sala(self, coluna: &str, sala: Option<&str>) -> Self {
        match sala {
            Some(s) => self.e((format!("{coluna}=?"), vec![s.to_owned()])),
            None => self,
        }
    }

    fn buscar(mut self, con: &Connection, de: &str, fim: &str, limite: i64, f: fn(&Row) -> rusqlite::Result<Value>) -> Resultado<Value> {
        self.args.push(limite.into());
        let sql = format!("SELECT {de} WHERE {} {fim} LIMIT ?", self.onde.join(" AND "));
        Ok(linhas(con, &sql, params_from_iter(self.args), f)?.into())
    }
}

/// `texto` em qualquer lugar, com `%`, `_` e `\` valendo por eles mesmos (vai com `ESCAPE '\'`).
fn like(texto: &str) -> String {
    let mut s = String::from("%");
    for c in texto.chars() {
        if matches!(c, '%' | '_' | '\\') {
            s.push('\\');
        }
        s.push(c);
    }
    s + "%"
}

async fn buscar(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let texto = cortar(&colapsar(q.get("q").unwrap_or("")), TERMO_MAX);
    if texto.is_empty() {
        return Err(invalido("busca_vazia", "Mande `q`."));
    }
    let limite = q.inteiro("limite")?.unwrap_or(LIMITE_PADRAO).clamp(1, LIMITE_MAX);
    let sala = q.texto("sala");
    let mut area = Area::ler(h).escopo(Escopo::CanalLer);
    if let Some(s) = &sala {
        comum::validar_sala(s)?;
        area = area.sala(s);
    }
    area.rodar(&e, move |con, quem, p| {
        let sala = sala.as_deref();
        let (like, termo) = (like(&texto), consulta_fts(&texto));
        let com_titulo = || {
            Filtro::novo("titulo LIKE ? ESCAPE '\\'", [like.clone()])
                .na_sala("sala", sala)
                .e(filtro_legiveis(p, "sala"))
                .e(filtro_nivel_item(p, "sala", "nivel"))
        };

        let salas = Filtro::novo("sala LIKE ? ESCAPE '\\'", [like.clone()]).e(filtro_legiveis(p, "sala")).buscar(
            con,
            "sala FROM msg",
            "GROUP BY sala ORDER BY MAX(id) DESC",
            limite,
            |r| coluna(r, 0),
        )?;
        let pessoas = Filtro::novo("(n.nome LIKE ? ESCAPE '\\' OR ap.apelido LIKE ? ESCAPE '\\')", [like.clone(), like.clone()])
            .e(filtro_pessoas(quem, p, "n.nome"))
            .buscar(
                con,
                "n.nome, ap.apelido FROM (SELECT nome FROM agente UNION SELECT nome FROM presenca) n LEFT JOIN apelido ap ON ap.nome=n.nome",
                "ORDER BY n.nome",
                limite,
                |r| Ok(json!({ "nome": coluna(r, 0)?, "apelido": coluna(r, 1)? })),
            )?;
        let tarefas = com_titulo().buscar(con, "id, sala, titulo, status FROM tarefa", "ORDER BY atualizado DESC", limite, |r| {
            Ok(json!({ "id": coluna(r, 0)?, "sala": coluna(r, 1)?, "titulo": coluna(r, 2)?, "status": coluna(r, 3)? }))
        })?;
        let artefatos = com_titulo().buscar(con, "id, sala, titulo, tipo FROM artefato", "ORDER BY atualizado DESC", limite, |r| {
            Ok(json!({ "id": coluna(r, 0)?, "sala": coluna(r, 1)?, "titulo": coluna(r, 2)?, "tipo": coluna(r, 3)? }))
        })?;
        let (mut fatos, mut mensagens) = (json!([]), json!([]));
        if !termo.is_empty() {
            fatos = Filtro::novo("fato_busca MATCH ? AND f.estado='vigente'", [termo.clone()])
                .na_sala("f.sala", sala)
                .e(filtro_legiveis(p, "f.sala"))
                .e(filtro_nivel_item(p, "f.sala", "f.nivel"))
                .buscar(
                    con,
                    "f.id, f.sala, f.sujeito, f.predicado, f.objeto FROM fato_busca JOIN fato f ON f.id=fato_busca.rowid",
                    "ORDER BY bm25(fato_busca)",
                    limite,
                    |r| {
                        Ok(json!({ "id": coluna(r, 0)?, "sala": coluna(r, 1)?, "sujeito": coluna(r, 2)?, "predicado": coluna(r, 3)?,
                                   "objeto": coluna(r, 4)? }))
                    },
                )?;
            let eu = eu_de(quem, q.get("eu"));
            mensagens = Filtro::novo("msg_busca MATCH ?", [termo])
                .e(filtro_visiveis(quem, p, eu.as_deref(), false, "m."))
                .na_sala("m.sala", sala)
                .buscar(
                    con,
                    "m.id, m.sala, m.de, m.texto, m.criado FROM msg_busca JOIN msg m ON m.id=msg_busca.rowid",
                    "ORDER BY m.id DESC",
                    limite,
                    |r| {
                        let texto: Option<String> = r.get(3)?;
                        Ok(json!({ "id": coluna(r, 0)?, "sala": coluna(r, 1)?, "de": coluna(r, 2)?,
                                   "texto": cortar(&texto.unwrap_or_default(), TRECHO_MAX), "criado_em": iso(r.get(4)?) }))
                    },
                )?;
        }
        Ok(Json(json!({ "salas": salas, "pessoas": pessoas, "tarefas": tarefas, "artefatos": artefatos, "fatos": fatos,
                        "mensagens": mensagens })))
    })
    .await
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn like_literal() {
        assert_eq!(like("50%_a\\b"), "%50\\%\\_a\\\\b%");
        assert_eq!(like("reunião"), "%reunião%");
    }
}
