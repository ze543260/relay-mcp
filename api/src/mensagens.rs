//! Mensagens, leituras, "digitando" e tempo real (docs/PLANO-FASE0.md, seção 6.2), com a regra de canal do acesso.rs.
//!
//! - `GET  /salas`                       → salas com total, última, não lidas e menções
//! - `GET  /mensagens?sala=&depois=&espera=` → leitura e espera longa (cursor no servidor sem `depois`)
//! - `GET  /mensagens/historico`         → página para trás (`antes`, `limite`)
//! - `GET  /mensagens/busca`             → FTS (`q`, `sala?`, `antes`, `limite`)
//! - `GET  /mensagens/{id}/contexto`     → a mensagem e `n` antes/depois
//! - `GET  /mensagens/stream`            → SSE (`sala` ou `*`, `Last-Event-ID`)
//! - `POST /mensagens`, `PATCH|DELETE /mensagens/{id}`
//! - `POST /digitando`, `GET|POST /leituras`

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::sse::{Event, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use regex::Regex;
use rusqlite::types::Value as Sql;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use serde_json::{json, Map, Value};

use crate::acesso::{self, Perfil};
use crate::auth::{self, Quem};
use crate::comum::{self, agora, com_quem, erro, erro_db, eu_de, iso, no_banco, nome_de, ou_nada, Consulta, Corpo, LIMITE_PAGINA};
use crate::erro::Resultado;
use crate::limites::{AUDIOS, ENVIOS};
use crate::tempo_real::TempoReal;
use crate::textos::consulta_fts;
use crate::{presenca, Estado};

const ESPERA_MAX: f64 = 300.0;
const LOTE: i64 = 200;
const SSE_VIDA: Duration = Duration::from_secs(1800);
const SSE_PING: Duration = Duration::from_secs(15);
const COLUNAS: &str = "id, de, para, texto, criado, client_id, reply_to, editado, transcrevendo";

static ID_ARQUIVO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w-]{16,64}$").expect("regex de anexo"));

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new()
        .route("/salas", get(salas))
        .route("/mensagens", get(mensagens).post(postar))
        .route("/mensagens/historico", get(historico))
        .route("/mensagens/busca", get(buscar))
        .route("/mensagens/stream", get(stream))
        .route("/mensagens/{id}/contexto", get(contexto))
        .route("/mensagens/{id}", patch(editar).delete(apagar))
        .route("/digitando", post(digitando))
        .route("/leituras", get(leituras).post(marcar_leitura))
}

// ---------- consultas ----------

fn msg_da_linha(r: &Row, base: usize) -> rusqlite::Result<Map<String, Value>> {
    let id: i64 = r.get(base)?;
    let criado: f64 = r.get(base + 4)?;
    let mut m = Map::new();
    m.insert("id".into(), json!(id));
    m.insert("de".into(), json!(r.get::<_, Option<String>>(base + 1)?));
    m.insert("para".into(), json!(r.get::<_, Option<String>>(base + 2)?));
    m.insert("texto".into(), json!(r.get::<_, Option<String>>(base + 3)?));
    m.insert("criado".into(), json!(criado));
    m.insert("criado_em".into(), json!(iso(criado)));
    if let Some(e) = r.get::<_, Option<f64>>(base + 7)?.filter(|e| *e != 0.0) {
        m.insert("editado".into(), json!(e));
    }
    if let Some(c) = r.get::<_, Option<String>>(base + 5)?.filter(|c| !c.is_empty()) {
        m.insert("client_id".into(), json!(c));
    }
    if let Some(rt) = r.get::<_, Option<i64>>(base + 6)?.filter(|r| *r != 0) {
        m.insert("reply_to".into(), json!(rt));
    }
    if let Some(tr) = r.get::<_, Option<i64>>(base + 8)? {
        m.insert("transcrevendo".into(), json!(tr != 0));
    }
    Ok(m)
}

/// Preenche `anexos` (com `duracao_ms`/`waveform` quando houver) e `pedido_audio` numa consulta cada.
fn com_anexos(con: &Connection, msgs: &mut [Map<String, Value>]) -> Resultado<()> {
    if msgs.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = msgs.iter().filter_map(|m| m["id"].as_i64()).collect();
    let marcas = vec!["?"; ids.len()].join(",");
    let mut st = con
        .prepare(&format!("SELECT id, nome, tipo, tamanho, msg_id, duracao_ms, waveform FROM arquivo WHERE msg_id IN ({marcas}) ORDER BY criado"))
        .map_err(erro_db)?;
    let mut por_msg: HashMap<i64, Vec<Value>> = HashMap::new();
    let linhas = st
        .query_map(params_from_iter(&ids), |r| {
            let aid: String = r.get(0)?;
            let mut obj = Map::new();
            obj.insert("id".into(), json!(aid));
            obj.insert("nome".into(), json!(r.get::<_, Option<String>>(1)?));
            obj.insert("tipo".into(), json!(r.get::<_, Option<String>>(2)?));
            obj.insert("tamanho".into(), json!(r.get::<_, Option<i64>>(3)?));
            obj.insert("url".into(), json!(format!("/arquivos/{aid}")));
            crate::arquivos::inserir_campos_audio(&mut obj, r.get(5)?, r.get::<_, Option<String>>(6)?.as_deref());
            Ok((r.get::<_, i64>(4)?, Value::Object(obj)))
        })
        .map_err(erro_db)?;
    for l in linhas {
        let (mid, a) = l.map_err(erro_db)?;
        por_msg.entry(mid).or_default().push(a);
    }
    for m in msgs.iter_mut() {
        if let Some(a) = m["id"].as_i64().and_then(|i| por_msg.remove(&i)) {
            m.insert("anexos".into(), Value::Array(a));
        }
    }
    crate::pedidos::com_pedidos_audio(con, msgs)
}

/// Mensagens que `eu` pode ver: públicas, as minhas e as para mim; admin com `todas` vê as privadas alheias. Canal que não
/// leio fica de fora sempre (só o mestre passa).
pub fn filtro_visiveis(quem: &Quem, p: &Perfil, eu: Option<&str>, todas: bool, t: &str) -> (String, Vec<Sql>) {
    let (canal, args_canal) = acesso::filtro_legiveis(p, &format!("{t}sala"));
    let args_canal: Vec<Sql> = args_canal.into_iter().map(Sql::from).collect();
    if quem.admin && todas {
        return (canal, args_canal);
    }
    let eu_sql = eu.map_or(Sql::Null, |e| Sql::from(e.to_owned()));
    let mut args = vec![eu_sql.clone(), eu_sql.clone(), eu_sql];
    args.extend(args_canal);
    // Pedido retido para este agente (pedidos.rs) só aparece depois que o dono aprovar.
    (format!("({t}para IS NULL OR {t}para=? OR {t}de=?) AND {t}id {} AND {canal}", crate::pedidos::SQL_RETIDAS), args)
}

#[allow(clippy::too_many_arguments)]
fn ler(con: &Connection, quem: &Quem, p: &Perfil, sala: &str, eu: Option<&str>, todas: bool, depois: i64, sem_minhas: bool)
    -> Resultado<Vec<Map<String, Value>>> {
    let (filtro, mut args) = filtro_visiveis(quem, p, eu, todas, "");
    let extra = if sem_minhas { " AND de IS NOT ?" } else { "" };
    let geral = sala == "*";
    let sql = if geral {
        format!("SELECT {COLUNAS}, sala FROM msg WHERE id>? AND {filtro}{extra} ORDER BY id LIMIT {LOTE}")
    } else {
        format!("SELECT {COLUNAS} FROM msg WHERE sala=? AND id>? AND {filtro}{extra} ORDER BY id LIMIT {LOTE}")
    };
    let mut todos: Vec<Sql> = if geral { vec![depois.into()] } else { vec![sala.to_owned().into(), depois.into()] };
    todos.append(&mut args);
    if sem_minhas {
        todos.push(eu.map_or(Sql::Null, |e| Sql::from(e.to_owned())));
    }
    let mut st = con.prepare(&sql).map_err(erro_db)?;
    let mut msgs = st
        .query_map(params_from_iter(todos), |r| {
            let mut m = msg_da_linha(r, 0)?;
            if geral {
                m.insert("sala".into(), json!(r.get::<_, Option<String>>(9)?));
            }
            Ok(m)
        })
        .map_err(erro_db)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(erro_db)?;
    com_anexos(con, &mut msgs)?;
    Ok(msgs)
}

/// Só avança (nunca volta). `true` se mudou (para avisar o SSE).
fn registrar_leitura(con: &Connection, nome: Option<&str>, sala: &str, ultimo: i64) -> Resultado<bool> {
    let Some(nome) = nome.filter(|n| *n != "relay") else { return Ok(false) };
    if ultimo <= 0 {
        return Ok(false);
    }
    let atual: Option<i64> = con
        .query_row("SELECT ultimo_id FROM leitura WHERE nome=? AND sala=?", params![nome, sala], |r| r.get(0))
        .optional()
        .map_err(erro_db)?;
    if atual.is_some_and(|a| a >= ultimo) {
        return Ok(false);
    }
    con.execute(
        "INSERT INTO leitura VALUES (?,?,?,?) ON CONFLICT(nome, sala) DO UPDATE SET ultimo_id=excluded.ultimo_id, quando=excluded.quando",
        params![nome, sala, ultimo, agora()],
    )
    .map_err(erro_db)?;
    comum::registrar_evento(con, "leitura", sala, ultimo)?;
    Ok(true)
}

/// `@nome` com fronteira (`@ana` não é `@ana2`), sem diferenciar maiúsculas.
pub fn menciona(texto: &str, nomes: &[String]) -> bool {
    let baixo = texto.to_lowercase();
    nomes.iter().any(|n| {
        let alvo = format!("@{}", n.to_lowercase());
        baixo.match_indices(&alvo).any(|(i, _)| {
            baixo[i + alvo.len()..].chars().next().is_none_or(|c| !(c.is_alphanumeric() || matches!(c, '_' | '.' | '-')))
        })
    })
}

fn nao_lidas(con: &Connection, quem: &Quem, p: &Perfil, eu: &str) -> Resultado<HashMap<String, (i64, i64)>> {
    let (filtro, args) = filtro_visiveis(quem, p, Some(eu), false, "m.");
    let apelido: Option<String> =
        con.query_row("SELECT apelido FROM apelido WHERE nome=?", [eu], |r| r.get(0)).optional().map_err(erro_db)?;
    let nomes: Vec<String> = std::iter::once(eu.to_owned()).chain(apelido).collect();
    let marcas: Vec<Sql> = nomes.iter().map(|n| Sql::from(format!("%@{n}%"))).collect();
    let talvez = vec!["m.texto LIKE ?"; marcas.len()].join(" OR ");
    let mut todos: Vec<Sql> = vec![eu.to_owned().into()];
    todos.extend(marcas);
    todos.push(eu.to_owned().into());
    todos.push(eu.to_owned().into());
    todos.extend(args);
    let mut st = con
        .prepare(&format!(
            "SELECT m.sala, m.para=?, CASE WHEN {talvez} THEN m.texto END FROM msg m \
             LEFT JOIN leitura l ON l.nome=? AND l.sala=m.sala \
             WHERE m.id>COALESCE(l.ultimo_id, 0) AND m.de IS NOT ? AND {filtro}"
        ))
        .map_err(erro_db)?;
    let mut contagem: HashMap<String, (i64, i64)> = HashMap::new();
    let linhas = st
        .query_map(params_from_iter(todos), |r| {
            Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<bool>>(1)?, r.get::<_, Option<String>>(2)?))
        })
        .map_err(erro_db)?;
    for l in linhas {
        let (sala, privada, texto) = l.map_err(erro_db)?;
        let Some(sala) = sala else { continue };
        let c = contagem.entry(sala).or_insert((0, 0));
        c.0 += 1;
        if privada.unwrap_or(false) || texto.is_some_and(|t| menciona(&t, &nomes)) {
            c.1 += 1;
        }
    }
    Ok(contagem)
}

// ---------- leitura ----------

async fn salas(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    com_quem(&e, h, Method::GET, move |con, quem, p| {
        p.exigir(acesso::Escopo::CanalLer)?;
        let (so_canais, args) = acesso::filtro_legiveis(&p, "sala");
        let mut st = con
            .prepare(&format!(
                "SELECT sala, COUNT(*), MAX(criado), MAX(id), GROUP_CONCAT(DISTINCT CASE WHEN de != 'relay' THEN de END) \
                 FROM msg WHERE {so_canais} GROUP BY sala ORDER BY MAX(id) DESC"
            ))
            .map_err(erro_db)?;
        type Linha = (Option<String>, i64, Option<f64>, Option<i64>, Option<String>);
        let linhas: Vec<Linha> = st
            .query_map(params_from_iter(args), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .map_err(erro_db)?
            .collect::<rusqlite::Result<_>>()
            .map_err(erro_db)?;
        let mut canais: HashMap<String, (i64, String, String, String)> = HashMap::new();
        let mut st = con.prepare("SELECT id, titulo, estado, sala, canal FROM reuniao WHERE canal IS NOT NULL").map_err(erro_db)?;
        for l in st
            .query_map([], |r| Ok((r.get::<_, String>(4)?, (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))))
            .map_err(erro_db)?
        {
            let (c, v) = l.map_err(erro_db)?;
            canais.insert(c, v);
        }
        let mut dados: HashMap<String, (String, String, bool)> = HashMap::new();
        let mut st = con.prepare("SELECT nome, espaco, tipo, arquivado IS NOT NULL FROM canal").map_err(erro_db)?;
        for l in st.query_map([], |r| Ok((r.get::<_, String>(0)?, (r.get(1)?, r.get(2)?, r.get(3)?)))).map_err(erro_db)? {
            let (c, v) = l.map_err(erro_db)?;
            dados.insert(c, v);
        }
        let eu = eu_de(&quem, q.get("eu"));
        let contagem = match &eu {
            Some(eu) => nao_lidas(con, &quem, &p, eu)?,
            None => HashMap::new(),
        };
        let mut saida = Vec::new();
        for (sala, total, ultima, ultimo_id, agentes) in linhas {
            let agentes: Vec<&str> = agentes.as_deref().unwrap_or("").split(',').filter(|x| !x.is_empty()).collect();
            let mut item = json!({ "sala": sala, "total": total, "ultima": ultima, "ultimo_id": ultimo_id, "agentes": agentes });
            if eu.is_some() {
                let (n, m) = sala.as_ref().and_then(|s| contagem.get(s)).copied().unwrap_or((0, 0));
                item["nao_lidas"] = json!(n);
                item["mencoes"] = json!(m);
            }
            if let Some((espaco, tipo, arquivada)) = sala.as_ref().and_then(|s| dados.get(s)) {
                item["titulo"] = json!(crate::canais::titulo_canal(sala.as_deref().unwrap_or(""), espaco));
                item["espaco"] = json!(espaco);
                item["tipo"] = json!(tipo);
                item["arquivada"] = json!(arquivada);
            }
            if let Some((i, t, est, pai)) = sala.as_ref().and_then(|s| canais.get(s)) {
                item["pai"] = json!(pai);
                item["reuniao"] = json!({ "id": i, "titulo": t, "estado": est });
            }
            saida.push(item);
        }
        Ok(Value::Array(saida))
    })
    .await
    .map(Json)
}

async fn historico(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.sala()?;
    let limite = q.inteiro("limite")?.filter(|l| *l != 0).unwrap_or(50).clamp(1, LIMITE_PAGINA);
    let antes = q.inteiro("antes")?.filter(|a| *a != 0);
    com_quem(&e, h, Method::GET, move |con, quem, p| {
        acesso::conferir_sala(con, &p, &sala, false)?;
        let eu = eu_de(&quem, q.get("eu"));
        let (filtro, args) = filtro_visiveis(&quem, &p, eu.as_deref(), q.ligado("todas"), "");
        let cond = if antes.is_some() { " AND id<?" } else { "" };
        let mut todos: Vec<Sql> = vec![sala.into()];
        todos.extend(args);
        if let Some(a) = antes {
            todos.push(a.into());
        }
        todos.push((limite + 1).into());
        let mut st = con
            .prepare(&format!("SELECT {COLUNAS} FROM msg WHERE sala=? AND {filtro}{cond} ORDER BY id DESC LIMIT ?"))
            .map_err(erro_db)?;
        let mut linhas = st
            .query_map(params_from_iter(todos), |r| msg_da_linha(r, 0))
            .map_err(erro_db)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(erro_db)?;
        let tem_mais = linhas.len() as i64 > limite;
        linhas.truncate(limite as usize);
        linhas.reverse();
        com_anexos(con, &mut linhas)?;
        Ok(json!({ "mensagens": linhas, "tem_mais": tem_mais }))
    })
    .await
    .map(Json)
}

async fn buscar(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.texto("sala");
    if let Some(s) = &sala {
        comum::validar_sala(s)?;
    }
    let termo = consulta_fts(q.get("q").unwrap_or(""));
    if termo.is_empty() {
        return Err(erro(StatusCode::BAD_REQUEST, "busca_vazia", "Mande `q` com pelo menos uma palavra."));
    }
    let limite = q.inteiro("limite")?.filter(|l| *l != 0).unwrap_or(30).clamp(1, LIMITE_PAGINA);
    let antes = q.inteiro("antes")?.filter(|a| *a != 0);
    com_quem(&e, h, Method::GET, move |con, quem, p| {
        if let Some(s) = &sala {
            acesso::conferir_sala(con, &p, s, false)?;
        } else {
            p.exigir(acesso::Escopo::CanalLer)?;
        }
        let eu = eu_de(&quem, q.get("eu"));
        let (filtro, args) = filtro_visiveis(&quem, &p, eu.as_deref(), q.ligado("todas"), "m.");
        let mut conds = vec![filtro];
        let mut todos: Vec<Sql> = vec![termo.into()];
        todos.extend(args);
        if let Some(s) = sala {
            conds.push("m.sala=?".into());
            todos.push(s.into());
        }
        if let Some(a) = antes {
            conds.push("m.id<?".into());
            todos.push(a.into());
        }
        todos.push((limite + 1).into());
        let cols = COLUNAS.split(", ").map(|c| format!("m.{c}")).collect::<Vec<_>>().join(", ");
        let mut st = con
            .prepare(&format!(
                "SELECT {cols}, m.sala FROM msg_busca JOIN msg m ON m.id=msg_busca.rowid WHERE msg_busca MATCH ? \
                 AND {} ORDER BY m.id DESC LIMIT ?",
                conds.join(" AND ")
            ))
            .map_err(erro_db)?;
        let mut linhas = st
            .query_map(params_from_iter(todos), |r| {
                let mut m = msg_da_linha(r, 0)?;
                m.insert("sala".into(), json!(r.get::<_, Option<String>>(9)?));
                Ok(m)
            })
            .map_err(erro_db)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(erro_db)?;
        let tem_mais = linhas.len() as i64 > limite;
        linhas.truncate(limite as usize);
        com_anexos(con, &mut linhas)?;
        Ok(json!({ "mensagens": linhas, "tem_mais": tem_mais }))
    })
    .await
    .map(Json)
}

/// Sala da mensagem, se ela existir, conferindo o canal (404 `canal_inexistente`).
fn sala_da_msg(con: &Connection, p: &Perfil, id: i64, escrever: bool) -> Resultado<Option<String>> {
    let sala: Option<Option<String>> =
        con.query_row("SELECT sala FROM msg WHERE id=?", [id], |r| r.get(0)).optional().map_err(erro_db)?;
    if let Some(Some(s)) = &sala {
        acesso::conferir_sala(con, p, s, escrever)?;
    }
    Ok(sala.flatten())
}

async fn contexto(State(e): State<Arc<Estado>>, Path(id): Path<i64>, h: HeaderMap, q: Consulta)
    -> Resultado<Json<Value>> {
    let n = q.inteiro("n")?.filter(|n| *n != 0).unwrap_or(20).clamp(1, 50);
    com_quem(&e, h, Method::GET, move |con, quem, p| {
        sala_da_msg(con, &p, id, false)?;
        let eu = eu_de(&quem, q.get("eu"));
        let (filtro, args) = filtro_visiveis(&quem, &p, eu.as_deref(), q.ligado("todas"), "");
        let mut a1: Vec<Sql> = vec![id.into()];
        a1.extend(args.clone());
        let alvo: Option<Option<String>> = con
            .query_row(&format!("SELECT sala FROM msg WHERE id=? AND {filtro}"), params_from_iter(a1), |r| r.get(0))
            .optional()
            .map_err(erro_db)?;
        let Some(sala) = alvo else {
            return Err(erro(StatusCode::NOT_FOUND, "mensagem_inexistente", "Mensagem não existe (ou não é visível para você)."));
        };
        let consultar = |sql: String, extra: Vec<Sql>| -> Resultado<Vec<Map<String, Value>>> {
            let mut st = con.prepare(&sql).map_err(erro_db)?;
            st.query_map(params_from_iter(extra), |r| msg_da_linha(r, 0))
                .map_err(erro_db)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(erro_db)
        };
        let montar = |cmp: &str, lim: i64| {
            let mut v: Vec<Sql> = vec![Sql::from(sala.clone()), id.into()];
            v.extend(args.clone());
            v.push(lim.into());
            let ordem = if cmp == "<" { "DESC" } else { "" };
            (format!("SELECT {COLUNAS} FROM msg WHERE sala=? AND id{cmp}? AND {filtro} ORDER BY id {ordem} LIMIT ?"), v)
        };
        let (s1, v1) = montar("<", n);
        let antes = consultar(s1, v1)?;
        let (s2, v2) = montar(">=", n + 1);
        let depois = consultar(s2, v2)?;
        let (tem_antes, tem_depois) = (antes.len() as i64 == n, depois.len() as i64 == n + 1);
        let mut msgs: Vec<Map<String, Value>> = antes.into_iter().rev().chain(depois).collect();
        com_anexos(con, &mut msgs)?;
        Ok(json!({ "sala": sala, "alvo": id, "mensagens": msgs, "tem_antes": tem_antes, "tem_depois": tem_depois }))
    })
    .await
    .map(Json)
}

async fn leituras(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.sala()?;
    com_quem(&e, h, Method::GET, move |con, _quem, p| {
        acesso::conferir_sala(con, &p, &sala, false)?;
        let mut st = con.prepare("SELECT nome, ultimo_id, quando FROM leitura WHERE sala=? ORDER BY nome").map_err(erro_db)?;
        let itens = st
            .query_map([&sala], |r| {
                Ok(json!({ "nome": r.get::<_, String>(0)?, "ultimo_id": r.get::<_, i64>(1)?, "quando": iso(r.get(2)?) }))
            })
            .map_err(erro_db)?
            .collect::<rusqlite::Result<Vec<_>>>()
            .map_err(erro_db)?;
        Ok(Value::Array(itens))
    })
    .await
    .map(Json)
}

// ---------- escrita ----------

fn via(quem: &Quem) -> &'static str {
    match (quem.mestre, quem.via_cookie) {
        (true, _) => "mestre",
        (false, true) => "sessao",
        (false, false) => "token",
    }
}

async fn postar(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<Response> {
    let sala = comum::sala_do_corpo(&c)?;
    let anexos_invalidos = || erro(StatusCode::BAD_REQUEST, "anexos_invalidos", "anexos: lista de até 10 ids de arquivo.");
    let texto = match ou_nada(c.get("texto")) {
        None => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return Err(anexos_invalidos()),
    };
    let anexos: Vec<String> = match ou_nada(c.get("anexos")) {
        None => Vec::new(),
        Some(Value::Array(a)) if a.len() <= 10 => a
            .iter()
            .map(|x| x.as_str().filter(|s| ID_ARQUIVO.is_match(s)).map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(anexos_invalidos)?,
        Some(_) => return Err(anexos_invalidos()),
    };
    if texto.trim().is_empty() && anexos.is_empty() {
        return Err(erro(StatusCode::BAD_REQUEST, "texto_vazio", "Mande texto ou ao menos um arquivo."));
    }
    comum::sem_credencial(&texto, "A mensagem parece conter uma credencial (token, chave, senha). Não foi enviada.")?;
    let para = match ou_nada(c.get("para")) {
        None => None,
        Some(Value::String(s)) if auth::nome_valido(s) => Some(s.clone()),
        Some(_) => return Err(erro(StatusCode::BAD_REQUEST, "para_invalido", "Destinatário inválido.")),
    };
    let client_id = match ou_nada(c.get("client_id")) {
        None => None,
        Some(Value::String(s)) if s.chars().count() <= 64 => Some(s.clone()),
        Some(_) => return Err(erro(StatusCode::BAD_REQUEST, "client_id_invalido", "client_id deve ser texto de até 64 caracteres.")),
    };
    let reply_to = match c.get("reply_to") {
        None | Some(Value::Null) => None,
        Some(Value::Bool(b)) => Some(i64::from(*b)),
        Some(v) => Some(v.as_i64().ok_or_else(|| erro(StatusCode::BAD_REQUEST, "reply_to_invalido", "reply_to deve ser o id de uma mensagem."))?),
    };
    let tr = Arc::clone(&e.tempo_real);
    let tem_escriba = e.escriba.is_some();
    let resposta = com_quem(&e, h, Method::POST, move |con, quem, p| {
        acesso::conferir_sala(con, &p, &sala, true)?;
        let de = if quem.mestre && !quem.via_cookie {
            ou_nada(c.get("de")).map(|v| comum::texto(Some(v))).or_else(|| quem.nome.clone()).unwrap_or_default().trim().to_owned()
        } else {
            quem.nome.clone().unwrap_or_default()
        };
        if !auth::nome_valido(&de) {
            return Err(erro(StatusCode::BAD_REQUEST, "nome_invalido", "Remetente (de) inválido."));
        }
        ENVIOS.gastar(&de, "Devagar: limite de envio atingido.")?;
        if let Some(cid) = &client_id {
            let existente: Option<i64> = con
                .query_row("SELECT id FROM msg WHERE de=? AND client_id=?", params![de, cid], |r| r.get(0))
                .optional()
                .map_err(erro_db)?;
            if let Some(id) = existente {
                return Ok((StatusCode::OK, json!({ "id": id, "repetida": true }), None));
            }
        }
        let tx = con.transaction().map_err(erro_db)?;
        let mut audio_anexo: Option<(String, i64, Option<i64>)> = None;
        if !anexos.is_empty() {
            let marcas = vec!["?"; anexos.len()].join(",");
            let mut args: Vec<Sql> = anexos.iter().cloned().map(Sql::from).collect();
            args.push(de.clone().into());
            let mut st = tx
                .prepare(&format!("SELECT id, tipo, tamanho, duracao_ms FROM arquivo WHERE id IN ({marcas}) AND de=? AND msg_id IS NULL"))
                .map_err(erro_db)?;
            let encontrados: Vec<(String, String, i64, Option<i64>)> = st
                .query_map(params_from_iter(args), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                .map_err(erro_db)?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(erro_db)?;
            drop(st);
            let unicos: std::collections::HashSet<&String> = anexos.iter().collect();
            if encontrados.len() != unicos.len() {
                return Err(erro(StatusCode::BAD_REQUEST, "anexos_invalidos", "Arquivo inexistente, de outra pessoa ou já usado."));
            }
            if texto.trim().is_empty() {
                for aid in &anexos {
                    if let Some((id_a, tipo, tam, dur)) = encontrados.iter().find(|(id_a, _, _, _)| id_a == aid)
                        && tipo.starts_with("audio/")
                    {
                        audio_anexo = Some((id_a.clone(), *tam, *dur));
                        break;
                    }
                }
            }
        }
        let (texto_gravar, transcrevendo, agendar_audio) = if let Some((aid, tam, dur)) = audio_anexo {
            let elegivel = tem_escriba
                && tam <= crate::audio::AUDIO_MAX_BYTES as i64
                && dur.is_none_or(|ms| ms <= crate::audio::AUDIO_MAX_MS);
            if elegivel {
                AUDIOS.gastar(&de, "Devagar: limite de transcrições atingido (máx. 10/min).")?;
                ("🎤 áudio".to_owned(), Some(1_i64), Some(aid))
            } else {
                ("🎤 áudio".to_owned(), Some(0_i64), None)
            }
        } else {
            (texto.clone(), None, None)
        };
        tx.execute(
            "INSERT INTO msg (sala, de, para, texto, criado, client_id, reply_to, via, transcrevendo) VALUES (?,?,?,?,?,?,?,?,?)",
            params![sala, de, para, texto_gravar, agora(), client_id, reply_to, via(&quem), transcrevendo],
        )
        .map_err(erro_db)?;
        let id = tx.last_insert_rowid();
        comum::indexar_mensagem(&tx, id, &texto_gravar, None)?;
        if transcrevendo.is_some() {
            if let Some(dest) = para.as_deref()
                && crate::pedidos::resolver_agente(&tx, dest)?.is_some()
            {
                crate::pedidos::ao_transcrever_audio(&tx, &sala, id, &de, Some(dest), &texto_gravar)?;
            }
        } else {
            crate::pedidos::ao_postar(&tx, &sala, id, &de, para.as_deref(), &texto_gravar, false)?;
        }
        if !anexos.is_empty() {
            let marcas = vec!["?"; anexos.len()].join(",");
            let mut args: Vec<Sql> = vec![id.into()];
            args.extend(anexos.iter().cloned().map(Sql::from));
            tx.execute(&format!("UPDATE arquivo SET msg_id=? WHERE id IN ({marcas})"), params_from_iter(args)).map_err(erro_db)?;
        }
        presenca::marcar_visto(&tx, Some(&de))?;
        registrar_leitura(&tx, Some(&de), &sala, id)?; // quem escreveu leu até ali
        tx.commit().map_err(erro_db)?;
        tr.parou_de_digitar(&sala, &de);
        let tarefa = agendar_audio.map(|aid| (sala, id, de, para, aid));
        Ok((StatusCode::CREATED, json!({ "id": id }), Some(tarefa)))
    })
    .await?;
    let (status, corpo, mudou) = resposta;
    if let Some(tarefa) = mudou {
        e.tempo_real.avisar();
        if let Some((sala, id, de, para, aid)) = tarefa {
            tokio::spawn(crate::audio::transcrever_mensagem(Arc::clone(&e), sala, id, de, para, aid));
        }
    }
    Ok((status, Json(corpo)).into_response())
}

async fn editar(State(e): State<Arc<Estado>>, Path(id): Path<i64>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<Json<Value>> {
    let texto = match c.get("texto") {
        Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
        _ => return Err(erro(StatusCode::BAD_REQUEST, "texto_vazio", "Mande o texto novo.")),
    };
    comum::sem_credencial(&texto, "A mensagem parece conter uma credencial (token, chave, senha). Não foi editada.")?;
    let m = com_quem(&e, h, Method::PATCH, move |con, quem, p| {
        sala_da_msg(con, &p, id, true)?;
        let linha: Option<(Option<String>, Option<String>, Option<String>)> = con
            .query_row("SELECT sala, de, texto FROM msg WHERE id=?", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()
            .map_err(erro_db)?;
        let (sala, autor, antigo) = linha.ok_or_else(|| erro(StatusCode::NOT_FOUND, "mensagem_inexistente", "Mensagem não existe."))?;
        let eu = if quem.mestre && !quem.via_cookie {
            ou_nada(c.get("de")).map(|v| comum::texto(Some(v))).or_else(|| quem.nome.clone()).unwrap_or_default()
        } else {
            quem.nome.clone().unwrap_or_default()
        };
        if Some(&eu) != autor.as_ref() {
            return Err(erro(StatusCode::FORBIDDEN, "proibido", "Só o autor edita."));
        }
        let tx = con.transaction().map_err(erro_db)?;
        tx.execute("UPDATE msg SET texto=?, editado=? WHERE id=?", params![texto, agora(), id]).map_err(erro_db)?;
        comum::indexar_mensagem(&tx, id, &texto, antigo.as_deref())?;
        let para: Option<String> = tx.query_row("SELECT para FROM msg WHERE id=?", [id], |r| r.get(0)).map_err(erro_db)?;
        crate::pedidos::ao_postar(&tx, sala.as_deref().unwrap_or(""), id, &eu, para.as_deref(), &texto, true)?;
        comum::registrar_evento(&tx, "editada", sala.as_deref().unwrap_or(""), id)?;
        let mut m = tx
            .query_row(&format!("SELECT {COLUNAS} FROM msg WHERE id=?"), [id], |r| msg_da_linha(r, 0))
            .map_err(erro_db)?;
        let mut lista = vec![m];
        com_anexos(&tx, &mut lista)?;
        m = lista.pop().expect("mensagem");
        tx.commit().map_err(erro_db)?;
        Ok(Value::Object(m))
    })
    .await?;
    e.tempo_real.avisar();
    Ok(Json(m))
}

async fn apagar(State(e): State<Arc<Estado>>, Path(id): Path<i64>, h: HeaderMap) -> Resultado<StatusCode> {
    let pasta = e.pasta_arquivos.clone();
    com_quem(&e, h, Method::DELETE, move |con, quem, p| {
        sala_da_msg(con, &p, id, true)?;
        let linha: Option<(Option<String>, Option<String>, Option<String>)> = con
            .query_row("SELECT sala, de, texto FROM msg WHERE id=?", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()
            .map_err(erro_db)?;
        let (sala, autor, antigo) = linha.ok_or_else(|| erro(StatusCode::NOT_FOUND, "mensagem_inexistente", "Mensagem não existe."))?;
        if !(quem.admin || quem.nome.is_some() && quem.nome == autor) {
            return Err(erro(StatusCode::FORBIDDEN, "proibido", "Só o autor ou o admin apagam."));
        }
        let tx = con.transaction().map_err(erro_db)?;
        // Apagamento real; o evento guarda só o id (auditoria sem conteúdo).
        comum::indexar_mensagem(&tx, id, "", antigo.as_deref())?;
        tx.execute("DELETE FROM msg WHERE id=?", [id]).map_err(erro_db)?;
        tx.execute("DELETE FROM pedido WHERE msg_id=?", [id]).map_err(erro_db)?;
        let anexos = comum::tirar_anexos(&tx, "msg_id=?", &[id.into()])?;
        comum::registrar_evento(&tx, "apagada", sala.as_deref().unwrap_or(""), id)?;
        tx.commit().map_err(erro_db)?;
        comum::apagar_do_disco(&pasta, &anexos);
        Ok(())
    })
    .await?;
    e.tempo_real.avisar();
    Ok(StatusCode::NO_CONTENT)
}

async fn digitando(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<StatusCode> {
    let sala = comum::sala_do_corpo(&c)?;
    let parou = comum::verdade(c.get("parou"));
    let (sala, nome) = com_quem(&e, h, Method::POST, move |con, quem, p| {
        acesso::conferir_sala(con, &p, &sala, true)?;
        Ok((sala, nome_de(&quem, &c)?))
    })
    .await?;
    e.tempo_real.marcar_digitando(&sala, &nome, parou);
    Ok(StatusCode::NO_CONTENT)
}

async fn marcar_leitura(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<StatusCode> {
    let sala = comum::sala_do_corpo(&c)?;
    let invalido = || erro(StatusCode::BAD_REQUEST, "ultimo_id_invalido", "ultimo_id deve ser inteiro.");
    // Aceita número (trunca) e texto com inteiro.
    let ultimo = match ou_nada(c.get("ultimo_id")) {
        None => 0,
        Some(Value::Number(n)) => n.as_i64().or_else(|| n.as_f64().map(|f| f.trunc() as i64)).ok_or_else(invalido)?,
        Some(Value::String(s)) => s.trim().parse::<i64>().map_err(|_| invalido())?,
        Some(Value::Bool(b)) => i64::from(*b),
        Some(_) => return Err(invalido()),
    };
    let mudou = com_quem(&e, h, Method::POST, move |con, quem, p| {
        // Marcar leitura não é escrever no canal: vale em canal arquivado e para leitor.
        acesso::conferir_sala(con, &p, &sala, false)?;
        let nome = nome_de(&quem, &c)?;
        let maximo: i64 = con
            .query_row("SELECT COALESCE(MAX(id),0) FROM msg WHERE sala=?", [&sala], |r| r.get(0))
            .map_err(erro_db)?;
        registrar_leitura(con, Some(&nome), &sala, ultimo.min(maximo))
    })
    .await?;
    if mudou {
        e.tempo_real.avisar();
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------- espera longa ----------

async fn mensagens(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.sala()?;
    let espera = q.real("espera")?.unwrap_or(0.0).clamp(0.0, ESPERA_MAX);
    let depois_q = q.inteiro("depois")?;
    let todas = q.ligado("todas");
    let eu_q = q.texto("eu");
    let sala2 = sala.clone();
    let (quem, p, eu, depois, usa_cursor) = com_quem(&e, h, Method::GET, move |con, quem, p| {
        acesso::conferir_sala(con, &p, &sala2, false)?;
        let eu = eu_de(&quem, eu_q.as_deref());
        presenca::marcar_visto(con, eu.as_deref())?;
        let usa_cursor = depois_q.is_none() && eu.is_some();
        let depois = if usa_cursor {
            let eu = eu.as_deref().unwrap_or_default();
            let salvo: Option<i64> = con
                .query_row("SELECT ultimo_id FROM cursor WHERE nome=? AND sala=?", params![eu, sala2], |r| r.get(0))
                .optional()
                .map_err(erro_db)?;
            match salvo {
                Some(d) => d,
                None => {
                    // Primeiro acesso: começa do fim, sem reentregar o histórico.
                    let d: i64 = con
                        .query_row("SELECT COALESCE(MAX(id),0) FROM msg WHERE sala=?", [&sala2], |r| r.get(0))
                        .map_err(erro_db)?;
                    con.execute("INSERT OR REPLACE INTO cursor VALUES (?,?,?)", params![eu, sala2, d]).map_err(erro_db)?;
                    d
                }
            }
        } else {
            depois_q.unwrap_or(0)
        };
        Ok((quem, p, eu, depois, usa_cursor))
    })
    .await?;

    let _vaga = if espera > 0.0 {
        Some(e.tempo_real.reservar_espera().ok_or_else(|| {
            erro(StatusCode::SERVICE_UNAVAILABLE, "ocupado", "Muitas esperas abertas; tente de novo.").tentar_em(2)
        })?)
    } else {
        None
    };
    let limite = Instant::now() + Duration::from_secs_f64(espera);
    let mut rx = e.tempo_real.assinar();
    let quem = Arc::new(quem);
    let p = Arc::new(p);
    let msgs = loop {
        rx.borrow_and_update();
        let (qm, pp, s, u) = (Arc::clone(&quem), Arc::clone(&p), sala.clone(), eu.clone());
        // Esperando: só interessa mensagem dos outros; lendo: inclui as próprias.
        let sem_minhas = espera > 0.0 && eu.is_some();
        let msgs = no_banco(&e, move |con| ler(con, &qm, &pp, &s, u.as_deref(), todas, depois, sem_minhas)).await?;
        let restante = limite.saturating_duration_since(Instant::now());
        if !msgs.is_empty() || restante.is_zero() {
            break msgs;
        }
        TempoReal::esperar(&mut rx, restante.min(Duration::from_secs(5))).await;
    };
    if let (Some(ultima), Some(eu)) = (msgs.last().and_then(|m| m["id"].as_i64()), eu.clone())
        && !quem.via_cookie
    {
        // Agente que recebeu pela API leu (o web marca leitura sozinho, quando a tela mostra).
        let s = sala.clone();
        let mudou = no_banco(&e, move |con| {
            if usa_cursor {
                con.execute("INSERT OR REPLACE INTO cursor VALUES (?,?,?)", params![eu, s, ultima]).map_err(erro_db)?;
            }
            registrar_leitura(con, Some(&eu), &s, ultima)
        })
        .await?;
        if mudou {
            e.tempo_real.avisar();
        }
    }
    Ok(Json(Value::Array(msgs.into_iter().map(Value::Object).collect())))
}

// ---------- SSE ----------

fn evento_json(nome: &str, dados: &Value) -> Event {
    Event::default().event(nome).data(dados.to_string())
}

async fn stream(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Response> {
    let geral = q.get("sala") == Some("*");
    let sala = if geral { "*".to_owned() } else { q.sala()? };
    let ultimo_evento_h = h.get("last-event-id").and_then(|v| v.to_str().ok()).map(str::to_owned);
    let depois_pedido = match ultimo_evento_h.filter(|v| !v.is_empty()) {
        Some(v) => Some(v.trim().parse::<i64>().map_err(|_| comum::param_invalido())?),
        None => q.inteiro("depois")?,
    }
    .filter(|d| *d != 0);
    let todas = q.ligado("todas");
    let eu_q = q.texto("eu");
    let s2 = sala.clone();
    let (quem, p, eu, ultimo_evento, maior) = com_quem(&e, h, Method::GET, move |con, quem, p| {
        if geral {
            p.exigir(acesso::Escopo::CanalLer)?;
        } else {
            acesso::conferir_sala(con, &p, &s2, false)?;
        }
        let ultimo_evento: i64 = con.query_row("SELECT COALESCE(MAX(seq),0) FROM evento", [], |r| r.get(0)).map_err(erro_db)?;
        let maior: i64 = con.query_row("SELECT COALESCE(MAX(id),0) FROM msg", [], |r| r.get(0)).map_err(erro_db)?;
        let eu = eu_de(&quem, eu_q.as_deref());
        Ok((quem, p, eu, ultimo_evento, maior))
    })
    .await?;
    let depois = depois_pedido.unwrap_or(if geral { maior } else { 0 });
    let vaga = e
        .tempo_real
        .reservar_espera()
        .ok_or_else(|| erro(StatusCode::SERVICE_UNAVAILABLE, "ocupado", "Muitas conexões abertas; tente de novo.").tentar_em(2))?;

    let (tx, rx_eventos) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(64);
    let estado = Arc::clone(&e);
    tokio::spawn(async move {
        let _vaga = vaga;
        let r = laco_sse(&estado, tx, Arc::new(quem), Arc::new(p), sala, eu, todas, depois, ultimo_evento).await;
        if let Err(err) = r {
            tracing::debug!("sse terminou: {}", err.detalhe);
        }
    });
    let mut resposta = Sse::new(tokio_stream::wrappers::ReceiverStream::new(rx_eventos)).into_response();
    let hs = resposta.headers_mut();
    hs.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    hs.insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(resposta)
}

type Saida = tokio::sync::mpsc::Sender<Result<Event, Infallible>>;

async fn enviar(tx: &Saida, ev: Event) -> Resultado<()> {
    tx.send(Ok(ev)).await.map_err(|_| erro(StatusCode::OK, "fechada", "cliente saiu"))
}

#[allow(clippy::too_many_arguments)]
async fn laco_sse(e: &Arc<Estado>, tx: Saida, quem: Arc<Quem>, p: Arc<Perfil>, sala: String, eu: Option<String>, todas: bool,
                  mut depois: i64, mut ultimo_evento: i64) -> Resultado<()> {
    let geral = sala == "*";
    enviar(&tx, Event::default().retry(Duration::from_millis(3000))).await?;
    let fim = Instant::now() + SSE_VIDA;
    let mut ping = Instant::now();
    let mut ultimo_digitando: Vec<String> = Vec::new();
    let mut rx = e.tempo_real.assinar();
    while Instant::now() < fim {
        rx.borrow_and_update();
        let (qm, pp, s, u) = (Arc::clone(&quem), Arc::clone(&p), sala.clone(), eu.clone());
        let (msgs, eventos) = no_banco(e, move |con| {
            let msgs = ler(con, &qm, &pp, &s, u.as_deref(), todas, depois, false)?;
            let mut eventos: Vec<(i64, String, i64, Option<Value>)> = Vec::new();
            if !geral {
                let mut st = con
                    .prepare("SELECT seq, tipo, msg_id FROM evento WHERE seq>? AND sala=? ORDER BY seq")
                    .map_err(erro_db)?;
                let linhas = st
                    .query_map(params![ultimo_evento, s], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))
                    .map_err(erro_db)?
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .map_err(erro_db)?;
                for (seq, tipo, refe) in linhas {
                    // Editada: manda a mensagem inteira, se quem ouve pode vê-la.
                    let extra = if tipo == "editada" {
                        let (filtro, args) = filtro_visiveis(&qm, &pp, u.as_deref(), todas, "");
                        let mut a: Vec<Sql> = vec![refe.into()];
                        a.extend(args);
                        let m = con
                            .query_row(&format!("SELECT {COLUNAS} FROM msg WHERE id=? AND {filtro}"), params_from_iter(a), |r| msg_da_linha(r, 0))
                            .optional()
                            .map_err(erro_db)?;
                        match m {
                            Some(m) => {
                                let mut v = vec![m];
                                com_anexos(con, &mut v)?;
                                v.pop().map(Value::Object)
                            }
                            None => Some(Value::Null),
                        }
                    } else {
                        None
                    };
                    eventos.push((seq, tipo, refe, extra));
                }
                if let Some(eu) = u.as_deref() {
                    presenca::marcar_visto(con, Some(eu))?; // o serviço em segundo plano (sala=*) não conta como "online"
                }
            }
            Ok((msgs, eventos))
        })
        .await?;
        for m in &msgs {
            let id = m["id"].as_i64().unwrap_or(depois);
            depois = id;
            enviar(&tx, Event::default().id(id.to_string()).event("mensagem").data(Value::Object(m.clone()).to_string())).await?;
        }
        let houve_eventos = !eventos.is_empty();
        for (seq, tipo, refe, extra) in eventos {
            ultimo_evento = seq;
            match (tipo.as_str(), extra) {
                ("editada", Some(Value::Null)) => {}
                ("editada", Some(m)) => enviar(&tx, evento_json("editada", &m)).await?,
                _ => enviar(&tx, evento_json(&tipo, &json!({ "id": refe }))).await?,
            }
        }
        let digitando: Vec<String> = if geral {
            Vec::new()
        } else {
            e.tempo_real.digitando_em(&sala).into_iter().filter(|n| Some(n) != eu.as_ref()).collect()
        };
        if digitando != ultimo_digitando {
            enviar(&tx, evento_json("digitando", &json!({ "nomes": digitando }))).await?;
            ultimo_digitando = digitando;
        }
        if !msgs.is_empty() || houve_eventos {
            continue;
        }
        if ping.elapsed() > SSE_PING {
            enviar(&tx, Event::default().comment("ping")).await?;
            ping = Instant::now();
        }
        // Acorda a tempo de apagar o "digitando" que expira.
        let teto = match e.tempo_real.proxima_expiracao(&sala) {
            None => SSE_PING,
            Some(d) => (d + Duration::from_millis(50)).clamp(Duration::from_millis(200), SSE_PING),
        };
        tokio::select! {
            _ = TempoReal::esperar(&mut rx, teto) => {}
            _ = tx.closed() => return Ok(()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn mencao_com_fronteira() {
        let n = vec!["ana".to_owned(), "Bia Souza".to_owned()];
        assert!(menciona("oi @Ana, tudo?", &n));
        assert!(menciona("@ana", &n));
        assert!(!menciona("oi @ana2", &n));
        assert!(!menciona("oi @ana.b", &n));
        assert!(!menciona("oi @ana-x", &n));
        assert!(menciona("valeu @bia souza!", &n));
        assert!(menciona("@ana2 e @ana", &n));
    }
}
