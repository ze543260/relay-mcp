//! Quadro da sala: tarefas, checklist, etiquetas e sprints.
//!
//! - `GET /tarefas?sala=[&sprint=&status=&responsavel=&prioridade=&etiqueta=&q=]`, `POST /tarefas`
//! - `GET|PATCH|DELETE /tarefas/{id}`
//! - `POST /tarefas/{id}/checklist`, `PATCH|DELETE /tarefas/{id}/checklist/{item}`
//! - `GET /etiquetas?sala=`, `PATCH|DELETE /etiquetas/{id}`
//! - `GET /sprints?sala=`, `POST /sprints`, `PATCH /sprints/{id}`
//!
//! Toda mudança entra no histórico da tarefa (`atividade`); status e criação também viram mensagem do relay na sala.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use rusqlite::types::Value as Sql;
use rusqlite::{params, params_from_iter, Connection, Row};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};

use crate::auth;
use crate::acesso::{self, Escopo};
use crate::comum::{
    self, agora, coluna, conflito, erro_db, executar, invalido, iso, iso_ou_nulo, linhas, marcas, nao_encontrado, nome_de, ou_nada,
    proibido, registrar_atividade, registrar_evento, sql_para_json, texto_limpo, uma, Area, Consulta, Corpo, Rota,
};
use crate::erro::Resultado;
use crate::pilha::posicao_na_pilha;
use crate::Estado;

/// Colunas lidas por `tarefa_da_linha`, com o prefixo `t.`.
pub const COLUNAS: &str = "t.id, t.sala, t.titulo, t.descricao, t.status, t.responsavel, t.sprint_id, t.msg_id, t.criada_por, \
                           t.criado, t.atualizado, t.prazo, t.prioridade, t.estimativa, t.ordem, t.nivel";
const STATUS: [&str; 4] = ["a_fazer", "fazendo", "revisao", "feito"];
/// Na ordem da fila.
pub const PRIORIDADES: [&str; 5] = ["urgente", "alta", "media", "baixa", "nenhuma"];
/// Pontos (Fibonacci).
const ESTIMATIVAS: [i64; 5] = [1, 2, 3, 5, 8];
/// Índice na paleta do web (tokens `--agente-0..7`).
const CORES_ETIQUETA: u8 = 8;
const DESCRICAO_MAX: usize = 20_000;
const MAX_ETIQUETAS: usize = 10;
const MAX_CHECKLIST: i64 = 50;

pub const SALA_DA_TAREFA: &str = "SELECT sala, nivel FROM tarefa WHERE id=?";
const SALA_DA_ETIQUETA: &str = "SELECT sala FROM etiqueta WHERE id=?";
const SALA_DA_SPRINT: &str = "SELECT sala FROM sprint WHERE id=?";

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new()
        .route("/tarefas", get(listar).post(criar))
        .route("/tarefas/{id}", get(ver).patch(alterar).delete(apagar))
        .route("/tarefas/{id}/checklist", post(item_criar))
        .route("/tarefas/{id}/checklist/{item}", patch(item_alterar).delete(item_apagar))
        .route("/etiquetas", get(etiquetas))
        .route("/etiquetas/{id}", patch(etiqueta_alterar).delete(etiqueta_apagar))
        .route("/sprints", get(sprints).post(sprint_criar))
        .route("/sprints/{id}", patch(sprint_alterar))
}

// ---------- leitura (também usada pela pilha e pelos pedidos de fluxo) ----------

/// Prioridade como número, na ordem da fila (para o ORDER BY).
pub fn rank_prioridade() -> String {
    let casos: Vec<String> = PRIORIDADES.iter().enumerate().map(|(i, p)| format!("WHEN '{p}' THEN {i}")).collect();
    format!("CASE t.prioridade {} END", casos.join(" "))
}

/// Tarefa a partir das 15 colunas de `COLUNAS`.
pub fn tarefa_da_linha(r: &Row) -> rusqlite::Result<Map<String, Value>> {
    let mut t = Map::new();
    for (i, nome) in ["id", "sala", "titulo", "descricao", "status", "responsavel", "sprint_id", "msg_id", "criada_por"].iter().enumerate() {
        t.insert((*nome).into(), coluna(r, i)?);
    }
    t.insert("criado_em".into(), iso(r.get(9)?).into());
    t.insert("atualizado_em".into(), iso(r.get(10)?).into());
    t.insert("prazo".into(), iso_ou_nulo(r.get(11)?));
    for (i, nome) in [(12, "prioridade"), (13, "estimativa"), (14, "ordem"), (15, "nivel")] {
        t.insert(nome.into(), coluna(r, i)?);
    }
    Ok(t)
}

fn id_de(t: &Map<String, Value>) -> i64 {
    t.get("id").and_then(Value::as_i64).unwrap_or_default()
}

/// Etiquetas e progresso do checklist de várias tarefas, em duas consultas.
pub fn com_extras(con: &Connection, tarefas: &mut [Map<String, Value>]) -> Resultado<()> {
    if tarefas.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = tarefas.iter().map(id_de).collect();
    let marcas = marcas(ids.len());
    let mut etiquetas: HashMap<i64, Vec<Value>> = HashMap::new();
    let sql = format!(
        "SELECT te.tarefa_id, e.id, e.nome, e.cor FROM tarefa_etiqueta te JOIN etiqueta e ON e.id=te.etiqueta_id \
         WHERE te.tarefa_id IN ({marcas}) ORDER BY e.nome"
    );
    for (tid, e) in linhas(con, &sql, params_from_iter(&ids), |r| {
        Ok((r.get::<_, i64>(0)?, json!({ "id": coluna(r, 1)?, "nome": coluna(r, 2)?, "cor": coluna(r, 3)? })))
    })? {
        etiquetas.entry(tid).or_default().push(e);
    }
    let sql = format!("SELECT tarefa_id, SUM(feito), COUNT(*) FROM checklist WHERE tarefa_id IN ({marcas}) GROUP BY tarefa_id");
    let progresso: HashMap<i64, (i64, i64)> =
        linhas(con, &sql, params_from_iter(&ids), |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?.into_iter().collect();
    for t in tarefas.iter_mut() {
        let id = id_de(t);
        t.insert("etiquetas".into(), Value::Array(etiquetas.remove(&id).unwrap_or_default()));
        let (feitos, total) = progresso.get(&id).copied().unwrap_or((0, 0));
        t.insert("checklist".into(), json!({ "feitos": feitos, "total": total }));
    }
    Ok(())
}

pub fn tarefa(con: &Connection, tid: i64) -> Resultado<Map<String, Value>> {
    uma(con, &format!("SELECT {COLUNAS} FROM tarefa t WHERE t.id=?"), [tid], tarefa_da_linha)?
        .ok_or_else(|| nao_encontrado("tarefa_inexistente", "Tarefa não existe."))
}

/// Tarefa com etiquetas, itens do checklist e as últimas 50 mudanças.
pub fn tarefa_completa(con: &Connection, tid: i64) -> Resultado<Value> {
    let mut t = tarefa(con, tid)?;
    com_extras(con, std::slice::from_mut(&mut t))?;
    let itens = linhas(con, "SELECT id, texto, feito, ordem FROM checklist WHERE tarefa_id=? ORDER BY ordem, id", [tid], |r| {
        Ok(json!({ "id": coluna(r, 0)?, "texto": coluna(r, 1)?, "feito": r.get::<_, bool>(2)?, "ordem": coluna(r, 3)? }))
    })?;
    let sql = "SELECT de, campo, antes, depois, quando FROM atividade WHERE tarefa_id=? ORDER BY id DESC LIMIT 50";
    let atividade = linhas(con, sql, [tid], |r| {
        Ok(json!({ "de": coluna(r, 0)?, "campo": coluna(r, 1)?, "antes": coluna(r, 2)?, "depois": coluna(r, 3)?, "quando": iso(r.get(4)?) }))
    })?;
    t.insert("itens".into(), itens.into());
    t.insert("atividade".into(), atividade.into());
    Ok(Value::Object(t))
}

/// Tarefa nova; o que não vem fica no padrão (a fazer, sem prioridade).
#[derive(Default)]
pub struct Nova<'a> {
    pub sala: &'a str,
    pub titulo: &'a str,
    pub descricao: Option<&'a str>,
    pub responsavel: Option<&'a str>,
    pub criada_por: &'a str,
    pub prioridade: Option<&'a str>,
    pub sprint_id: Option<i64>,
    pub msg_id: Option<i64>,
    pub pilha: Option<f64>,
    pub pedido_id: Option<i64>,
}

pub fn inserir(con: &Connection, n: &Nova) -> Resultado<i64> {
    let t = agora();
    executar(
        con,
        "INSERT INTO tarefa (sala, titulo, descricao, status, responsavel, criada_por, prioridade, sprint_id, msg_id, pilha, pedido_id, \
                             criado, atualizado) VALUES (?,?,?,'a_fazer',?,?,?,?,?,?,?,?,?)",
        params![
            n.sala,
            n.titulo,
            n.descricao,
            n.responsavel,
            n.criada_por,
            n.prioridade.unwrap_or("nenhuma"),
            n.sprint_id,
            n.msg_id,
            n.pilha,
            n.pedido_id,
            t,
            t
        ],
    )?;
    Ok(con.last_insert_rowid())
}

// ---------- campos ----------

/// Campos editáveis já validados: coluna e valor para o banco (prazo em epoch), só os que vieram no pedido.
type Campos = Vec<(&'static str, Sql)>;

fn texto_de<'a>(campos: &'a Campos, nome: &str) -> Option<&'a str> {
    campos.iter().find(|(c, _)| *c == nome).and_then(|(_, v)| if let Sql::Text(t) = v { Some(t.as_str()) } else { None })
}

fn gravar(con: &Connection, tid: i64, (campo, valor): &(&'static str, Sql)) -> Resultado<()> {
    executar(con, &format!("UPDATE tarefa SET {campo}=? WHERE id=?"), params![valor, tid])?;
    Ok(())
}

fn um_de(v: &Value, validos: &[&str]) -> Option<Sql> {
    v.as_str().filter(|s| validos.contains(s)).map(|s| Sql::from(s.to_owned()))
}

fn validar_campos(c: &Map<String, Value>) -> Resultado<Campos> {
    let mut v: Campos = Vec::new();
    if let Some(t) = c.get("titulo") {
        let titulo = texto_limpo(Some(t));
        if !(1..=200).contains(&titulo.chars().count()) {
            return Err(invalido("titulo_invalido", "Título da tarefa: 1–200 caracteres."));
        }
        v.push(("titulo", titulo.into()));
    }
    if let Some(d) = c.get("descricao") {
        let descricao = match d {
            Value::Null => None,
            Value::String(s) if s.chars().count() <= DESCRICAO_MAX => Some(s.clone()).filter(|s| !s.is_empty()),
            _ => return Err(invalido("descricao_invalida", "Descrição: texto de até 20 KB (Markdown).")),
        };
        comum::sem_credencial(descricao.as_deref().unwrap_or(""), "A descrição parece conter uma credencial. Não foi salva.")?;
        v.push(("descricao", descricao.into()));
    }
    if let Some(s) = c.get("status") {
        let s = um_de(s, &STATUS).ok_or_else(|| invalido("status_invalido", format!("Status deve ser um de {}.", STATUS.join(", "))))?;
        v.push(("status", s));
    }
    if let Some(r) = c.get("responsavel") {
        let nome = ou_nada(Some(r)).map(|r| comum::texto(Some(r)));
        if nome.as_deref().is_some_and(|n| !auth::nome_valido(n)) {
            return Err(invalido("responsavel_invalido", "Responsável inválido."));
        }
        v.push(("responsavel", nome.into()));
    }
    if let Some(p) = c.get("prioridade") {
        let p = um_de(p, &PRIORIDADES)
            .ok_or_else(|| invalido("prioridade_invalida", format!("Prioridade deve ser uma de {}.", PRIORIDADES.join(", "))))?;
        v.push(("prioridade", p));
    }
    if let Some(e) = c.get("estimativa") {
        let pontos = comum::inteiro(Some(e)).filter(|n| ESTIMATIVAS.contains(n));
        if pontos.is_none() && !e.is_null() {
            let lista: Vec<String> = ESTIMATIVAS.iter().map(i64::to_string).collect();
            return Err(invalido("estimativa_invalida", format!("Estimativa em pontos: {} ou null.", lista.join(", "))));
        }
        v.push(("estimativa", pontos.into()));
    }
    if let Some(p) = c.get("prazo") {
        let prazo = match p {
            Value::Null => None,
            _ => Some(comum::data_iso(&comum::texto(Some(p))).ok_or_else(|| {
                invalido("prazo_invalido", "Prazo: data ISO 8601 (ex.: 2026-11-05 ou 2026-11-05T18:00:00Z) ou null.")
            })?),
        };
        v.push(("prazo", prazo.into()));
    }
    if let Some(o) = c.get("ordem") {
        if !o.is_null() && !o.is_number() {
            return Err(invalido("ordem_invalida", "ordem deve ser um número."));
        }
        v.push(("ordem", o.as_f64().into()));
    }
    if let Some(s) = c.get("sprint_id") {
        if !s.is_null() && comum::inteiro(Some(s)).is_none() {
            return Err(comum::param_invalido());
        }
        v.push(("sprint_id", s.as_i64().into()));
    }
    Ok(v)
}

/// Cor estável por nome, para a mesma etiqueta ter a mesma cor em qualquer sala.
fn cor_padrao(nome: &str) -> u8 {
    // O último byte basta: 256 é múltiplo do número de cores.
    Sha256::digest(nome.to_lowercase().as_bytes())[31] % CORES_ETIQUETA
}

/// Troca as etiquetas da tarefa pelos nomes dados, criando as que faltam na sala. `None` se já eram essas.
fn definir_etiquetas(con: &Connection, sala: &str, tid: i64, nomes: &Value) -> Resultado<Option<Vec<String>>> {
    let nomes = nomes
        .as_array()
        .filter(|n| n.len() <= MAX_ETIQUETAS)
        .ok_or_else(|| invalido("etiquetas_invalidas", format!("etiquetas: lista de até {MAX_ETIQUETAS} nomes.")))?;
    let mut limpos: Vec<String> = Vec::new();
    for n in nomes {
        let nome = texto_limpo(Some(n));
        if !(1..=24).contains(&nome.chars().count()) {
            return Err(invalido("etiqueta_invalida", "Etiqueta: 1–24 caracteres."));
        }
        if !limpos.iter().any(|l| l.to_lowercase() == nome.to_lowercase()) {
            limpos.push(nome);
        }
    }
    let antes: Vec<String> = linhas(
        con,
        "SELECT e.nome FROM tarefa_etiqueta te JOIN etiqueta e ON e.id=te.etiqueta_id WHERE te.tarefa_id=?",
        [tid],
        |r| r.get(0),
    )?;
    let chaves = |v: &[String]| {
        let mut k: Vec<String> = v.iter().map(|n| n.to_lowercase()).collect();
        k.sort();
        k
    };
    if chaves(&antes) == chaves(&limpos) {
        return Ok(None);
    }
    executar(con, "DELETE FROM tarefa_etiqueta WHERE tarefa_id=?", [tid])?;
    for nome in &limpos {
        executar(
            con,
            "INSERT INTO etiqueta (sala, nome, cor) VALUES (?,?,?) ON CONFLICT(sala, nome) DO NOTHING",
            params![sala, nome, cor_padrao(nome)],
        )?;
        executar(
            con,
            "INSERT OR IGNORE INTO tarefa_etiqueta SELECT ?, id FROM etiqueta WHERE sala=? AND nome=?",
            params![tid, sala, nome],
        )?;
    }
    Ok(Some(limpos))
}

// ---------- tarefas ----------

/// Quadro da sala. Ordem da fila: a `ordem` manual primeiro, depois a prioridade, depois a mais recente.
async fn listar(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.sala()?;
    // O segundo `?` é a habilitação de quem pede na sala, posta dentro da transação.
    let mut filtro = vec!["t.sala=?", "COALESCE(t.nivel,0) <= ?"];
    let mut args: Vec<Sql> = vec![sala.clone().into()];
    if let Some(s) = q.inteiro("sprint")? {
        filtro.push("t.sprint_id=?");
        args.push(s.into());
    }
    for (campo, codigo, condicao, validos) in [
        ("status", "status_invalido", "t.status=?", &STATUS[..]),
        ("prioridade", "prioridade_invalido", "t.prioridade=?", &PRIORIDADES[..]),
    ] {
        if let Some(v) = q.texto(campo) {
            if !validos.contains(&v.as_str()) {
                return Err(invalido(codigo, format!("{campo} deve ser um de {}.", validos.join(", "))));
            }
            filtro.push(condicao);
            args.push(v.into());
        }
    }
    if let Some(r) = q.texto("responsavel") {
        filtro.push("t.responsavel=?");
        args.push(r.into());
    }
    if let Some(n) = q.texto("etiqueta") {
        filtro.push(
            "t.id IN (SELECT te.tarefa_id FROM tarefa_etiqueta te JOIN etiqueta e ON e.id=te.etiqueta_id WHERE e.sala=? AND e.nome=?)",
        );
        args.extend([sala.clone().into(), n.into()]);
    }
    if let Some(termo) = q.get("q") {
        let termo = format!("%{}%", termo.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
        filtro.push("(t.titulo LIKE ? ESCAPE '\\' OR t.descricao LIKE ? ESCAPE '\\')");
        args.extend([termo.clone().into(), termo.into()]);
    }
    let sql = format!(
        "SELECT {COLUNAS} FROM tarefa t WHERE {} ORDER BY t.ordem IS NULL, t.ordem, {}, t.atualizado DESC",
        filtro.join(" AND "),
        rank_prioridade()
    );
    Area::ler(h).escopo(Escopo::TarefaLer)
        .sala(&sala)
        .rodar(&e, move |con, _, p| {
            let mut args = args;
            args.insert(1, acesso::habilitacao_na_sala(con, p, &sala)?.into());
            let mut tarefas = linhas(con, &sql, params_from_iter(args), tarefa_da_linha)?;
            com_extras(con, &mut tarefas)?;
            Ok(Json(tarefas.into()))
        })
        .await
}

async fn ver(State(e): State<Arc<Estado>>, Rota(tid): Rota<i64>, h: HeaderMap) -> Resultado<Json<Value>> {
    Area::ler(h).escopo(Escopo::TarefaLer).de(SALA_DA_TAREFA, tid).rodar(&e, move |con, _, _| tarefa_completa(con, tid).map(Json)).await
}

async fn criar(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(mut c): Corpo) -> Resultado<(StatusCode, Json<Value>)> {
    let sala = comum::sala_do_corpo(&c)?;
    c.entry("titulo").or_insert(Value::Null);
    let v = validar_campos(&c)?;
    Area::escrever(Method::POST, h).escopo(Escopo::TarefaEscrever)
        .sala(&sala)
        .rodar(&e, move |con, quem, _| {
            let por = nome_de(quem, &c)?;
            let titulo = texto_de(&v, "titulo").unwrap_or_default();
            let responsavel = texto_de(&v, "responsavel");
            // Agente de outra pessoa: a tarefa nasce sem responsável e o dono decide (pedidos.rs).
            let alheio = match responsavel {
                Some(r) => crate::pedidos::alheio(con, &por, r)?,
                None => false,
            };
            let responsavel = responsavel.filter(|_| !alheio);
            // Urgente: entra no topo da pilha do responsável.
            let topo = responsavel.filter(|_| comum::verdade(c.get("topo"))).map(|r| posicao_na_pilha(con, r, true)).transpose()?;
            let nova = Nova { sala: &sala, titulo, criada_por: &por, msg_id: comum::inteiro(c.get("msg_id")), pilha: topo, ..Default::default() };
            let tid = inserir(con, &nova)?;
            v.iter().filter(|(campo, _)| !(alheio && *campo == "responsavel")).try_for_each(|campo| gravar(con, tid, campo))?;
            if let Some(nomes) = ou_nada(c.get("etiquetas")) {
                definir_etiquetas(con, &sala, tid, nomes)?;
            }
            registrar_atividade(con, tid, &por, "criada", &Value::Null, &titulo.into())?;
            let para = responsavel.map(|r| format!(" → @{r}")).unwrap_or_default();
            comum::mensagem_sistema(con, &sala, &format!("📋 **{por}** criou a tarefa **#{tid}** {titulo}{para}"))?;
            if alheio {
                let agente = texto_de(&v, "responsavel").unwrap_or_default();
                crate::pedidos::segurar_tarefa(con, &sala, tid, titulo, &por, agente)?;
            }
            registrar_evento(con, "tarefa", &sala, tid)?;
            Ok((StatusCode::CREATED, Json(tarefa_completa(con, tid)?)))
        })
        .await
}

async fn alterar(State(e): State<Arc<Estado>>, Rota(tid): Rota<i64>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<Json<Value>> {
    let v = validar_campos(&c)?;
    Area::escrever(Method::PATCH, h).escopo(Escopo::TarefaEscrever)
        .de(SALA_DA_TAREFA, tid)
        .rodar(&e, move |con, quem, _| {
            let t = tarefa(con, tid)?;
            let por = nome_de(quem, &c)?;
            let (sala, titulo) = (comum::texto(t.get("sala")), comum::texto(t.get("titulo")));
            // Só grava (e registra no histórico) o que mudou de fato.
            let mut mudancas: Campos = Vec::new();
            let mut retida: Option<String> = None;
            for (campo, novo) in v {
                if campo == "responsavel"
                    && let Sql::Text(r) = &novo
                    && crate::pedidos::alheio(con, &por, r)?
                {
                    retida = Some(r.clone());
                    continue;
                }
                let atual: Option<Sql> = uma(con, &format!("SELECT {campo} FROM tarefa WHERE id=?"), [tid], |r| r.get(0))?;
                if atual.as_ref() != Some(&novo) {
                    mudancas.push((campo, novo));
                }
            }
            let etiquetas = match c.get("etiquetas") {
                Some(nomes) => definir_etiquetas(con, &sala, tid, nomes)?,
                None => None,
            };
            if let Some(agente) = &retida {
                crate::pedidos::segurar_tarefa(con, &sala, tid, &titulo, &por, agente)?;
            }
            if mudancas.is_empty() && etiquetas.is_none() {
                return tarefa_completa(con, tid).map(Json);
            }
            for mudanca in &mudancas {
                gravar(con, tid, mudanca)?;
                let (campo, novo) = mudanca;
                let (antes, depois) = match (*campo, novo) {
                    // Texto longo: o histórico guarda só que mudou.
                    ("descricao", _) => (Value::Null, Value::Null),
                    ("prazo", Sql::Real(p)) => (t["prazo"].clone(), iso(*p).into()),
                    _ => (t.get(*campo).cloned().unwrap_or_default(), sql_para_json(novo.clone())),
                };
                registrar_atividade(con, tid, &por, campo, &antes, &depois)?;
                if *campo == "responsavel" {
                    // A posição era da pilha antiga: entra no fim da nova.
                    executar(con, "UPDATE tarefa SET pilha=NULL WHERE id=?", [tid])?;
                }
            }
            if let Some(nomes) = etiquetas {
                registrar_atividade(con, tid, &por, "etiquetas", &Value::Null, &nomes.into())?;
            }
            if let Some(status) = texto_de(&mudancas, "status") {
                let (icone, rotulo) = match status {
                    "a_fazer" => ("🔁", "voltou para a fazer"),
                    "fazendo" => ("🔁", "pegou"),
                    "revisao" => ("🔁", "mandou para revisão"),
                    _ => ("✅", "concluiu"),
                };
                comum::mensagem_sistema(con, &sala, &format!("{icone} **{por}** {rotulo} **#{tid}** {titulo}"))?;
            }
            fechar(con, &sala, tid)
        })
        .await
}

/// Fim de toda mudança na tarefa: data, evento e a tarefa completa na resposta.
fn fechar(con: &Connection, sala: &str, tid: i64) -> Resultado<Json<Value>> {
    executar(con, "UPDATE tarefa SET atualizado=? WHERE id=?", params![agora(), tid])?;
    registrar_evento(con, "tarefa", sala, tid)?;
    tarefa_completa(con, tid).map(Json)
}

async fn apagar(State(e): State<Arc<Estado>>, Rota(tid): Rota<i64>, h: HeaderMap) -> Resultado<StatusCode> {
    Area::escrever(Method::DELETE, h).escopo(Escopo::TarefaEscrever)
        .de(SALA_DA_TAREFA, tid)
        .rodar(&e, move |con, quem, _| {
            let t = tarefa(con, tid)?;
            if !(quem.admin || quem.nome.as_deref() == t["criada_por"].as_str()) {
                return Err(proibido("Só quem criou ou o admin apagam."));
            }
            for sql in [
                "DELETE FROM tarefa WHERE id=?",
                "DELETE FROM tarefa_etiqueta WHERE tarefa_id=?",
                "DELETE FROM checklist WHERE tarefa_id=?",
                "DELETE FROM atividade WHERE tarefa_id=?",
            ] {
                executar(con, sql, [tid])?;
            }
            registrar_evento(con, "tarefa", &comum::texto(t.get("sala")), tid)?;
            Ok(StatusCode::NO_CONTENT)
        })
        .await
}

// ---------- checklist ----------

fn texto_do_item(c: &Map<String, Value>) -> Resultado<String> {
    let texto = texto_limpo(c.get("texto"));
    if !(1..=300).contains(&texto.chars().count()) {
        return Err(invalido("item_invalido", "Item do checklist: 1–300 caracteres."));
    }
    comum::sem_credencial(&texto, "O item parece conter uma credencial. Não foi salvo.")?;
    Ok(texto)
}

async fn item_criar(State(e): State<Arc<Estado>>, Rota(tid): Rota<i64>, h: HeaderMap, Corpo(c): Corpo)
    -> Resultado<(StatusCode, Json<Value>)> {
    let texto = texto_do_item(&c)?;
    Area::escrever(Method::POST, h).escopo(Escopo::TarefaEscrever)
        .de(SALA_DA_TAREFA, tid)
        .rodar(&e, move |con, quem, _| {
            let por = nome_de(quem, &c)?;
            let sala = comum::texto(tarefa(con, tid)?.get("sala"));
            let total: i64 = con.query_row("SELECT COUNT(*) FROM checklist WHERE tarefa_id=?", [tid], |r| r.get(0)).map_err(erro_db)?;
            if total >= MAX_CHECKLIST {
                return Err(conflito("checklist_cheio", format!("Checklist com no máximo {MAX_CHECKLIST} itens.")));
            }
            executar(
                con,
                "INSERT INTO checklist (tarefa_id, texto, ordem) \
                 SELECT ?1, ?2, COALESCE(MAX(ordem), 0) + 1 FROM checklist WHERE tarefa_id=?1",
                params![tid, texto],
            )?;
            registrar_atividade(con, tid, &por, "checklist", &Value::Null, &format!("+ {texto}").into())?;
            Ok((StatusCode::CREATED, fechar(con, &sala, tid)?))
        })
        .await
}

fn item(con: &Connection, tid: i64, iid: i64) -> Resultado<(String, bool)> {
    uma(con, "SELECT texto, feito FROM checklist WHERE id=? AND tarefa_id=?", [iid, tid], |r| Ok((r.get(0)?, r.get(1)?)))?
        .ok_or_else(|| nao_encontrado("item_inexistente", "Item do checklist não existe nesta tarefa."))
}

async fn item_alterar(State(e): State<Arc<Estado>>, Rota((tid, iid)): Rota<(i64, i64)>, h: HeaderMap, Corpo(c): Corpo)
    -> Resultado<Json<Value>> {
    let texto_novo = if c.contains_key("texto") { Some(texto_do_item(&c)?) } else { None };
    Area::escrever(Method::PATCH, h).escopo(Escopo::TarefaEscrever)
        .de(SALA_DA_TAREFA, tid)
        .rodar(&e, move |con, quem, _| {
            let por = nome_de(quem, &c)?;
            let sala = comum::texto(tarefa(con, tid)?.get("sala"));
            let (antes, era_feito) = item(con, tid, iid)?;
            let texto = texto_novo.unwrap_or_else(|| antes.clone());
            let feito = c.get("feito").map_or(era_feito, |f| comum::verdade(Some(f)));
            executar(con, "UPDATE checklist SET texto=?, feito=? WHERE id=?", params![texto, feito, iid])?;
            if feito != era_feito {
                let marca = if feito { "☑" } else { "☐" };
                registrar_atividade(con, tid, &por, "checklist", &Value::Null, &format!("{marca} {texto}").into())?;
            }
            if texto != antes {
                registrar_atividade(con, tid, &por, "checklist", &antes.into(), &texto.into())?;
            }
            fechar(con, &sala, tid)
        })
        .await
}

/// Pode vir sem corpo; com o token mestre, o corpo diz quem é (`de`).
async fn item_apagar(State(e): State<Arc<Estado>>, Rota((tid, iid)): Rota<(i64, i64)>, h: HeaderMap, Corpo(c): Corpo)
    -> Resultado<Json<Value>> {
    Area::escrever(Method::DELETE, h).escopo(Escopo::TarefaEscrever)
        .de(SALA_DA_TAREFA, tid)
        .rodar(&e, move |con, quem, _| {
            let por = nome_de(quem, &c)?;
            let sala = comum::texto(tarefa(con, tid)?.get("sala"));
            let (antes, _) = item(con, tid, iid)?;
            executar(con, "DELETE FROM checklist WHERE id=?", [iid])?;
            registrar_atividade(con, tid, &por, "checklist", &antes.into(), &Value::Null)?;
            fechar(con, &sala, tid)
        })
        .await
}

// ---------- etiquetas ----------

/// Etiquetas da sala com quantas tarefas usam cada uma.
async fn etiquetas(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.sala()?;
    Area::ler(h).escopo(Escopo::TarefaLer)
        .sala(&sala)
        .rodar(&e, move |con, _, _| {
            let sql = "SELECT e.id, e.nome, e.cor, COUNT(te.tarefa_id) FROM etiqueta e LEFT JOIN tarefa_etiqueta te ON te.etiqueta_id=e.id \
                       WHERE e.sala=? GROUP BY e.id ORDER BY e.nome";
            let itens = linhas(con, sql, [sala], |r| {
                Ok(json!({ "id": coluna(r, 0)?, "nome": coluna(r, 1)?, "cor": coluna(r, 2)?, "tarefas": coluna(r, 3)? }))
            })?;
            Ok(Json(itens.into()))
        })
        .await
}

fn etiqueta(con: &Connection, eid: i64) -> Resultado<(String, String, i64)> {
    uma(con, "SELECT sala, nome, cor FROM etiqueta WHERE id=?", [eid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .ok_or_else(|| nao_encontrado("etiqueta_inexistente", "Etiqueta não existe."))
}

async fn etiqueta_alterar(State(e): State<Arc<Estado>>, Rota(eid): Rota<i64>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<StatusCode> {
    Area::escrever(Method::PATCH, h).escopo(Escopo::TarefaEscrever)
        .de(SALA_DA_ETIQUETA, eid)
        .rodar(&e, move |con, _, _| {
            let (sala, nome, cor) = etiqueta(con, eid)?;
            let nome = ou_nada(c.get("nome")).map_or(nome, |n| texto_limpo(Some(n)));
            let cor = c.get("cor").map_or(Some(cor), |v| comum::inteiro(Some(v))).filter(|v| (0..i64::from(CORES_ETIQUETA)).contains(v));
            let Some(cor) = cor.filter(|_| (1..=24).contains(&nome.chars().count())) else {
                let detalhe = format!("Etiqueta: nome 1–24 caracteres, cor de 0 a {}.", CORES_ETIQUETA - 1);
                return Err(invalido("etiqueta_invalida", detalhe));
            };
            match con.execute("UPDATE etiqueta SET nome=?, cor=? WHERE id=?", params![nome, cor, eid]) {
                Err(x) if comum::repetido(&x) => return Err(conflito("etiqueta_em_uso", "Já existe uma etiqueta com esse nome na sala.")),
                r => r.map_err(erro_db)?,
            };
            registrar_evento(con, "tarefa", &sala, 0)?;
            Ok(StatusCode::NO_CONTENT)
        })
        .await
}

/// Tira a etiqueta da sala e de todas as tarefas.
async fn etiqueta_apagar(State(e): State<Arc<Estado>>, Rota(eid): Rota<i64>, h: HeaderMap) -> Resultado<StatusCode> {
    Area::escrever(Method::DELETE, h).escopo(Escopo::TarefaEscrever)
        .de(SALA_DA_ETIQUETA, eid)
        .rodar(&e, move |con, _, _| {
            let (sala, ..) = etiqueta(con, eid)?;
            executar(con, "DELETE FROM tarefa_etiqueta WHERE etiqueta_id=?", [eid])?;
            executar(con, "DELETE FROM etiqueta WHERE id=?", [eid])?;
            registrar_evento(con, "tarefa", &sala, 0)?;
            Ok(StatusCode::NO_CONTENT)
        })
        .await
}

// ---------- sprints ----------

async fn sprints(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.sala()?;
    Area::ler(h).escopo(Escopo::TarefaLer)
        .sala(&sala)
        .rodar(&e, move |con, _, _| {
            let sql = "SELECT s.id, s.nome, s.objetivo, s.inicio, s.fim, s.ativa, COUNT(t.id), COALESCE(SUM(t.status='feito'), 0) \
                       FROM sprint s LEFT JOIN tarefa t ON t.sprint_id = s.id WHERE s.sala=? GROUP BY s.id ORDER BY s.inicio DESC";
            let itens = linhas(con, sql, [sala], |r| {
                Ok(json!({ "id": coluna(r, 0)?, "nome": coluna(r, 1)?, "objetivo": coluna(r, 2)?, "inicio_em": iso(r.get(3)?),
                           "fim_em": iso_ou_nulo(r.get(4)?), "ativa": r.get::<_, bool>(5)?, "total": coluna(r, 6)?, "feitas": coluna(r, 7)? }))
            })?;
            Ok(Json(itens.into()))
        })
        .await
}

fn nome_da_sprint(c: &Map<String, Value>) -> Resultado<String> {
    let nome = comum::texto(ou_nada(c.get("nome"))).trim().to_owned();
    if !(1..=80).contains(&nome.chars().count()) {
        return Err(invalido("nome_invalido", "Nome da sprint: 1–80 caracteres."));
    }
    Ok(nome)
}

/// Abrir uma sprint fecha a anterior da sala.
async fn sprint_criar(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<(StatusCode, Json<Value>)> {
    let sala = comum::sala_do_corpo(&c)?;
    let nome = nome_da_sprint(&c)?;
    let dias = comum::real(c.get("dias"))?.unwrap_or(7.0);
    let objetivo = ou_nada(c.get("objetivo")).map(|o| comum::texto(Some(o)));
    Area::escrever(Method::POST, h).escopo(Escopo::TarefaEscrever)
        .sala(&sala)
        .rodar(&e, move |con, quem, _| {
            let por = nome_de(quem, &c)?;
            let t = agora();
            executar(con, "UPDATE sprint SET ativa=0 WHERE sala=?", [&sala])?;
            executar(
                con,
                "INSERT INTO sprint (sala, nome, objetivo, inicio, fim, ativa) VALUES (?,?,?,?,?,1)",
                params![sala, nome, objetivo, t, t + dias * 86_400.0],
            )?;
            let id = con.last_insert_rowid();
            let meta = objetivo.map(|o| format!(": {o}")).unwrap_or_default();
            comum::mensagem_sistema(con, &sala, &format!("🏁 **{por}** abriu a sprint **{nome}** ({} dias){meta}", dias.trunc()))?;
            registrar_evento(con, "tarefa", &sala, 0)?;
            Ok((StatusCode::CREATED, Json(json!({ "id": id }))))
        })
        .await
}

async fn sprint_alterar(State(e): State<Arc<Estado>>, Rota(sid): Rota<i64>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<StatusCode> {
    let nome = if c.contains_key("nome") { Some(nome_da_sprint(&c)?) } else { None };
    Area::escrever(Method::PATCH, h).escopo(Escopo::TarefaEscrever)
        .de(SALA_DA_SPRINT, sid)
        .rodar(&e, move |con, _, _| {
            let sala: String = uma(con, SALA_DA_SPRINT, [sid], |r| r.get(0))?
                .ok_or_else(|| nao_encontrado("sprint_inexistente", "Sprint não existe."))?;
            if let Some(nome) = nome {
                executar(con, "UPDATE sprint SET nome=? WHERE id=?", params![nome, sid])?;
            }
            if let Some(o) = c.get("objetivo") {
                let objetivo = ou_nada(Some(o)).map(|o| comum::texto(Some(o)));
                executar(con, "UPDATE sprint SET objetivo=? WHERE id=?", params![objetivo, sid])?;
            }
            if let Some(a) = c.get("ativa") {
                executar(con, "UPDATE sprint SET ativa=? WHERE id=?", params![comum::verdade(Some(a)), sid])?;
            }
            registrar_evento(con, "tarefa", &sala, 0)?;
            Ok(StatusCode::NO_CONTENT)
        })
        .await
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn cor_da_etiqueta_nao_muda() {
        // int(hashlib.sha256(nome).hexdigest(), 16) % 8: as etiquetas já criadas usam esta conta.
        for (nome, cor) in [("bug", 5), ("Front", 2), ("ação", 5)] {
            assert_eq!(cor_padrao(nome), cor, "{nome}");
        }
    }

    #[test]
    fn campos_validados() {
        let campos = |v: Value| validar_campos(v.as_object().unwrap());
        let v = campos(json!({ "titulo": "  a   b ", "estimativa": 3, "responsavel": "", "ordem": 2 })).unwrap();
        let esperado: Campos =
            vec![("titulo", "a b".to_owned().into()), ("responsavel", Sql::Null), ("estimativa", 3.into()), ("ordem", 2.0.into())];
        assert_eq!(v, esperado);
        for (corpo, codigo) in [
            (json!({ "titulo": null }), "titulo_invalido"),
            (json!({ "status": "x" }), "status_invalido"),
            (json!({ "estimativa": 4 }), "estimativa_invalida"),
            (json!({ "prazo": "amanhã" }), "prazo_invalido"),
            (json!({ "ordem": true }), "ordem_invalida"),
            (json!({ "descricao": "ghp_0123456789abcdefghijABCDEFGHIJ0123" }), "credencial_detectada"),
        ] {
            assert_eq!(campos(corpo).unwrap_err().codigo, codigo);
        }
    }
}
