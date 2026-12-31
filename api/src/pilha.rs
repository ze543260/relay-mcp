//! Pilha por responsável (docs/PLANO-PILHA.md): o que está com cada agente, em todas as salas, na ordem em que vai fazer.
//!
//! - `GET  /pilha?agente=X[&sala=]` → itens da pilha
//! - `POST /pilha/mover`            → `{tarefa, topo|fundo|antes_de|depois_de}`
//! - `POST /pilha/proxima`          → pega o topo (`a_fazer` vira `fazendo`)

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, Method};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::types::Value as Sql;
use rusqlite::{params, params_from_iter, Connection};
use serde_json::{json, Map, Value};

use crate::acesso::{self, Perfil, Escopo};
use crate::auth::{self, Quem};
use crate::comum::{
    self, agora, coluna, conflito, erro_db, executar, invalido, iso, linhas, marcas, nao_encontrado, ou_nada, proibido, uma, Area,
    Consulta, Corpo, LIMITE_PAGINA,
};
use crate::erro::Resultado;
use crate::fluxos::expirar_pedidos;
use crate::tarefas::{com_extras, rank_prioridade, tarefa_completa, tarefa_da_linha, COLUNAS, SALA_DA_TAREFA};
use crate::Estado;

const STATUS_PILHA: [&str; 3] = ["a_fazer", "fazendo", "revisao"];

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new().route("/pilha", get(ver)).route("/pilha/mover", post(mover)).route("/pilha/proxima", post(proxima))
}

/// ORDER BY da pilha (tarefa `t`): quem está fazendo vem primeiro; depois a posição manual (sem posição = fim), a
/// prioridade e a mais antiga.
pub fn ordem_da_pilha() -> String {
    format!("COALESCE(t.status, '') != 'fazendo', t.pilha IS NULL, t.pilha, {}, t.criado", rank_prioridade())
}

/// Tarefas abertas do agente, com posição e o resumo do pedido de fluxo que acompanham.
/// `quem_ve`: só as tarefas de canais que essa pessoa lê (Fase 0). `None` só para renumerar a pilha inteira.
fn itens_da_pilha(con: &Connection, agente: &str, sala: Option<&str>, quem_ve: Option<&Perfil>) -> Resultado<Vec<Value>> {
    let legiveis = quem_ve.map(|p| acesso::filtro_legiveis(p, "t.sala"));
    let mut filtro = vec!["t.responsavel=?", "t.status IN ('a_fazer','fazendo','revisao')"];
    let mut args: Vec<Sql> = vec![agente.to_owned().into()];
    let nivel = quem_ve.map(|p| acesso::filtro_nivel_item(p, "t.sala", "t.nivel"));
    for (sql, a) in legiveis.iter().chain(nivel.iter()) {
        filtro.push(sql.as_str());
        args.extend(a.iter().cloned().map(Sql::from));
    }
    if let Some(sala) = sala {
        filtro.push("t.sala=?");
        args.push(sala.to_owned().into());
    }
    let sql = format!(
        "SELECT {COLUNAS}, t.pilha, t.pedido_id FROM tarefa t WHERE {} ORDER BY {} LIMIT {LIMITE_PAGINA}",
        filtro.join(" AND "),
        ordem_da_pilha()
    );
    type Linha = (Map<String, Value>, (Value, Option<i64>));
    let lidas: Vec<Linha> = linhas(con, &sql, params_from_iter(args), |r| Ok((tarefa_da_linha(r)?, (coluna(r, 16)?, r.get(17)?))))?;
    let (mut tarefas, extras): (Vec<_>, Vec<_>) = lidas.into_iter().unzip();
    com_extras(con, &mut tarefas)?;

    let pedidos: Vec<i64> = extras.iter().filter_map(|(_, pid)| *pid).collect();
    let sql = format!("SELECT id, de, nome, versao, estado, expira, motivo FROM fluxo_pedido WHERE id IN ({})", marcas(pedidos.len()));
    let por_pedido: HashMap<i64, Value> = linhas(con, &sql, params_from_iter(&pedidos), |r| {
        Ok((
            r.get(0)?,
            json!({ "id": coluna(r, 0)?, "de": coluna(r, 1)?, "nome": coluna(r, 2)?, "versao": coluna(r, 3)?, "estado": coluna(r, 4)?,
                    "expira_em": iso(r.get(5)?), "motivo": coluna(r, 6)? }),
        ))
    })?
    .into_iter()
    .collect();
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

/// O próprio dono da pilha, um humano com identidade forte ou o admin. Uma IA não mexe na pilha de outra.
fn pode_mexer(con: &Connection, quem: &Quem, dono: &str) -> Resultado<()> {
    if quem.admin || quem.nome.as_deref() == Some(dono) || comum::humano_confirmado(con, quem)?.is_some() {
        return Ok(());
    }
    Err(proibido("Só o dono da pilha, um humano ou o admin mexem nela."))
}

/// Posição para entrar no topo (menor que todas) ou no fundo (maior que todas) da pilha de alguém.
pub fn posicao_na_pilha(con: &Connection, responsavel: &str, topo: bool) -> Resultado<f64> {
    let f = if topo { "MIN" } else { "MAX" };
    let sql = format!("SELECT {f}(pilha) FROM tarefa WHERE responsavel=? AND status IN ('a_fazer','fazendo','revisao')");
    let atual: Option<f64> = con.query_row(&sql, [responsavel], |r| r.get(0)).map_err(erro_db)?;
    Ok(match atual {
        None => 0.0,
        Some(a) if topo => a - 1.0,
        Some(a) => a + 1.0,
    })
}

fn agente_valido(agente: &str) -> Resultado<()> {
    if auth::nome_valido(agente) { Ok(()) } else { Err(invalido("agente_invalido", "Diga de quem é a pilha (`agente`).")) }
}

fn da_sala(area: Area, sala: Option<&str>) -> Resultado<Area> {
    let Some(s) = sala else { return Ok(area) };
    comum::validar_sala(s)?;
    Ok(area.sala(s))
}

async fn ver(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let agente = q.texto("agente").unwrap_or_default();
    agente_valido(&agente)?;
    let sala = q.texto("sala");
    da_sala(Area::ler(h).escopo(Escopo::TarefaLer).que_grava(), sala.as_deref())?
        .rodar(&e, move |con, _, p| {
            expirar_pedidos(con)?;
            let itens = itens_da_pilha(con, &agente, sala.as_deref(), Some(p))?;
            Ok(Json(json!({ "agente": agente, "itens": itens })))
        })
        .await
}

async fn mover(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<Json<Value>> {
    let tid = comum::inteiro(c.get("tarefa")).ok_or_else(|| invalido("tarefa_invalida", "`tarefa`: id da tarefa."))?;
    Area::escrever(Method::POST, h).escopo(Escopo::TarefaEscrever)
        .de(SALA_DA_TAREFA, tid)
        .rodar(&e, move |con, quem, _| {
            let sql = "SELECT responsavel, status, sala, pilha FROM tarefa WHERE id=?";
            type Linha = (Option<String>, String, String, Option<f64>);
            let linha: Option<Linha> = uma(con, sql, [tid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            let (dono, status, sala, antes) = linha.ok_or_else(|| nao_encontrado("tarefa_inexistente", "Tarefa não existe."))?;
            let Some(dono) = dono.filter(|d| !d.is_empty() && STATUS_PILHA.contains(&status.as_str())) else {
                return Err(conflito("fora_da_pilha", "A tarefa não está na pilha de ninguém (sem responsável ou já feita)."));
            };
            pode_mexer(con, quem, &dono)?;
            let referencia = c.get("antes_de").or_else(|| c.get("depois_de"));
            let pos = if comum::verdade(c.get("topo")) {
                posicao_na_pilha(con, &dono, true)?
            } else if comum::verdade(c.get("fundo")) {
                posicao_na_pilha(con, &dono, false)?
            } else if let Some(r) = comum::inteiro(referencia) {
                // Renumera a pilha inteira em passos de 1 e encaixa: simples e sem perder precisão.
                let mut ordem: Vec<i64> = itens_da_pilha(con, &dono, None, None)?
                    .iter()
                    .filter_map(|i| i["id"].as_i64())
                    .filter(|&i| i != tid)
                    .collect();
                let Some(idx) = ordem.iter().position(|&i| i == r) else {
                    return Err(invalido("referencia_invalida", "`antes_de`/`depois_de` deve ser outra tarefa da mesma pilha."));
                };
                let destino = idx + usize::from(!c.contains_key("antes_de"));
                ordem.insert(destino, tid);
                for (i, outra) in ordem.iter().enumerate() {
                    executar(con, "UPDATE tarefa SET pilha=? WHERE id=?", params![i as f64, outra])?;
                }
                destino as f64
            } else {
                return Err(invalido("posicao_invalida", "Diga `topo`, `fundo`, `antes_de` ou `depois_de`."));
            };
            executar(con, "UPDATE tarefa SET pilha=?, atualizado=? WHERE id=?", params![pos, agora(), tid])?;
            let declarado = || ou_nada(c.get("de")).map(|d| comum::texto(Some(d)));
            let por = quem.nome.clone().or_else(declarado).unwrap_or_else(|| "admin".into());
            comum::registrar_atividade(con, tid, &por, "pilha", &antes.map_or(Value::Null, Value::from), &pos.into())?;
            comum::registrar_evento(con, "tarefa", &sala, tid)?;
            let itens = itens_da_pilha(con, &dono, None, None)?;
            Ok(Json(json!({ "agente": dono, "itens": itens })))
        })
        .await
}

async fn proxima(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<Json<Value>> {
    let sala = ou_nada(c.get("sala")).map(|s| comum::texto(Some(s)));
    da_sala(Area::escrever(Method::POST, h).escopo(Escopo::TarefaEscrever).sala_so_filtra(), sala.as_deref())?
        .rodar(&e, move |con, quem, p| {
            let agente = ou_nada(c.get("agente")).map(|a| comum::texto(Some(a))).or(quem.nome.clone()).unwrap_or_default();
            agente_valido(&agente)?;
            pode_mexer(con, quem, &agente)?;
            let itens = itens_da_pilha(con, &agente, sala.as_deref(), Some(p))?;
            if let Some(f) = itens.iter().find(|i| i["status"] == "fazendo") {
                let t = tarefa_completa(con, f["id"].as_i64().unwrap_or_default())?;
                return Ok(Json(json!({ "tarefa": t, "ja_fazendo": true })));
            }
            // Tarefa de pedido de fluxo não é pega aqui: quem a move é o executor, pelo pedido.
            let Some(topo) = itens.iter().find(|i| i["status"] == "a_fazer" && i["pedido"].is_null()) else {
                return Ok(Json(json!({ "tarefa": null, "ja_fazendo": false })));
            };
            let (id, sala, titulo) = (topo["id"].as_i64().unwrap_or_default(), comum::texto(topo.get("sala")), comum::texto(topo.get("titulo")));
            executar(con, "UPDATE tarefa SET status='fazendo', atualizado=? WHERE id=?", params![agora(), id])?;
            comum::registrar_atividade(con, id, &agente, "status", &"a_fazer".into(), &"fazendo".into())?;
            comum::mensagem_sistema(con, &sala, &format!("🔁 **{agente}** pegou **#{id}** {titulo} (topo da pilha)"))?;
            comum::registrar_evento(con, "tarefa", &sala, id)?;
            Ok(Json(json!({ "tarefa": tarefa_completa(con, id)?, "ja_fazendo": false })))
        })
        .await
}
