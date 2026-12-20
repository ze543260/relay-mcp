//! Pilha por responsável (docs/PLANO-PILHA.md): o que está com cada agente, em todas as salas, na ordem em que vai fazer.
//!
//! - `GET  /pilha?agente=X[&sala=]` → itens da pilha
//! - `POST /pilha/mover`            → `{tarefa, topo|fundo|antes_de|depois_de}`
//! - `POST /pilha/proxima`          → pega o topo (`a_fazer` vira `fazendo`)
//!
//! O esquema (migração 23: `tarefa.pilha`, `tarefa.pedido_id`) e o que liga a pilha aos pedidos de fluxo
//! (criar, trocar responsável, estado do pedido, `ordem=pilha` do executor) seguem no relay_server.py,
//! que é o dono das migrações e das rotas de tarefa e de fluxo.

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::Json;
use rusqlite::types::Value as Sql;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::auth::{self, Quem};
use crate::acesso::{self, Perfil};
use crate::comum::{self, agora, erro_db, iso, LIMITE_PAGINA};
use crate::erro::{ErroHttp, Resultado};
use crate::Estado;

const COLS_TAREFA: &str = "t.id, t.sala, t.titulo, t.descricao, t.status, t.responsavel, t.sprint_id, t.msg_id, t.criada_por, \
                           t.criado, t.atualizado, t.prazo, t.prioridade, t.estimativa, t.ordem";
/// Na ordem da fila, como `PRIORIDADES` no Python.
const PRIORIDADES: [&str; 5] = ["urgente", "alta", "media", "baixa", "nenhuma"];
const STATUS_PILHA: [&str; 3] = ["a_fazer", "fazendo", "revisao"];

/// Quem está fazendo vem primeiro; depois a posição manual (sem posição = fim), a prioridade e a mais antiga.
fn ordem_pilha() -> String {
    let casos: Vec<String> = PRIORIDADES.iter().enumerate().map(|(i, p)| format!("WHEN '{p}' THEN {i}")).collect();
    format!("COALESCE(t.status, '') != 'fazendo', t.pilha IS NULL, t.pilha, CASE t.prioridade {} END, t.criado", casos.join(" "))
}

fn sql_para_json(v: Sql) -> Value {
    match v {
        Sql::Null => Value::Null,
        Sql::Integer(i) => i.into(),
        Sql::Real(f) => f.into(),
        Sql::Text(s) => s.into(),
        Sql::Blob(_) => Value::Null,
    }
}

/// `tarefa_para_json` do Python, a partir das 15 colunas de `COLS_TAREFA`.
fn tarefa_da_linha(r: &Row) -> rusqlite::Result<Map<String, Value>> {
    let ts = |i: usize| -> rusqlite::Result<Value> { Ok(r.get::<_, Option<f64>>(i)?.map(|t| iso(t).into()).unwrap_or(Value::Null)) };
    let v = |i: usize| -> rusqlite::Result<Value> { Ok(sql_para_json(r.get::<_, Sql>(i)?)) };
    let mut t = Map::new();
    for (i, nome) in ["id", "sala", "titulo", "descricao", "status", "responsavel", "sprint_id", "msg_id", "criada_por"].iter().enumerate() {
        t.insert((*nome).into(), v(i)?);
    }
    t.insert("criado_em".into(), ts(9)?);
    t.insert("atualizado_em".into(), ts(10)?);
    t.insert("prazo".into(), ts(11)?);
    t.insert("prioridade".into(), v(12)?);
    t.insert("estimativa".into(), v(13)?);
    t.insert("ordem".into(), v(14)?);
    Ok(t)
}

fn id_de(t: &Map<String, Value>) -> i64 {
    t.get("id").and_then(Value::as_i64).unwrap_or_default()
}

/// `com_extras` do Python: etiquetas e progresso do checklist, em duas consultas.
fn com_extras(con: &Connection, tarefas: &mut [Map<String, Value>]) -> Resultado<()> {
    if tarefas.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = tarefas.iter().map(id_de).collect();
    let marcas = vec!["?"; ids.len()].join(",");
    let mut etiquetas: HashMap<i64, Vec<Value>> = HashMap::new();
    let mut st = con
        .prepare(&format!(
            "SELECT te.tarefa_id, e.id, e.nome, e.cor FROM tarefa_etiqueta te JOIN etiqueta e ON e.id=te.etiqueta_id \
             WHERE te.tarefa_id IN ({marcas}) ORDER BY e.nome"
        ))
        .map_err(erro_db)?;
    let linhas = st
        .query_map(params_from_iter(&ids), |r| {
            Ok((r.get::<_, i64>(0)?, json!({ "id": sql_para_json(r.get(1)?), "nome": sql_para_json(r.get(2)?), "cor": sql_para_json(r.get(3)?) })))
        })
        .map_err(erro_db)?;
    for l in linhas {
        let (tid, e) = l.map_err(erro_db)?;
        etiquetas.entry(tid).or_default().push(e);
    }
    let mut st = con
        .prepare(&format!("SELECT tarefa_id, SUM(feito), COUNT(*) FROM checklist WHERE tarefa_id IN ({marcas}) GROUP BY tarefa_id"))
        .map_err(erro_db)?;
    let progresso: HashMap<i64, (i64, i64)> = st
        .query_map(params_from_iter(&ids), |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))
        .map_err(erro_db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(erro_db)?;
    for t in tarefas.iter_mut() {
        let id = id_de(t);
        t.insert("etiquetas".into(), Value::Array(etiquetas.remove(&id).unwrap_or_default()));
        let (feitos, total) = progresso.get(&id).copied().unwrap_or((0, 0));
        t.insert("checklist".into(), json!({ "feitos": feitos, "total": total }));
    }
    Ok(())
}

/// `_tarefa_completa`: tarefa com extras, itens do checklist e as últimas 50 mudanças.
fn tarefa_completa(con: &Connection, tid: i64) -> Resultado<Value> {
    let mut t = con
        .query_row(&format!("SELECT {COLS_TAREFA} FROM tarefa t WHERE t.id=?"), [tid], tarefa_da_linha)
        .optional()
        .map_err(erro_db)?
        .ok_or_else(|| ErroHttp::novo(StatusCode::NOT_FOUND, "tarefa_inexistente", "Tarefa não existe."))?;
    com_extras(con, std::slice::from_mut(&mut t))?;
    let mut st = con.prepare("SELECT id, texto, feito, ordem FROM checklist WHERE tarefa_id=? ORDER BY ordem, id").map_err(erro_db)?;
    let itens: Vec<Value> = st
        .query_map([tid], |r| {
            Ok(json!({ "id": r.get::<_, i64>(0)?, "texto": sql_para_json(r.get(1)?), "feito": r.get::<_, i64>(2)? != 0,
                       "ordem": sql_para_json(r.get(3)?) }))
        })
        .map_err(erro_db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(erro_db)?;
    let mut st = con
        .prepare("SELECT de, campo, antes, depois, quando FROM atividade WHERE tarefa_id=? ORDER BY id DESC LIMIT 50")
        .map_err(erro_db)?;
    let atividade: Vec<Value> = st
        .query_map([tid], |r| {
            Ok(json!({ "de": sql_para_json(r.get(0)?), "campo": sql_para_json(r.get(1)?), "antes": sql_para_json(r.get(2)?),
                       "depois": sql_para_json(r.get(3)?), "quando": iso(r.get(4)?) }))
        })
        .map_err(erro_db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(erro_db)?;
    t.insert("itens".into(), itens.into());
    t.insert("atividade".into(), atividade.into());
    Ok(Value::Object(t))
}

/// `_itens_da_pilha`: tarefas abertas do agente, com posição e o resumo do pedido de fluxo que acompanham.
/// `quem_ve`: só as tarefas de canais que essa pessoa lê (Fase 0). `None` só para renumerar a pilha inteira.
fn itens_da_pilha(con: &Connection, agente: &str, sala: Option<&str>, quem_ve: Option<&Perfil>) -> Resultado<Vec<Value>> {
    let legiveis = quem_ve.map(|p| acesso::filtro_legiveis(p, "t.sala"));
    let mut filtro = vec!["t.responsavel=?", "t.status IN ('a_fazer','fazendo','revisao')"];
    let mut args: Vec<Sql> = vec![agente.to_owned().into()];
    if let Some((sql, a)) = &legiveis {
        filtro.push(sql.as_str());
        args.extend(a.iter().cloned().map(Sql::from));
    }
    if let Some(sala) = sala {
        filtro.push("t.sala=?");
        args.push(sala.to_owned().into());
    }
    let sql = format!(
        "SELECT {COLS_TAREFA}, t.pilha, t.pedido_id FROM tarefa t WHERE {} ORDER BY {} LIMIT {LIMITE_PAGINA}",
        filtro.join(" AND "),
        ordem_pilha()
    );
    let mut st = con.prepare(&sql).map_err(erro_db)?;
    let linhas: Vec<(Map<String, Value>, Value, Option<i64>)> = st
        .query_map(params_from_iter(args), |r| Ok((tarefa_da_linha(r)?, sql_para_json(r.get(15)?), r.get(16)?)))
        .map_err(erro_db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(erro_db)?;
    let (mut tarefas, extras): (Vec<_>, Vec<_>) = linhas.into_iter().map(|(t, p, pid)| (t, (p, pid))).unzip();
    com_extras(con, &mut tarefas)?;

    let pedidos: Vec<i64> = extras.iter().filter_map(|(_, pid)| *pid).collect();
    let mut por_pedido: HashMap<i64, Value> = HashMap::new();
    if !pedidos.is_empty() {
        let marcas = vec!["?"; pedidos.len()].join(",");
        let mut st = con
            .prepare(&format!("SELECT id, de, nome, versao, estado, expira, motivo FROM fluxo_pedido WHERE id IN ({marcas})"))
            .map_err(erro_db)?;
        let linhas = st
            .query_map(params_from_iter(&pedidos), |r| {
                Ok((r.get::<_, i64>(0)?, json!({ "id": r.get::<_, i64>(0)?, "de": sql_para_json(r.get(1)?), "nome": sql_para_json(r.get(2)?),
                    "versao": sql_para_json(r.get(3)?), "estado": sql_para_json(r.get(4)?), "expira_em": iso(r.get(5)?),
                    "motivo": sql_para_json(r.get(6)?) })))
            })
            .map_err(erro_db)?;
        for l in linhas {
            let (id, p) = l.map_err(erro_db)?;
            por_pedido.insert(id, p);
        }
    }
    Ok(tarefas
        .into_iter()
        .zip(extras)
        .enumerate()
        .map(|(pos, (mut t, (pilha, pid)))| {
            t.insert("pilha".into(), pilha);
            t.insert("posicao".into(), (pos as i64 + 1).into());
            t.insert("pedido".into(), pid.and_then(|p| por_pedido.get(&p).cloned()).unwrap_or(Value::Null));
            Value::Object(t)
        })
        .collect())
}

/// Estado do pedido -> status da tarefa que o acompanha (o mesmo `STATUS_DO_PEDIDO` do Python), só para `expirado`.
fn expirar_pedidos(con: &Connection) -> Resultado<bool> {
    let agora = agora();
    let mut st = con
        .prepare("SELECT id, sala, de, agente, nome, versao FROM fluxo_pedido WHERE estado='pendente' AND expira<?")
        .map_err(erro_db)?;
    let vencidos: Vec<(i64, String, String, String, String, i64)> = st
        .query_map([agora], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))
        .map_err(erro_db)?
        .collect::<rusqlite::Result<_>>()
        .map_err(erro_db)?;
    for (pid, sala, de, agente, nome, versao) in &vencidos {
        con.execute("UPDATE fluxo_pedido SET estado='expirado', atualizado=? WHERE id=?", params![agora, pid]).map_err(erro_db)?;
        // sincronizar_tarefa_do_pedido(con, pid, "expirado", "sem resposta no prazo", "relay")
        let ligada: Option<(i64, String, String)> = con
            .query_row("SELECT id, sala, status FROM tarefa WHERE pedido_id=?", [pid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()
            .map_err(erro_db)?;
        if let Some((tid, sala_t, antes)) = ligada {
            if antes != "feito" {
                con.execute("UPDATE tarefa SET status='feito', atualizado=? WHERE id=?", params![agora, tid]).map_err(erro_db)?;
                comum::registrar_atividade(con, tid, "relay", "status", &antes.into(), &"feito".into())?;
            }
            comum::registrar_atividade(con, tid, "relay", "pedido", &Value::Null, &"expirado: sem resposta no prazo".into())?;
            comum::registrar_evento(con, "tarefa", &sala_t, tid)?;
        }
        comum::mensagem_sistema(con, sala, &format!(
            "⌛ O pedido [[pedido:{pid}]] de **{de}** para **{agente}** (`{nome}@{versao}`) expirou sem resposta."))?;
    }
    Ok(!vencidos.is_empty())
}

/// O próprio dono da pilha, um humano com identidade forte ou o admin. Uma IA não mexe na pilha de outra.
fn pode_mexer(con: &Connection, quem: &Quem, dono: &str) -> Resultado<()> {
    if quem.admin || quem.nome.as_deref() == Some(dono) || comum::humano_confirmado(con, quem)? {
        return Ok(());
    }
    Err(ErroHttp::novo(StatusCode::FORBIDDEN, "proibido", "Só o dono da pilha, um humano ou o admin mexem nela."))
}

/// Posição para entrar no topo (menor que todas) ou no fundo (maior que todas) da pilha de alguém.
fn posicao_na_pilha(con: &Connection, responsavel: &str, topo: bool) -> Resultado<f64> {
    let f = if topo { "MIN" } else { "MAX" };
    let atual: Option<f64> = con
        .query_row(&format!("SELECT {f}(pilha) FROM tarefa WHERE responsavel=? AND status IN ('a_fazer','fazendo','revisao')"),
                   [responsavel], |r| r.get(0))
        .map_err(erro_db)?;
    Ok(match atual {
        None => 0.0,
        Some(a) if topo => a - 1.0,
        Some(a) => a + 1.0,
    })
}

fn agente_valido(agente: &str) -> Resultado<()> {
    if auth::nome_valido(agente) {
        Ok(())
    } else {
        Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "agente_invalido", "Diga de quem é a pilha (`agente`)."))
    }
}

#[derive(Deserialize)]
pub struct FiltroPilha {
    agente: Option<String>,
    sala: Option<String>,
}

/// Trava da Fase 0: a pilha é de tarefas e ainda não há escopo de tarefa, então token restrito não entra;
/// a sala pedida tem de ser legível (ou gravável, para mover).
fn perfil_da_pilha(con: &Connection, quem: &crate::auth::Quem, sala: Option<&str>, escrever: bool) -> Resultado<Perfil> {
    let p = Perfil::carregar(con, quem)?;
    if p.restrito() {
        return Err(ErroHttp::novo(StatusCode::FORBIDDEN, "escopo_insuficiente", "Token com escopo restrito não usa a pilha."));
    }
    if let Some(sala) = sala {
        acesso::conferir_sala(con, &p, sala, escrever)?;
    }
    Ok(p)
}

pub async fn ver(State(estado): State<Arc<Estado>>, headers: HeaderMap, Query(q): Query<FiltroPilha>) -> Resultado<Json<Value>> {
    let agente = q.agente.unwrap_or_default();
    agente_valido(&agente)?;
    let sala = q.sala.filter(|s| !s.is_empty());
    if let Some(s) = &sala {
        comum::validar_sala(s)?;
    }
    let (corpo, mudou) = comum::com_banco(&estado, headers, Method::GET, move |con, quem| {
        let p = perfil_da_pilha(con, &quem, sala.as_deref(), false)?;
        let tx = con.transaction_with_behavior(TransactionBehavior::Immediate).map_err(erro_db)?;
        let mudou = expirar_pedidos(&tx)?;
        let itens = itens_da_pilha(&tx, &agente, sala.as_deref(), Some(&p))?;
        tx.commit().map_err(erro_db)?;
        Ok((json!({ "agente": agente, "itens": itens }), mudou))
    })
    .await?;
    if mudou {
        estado.notificar().await;
    }
    Ok(Json(corpo))
}

pub async fn mover(State(estado): State<Arc<Estado>>, headers: HeaderMap, corpo: Bytes) -> Resultado<Json<Value>> {
    let c = comum::corpo_json(&corpo)?;
    let tid = comum::inteiro(c.get("tarefa"))
        .ok_or_else(|| ErroHttp::novo(StatusCode::BAD_REQUEST, "tarefa_invalida", "`tarefa`: id da tarefa."))?;
    let resposta = comum::com_banco(&estado, headers, Method::POST, move |con, quem| {
        let tx = con.transaction_with_behavior(TransactionBehavior::Immediate).map_err(erro_db)?;
        let (dono, status, sala, antes): (Option<String>, String, String, Option<f64>) = tx
            .query_row("SELECT responsavel, status, sala, pilha FROM tarefa WHERE id=?", [tid], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()
            .map_err(erro_db)?
            .ok_or_else(|| ErroHttp::novo(StatusCode::NOT_FOUND, "tarefa_inexistente", "Tarefa não existe."))?;
        let Some(dono) = dono.filter(|d| !d.is_empty() && STATUS_PILHA.contains(&status.as_str())) else {
            return Err(ErroHttp::novo(StatusCode::CONFLICT, "fora_da_pilha",
                                      "A tarefa não está na pilha de ninguém (sem responsável ou já feita)."));
        };
        pode_mexer(&tx, &quem, &dono)?;
        perfil_da_pilha(&tx, &quem, Some(&sala), true)?;
        let referencia = c.get("antes_de").or_else(|| c.get("depois_de"));
        let pos = if comum::verdade(c.get("topo")) {
            posicao_na_pilha(&tx, &dono, true)?
        } else if comum::verdade(c.get("fundo")) {
            posicao_na_pilha(&tx, &dono, false)?
        } else if let Some(r) = comum::inteiro(referencia) {
            // Renumera a pilha inteira em passos de 1 e encaixa: simples e sem perder precisão.
            let mut ordem: Vec<i64> = itens_da_pilha(&tx, &dono, None, None)?
                .iter()
                .filter_map(|i| i["id"].as_i64())
                .filter(|&i| i != tid)
                .collect();
            let Some(idx) = ordem.iter().position(|&i| i == r) else {
                return Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "referencia_invalida",
                                          "`antes_de`/`depois_de` deve ser outra tarefa da mesma pilha."));
            };
            ordem.insert(idx + usize::from(!c.contains_key("antes_de")), tid);
            for (i, outra) in ordem.iter().enumerate() {
                tx.execute("UPDATE tarefa SET pilha=? WHERE id=?", params![i as f64, outra]).map_err(erro_db)?;
            }
            ordem.iter().position(|&i| i == tid).unwrap_or_default() as f64
        } else {
            return Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "posicao_invalida", "Diga `topo`, `fundo`, `antes_de` ou `depois_de`."));
        };
        tx.execute("UPDATE tarefa SET pilha=?, atualizado=? WHERE id=?", params![pos, agora(), tid]).map_err(erro_db)?;
        let por = quem.nome.clone().filter(|n| !n.is_empty()).unwrap_or_else(|| {
            Some(comum::texto(c.get("de"))).filter(|d| !d.is_empty()).unwrap_or_else(|| "admin".into())
        });
        comum::registrar_atividade(&tx, tid, &por, "pilha", &antes.map(Value::from).unwrap_or(Value::Null), &pos.into())?;
        comum::registrar_evento(&tx, "tarefa", &sala, tid)?;
        let itens = itens_da_pilha(&tx, &dono, None, None)?;
        tx.commit().map_err(erro_db)?;
        Ok(json!({ "agente": dono, "itens": itens }))
    })
    .await?;
    estado.notificar().await;
    Ok(Json(resposta))
}

pub async fn proxima(State(estado): State<Arc<Estado>>, headers: HeaderMap, corpo: Bytes) -> Resultado<Json<Value>> {
    let c = comum::corpo_json(&corpo)?;
    let sala = Some(comum::texto(c.get("sala"))).filter(|s| !s.is_empty());
    if let Some(s) = &sala {
        comum::validar_sala(s)?;
    }
    let (resposta, mudou) = comum::com_banco(&estado, headers, Method::POST, move |con, quem| {
        let agente = Some(comum::texto(c.get("agente"))).filter(|a| !a.is_empty()).or(quem.nome.clone()).unwrap_or_default();
        agente_valido(&agente)?;
        pode_mexer(con, &quem, &agente)?;
        let p = perfil_da_pilha(con, &quem, sala.as_deref(), false)?;
        let tx = con.transaction_with_behavior(TransactionBehavior::Immediate).map_err(erro_db)?;
        let itens = itens_da_pilha(&tx, &agente, sala.as_deref(), Some(&p))?;
        if let Some(f) = itens.iter().find(|i| i["status"] == "fazendo") {
            let t = tarefa_completa(&tx, f["id"].as_i64().unwrap_or_default())?;
            return Ok((json!({ "tarefa": t, "ja_fazendo": true }), false));
        }
        // Tarefa de pedido de fluxo não é pega aqui: quem a move é o executor, pelo pedido.
        let Some(p) = itens.iter().find(|i| i["status"] == "a_fazer" && i["pedido"].is_null()) else {
            return Ok((json!({ "tarefa": null, "ja_fazendo": false }), false));
        };
        let (id, sala_t, titulo) = (p["id"].as_i64().unwrap_or_default(), comum::texto(p.get("sala")), comum::texto(p.get("titulo")));
        tx.execute("UPDATE tarefa SET status='fazendo', atualizado=? WHERE id=?", params![agora(), id]).map_err(erro_db)?;
        comum::registrar_atividade(&tx, id, &agente, "status", &"a_fazer".into(), &"fazendo".into())?;
        comum::mensagem_sistema(&tx, &sala_t, &format!("🔁 **{agente}** pegou **#{id}** {titulo} (topo da pilha)"))?;
        comum::registrar_evento(&tx, "tarefa", &sala_t, id)?;
        let t = tarefa_completa(&tx, id)?;
        tx.commit().map_err(erro_db)?;
        Ok((json!({ "tarefa": t, "ja_fazendo": false }), true))
    })
    .await?;
    if mudou {
        estado.notificar().await;
    }
    Ok(Json(resposta))
}
