//! Execuções de agente (docs/PLANO-SIGILO.md, seção 5): tudo o que um agente escreve fica num lote que um humano vê e
//! desfaz.
//!
//! - `GET  /execucoes?agente=[&limite=]` ou `?area=msg&alvo=ID` → execuções que quem pede pode ver (as dos próprios agentes; admin do espaço,
//!   as dos agentes do espaço)
//! - `GET  /execucoes/{id}`              → a execução com os passos (passo que quem pede não lê vem só como restrito)
//! - `POST /execucoes/{id}/desfazer`     → `{passos?: [id]}`; sem `passos`, desfaz tudo. Devolve
//!   `{desfeitos, conflitos, externos}`
//!
//! Como os passos são gravados: num pedido de escrita de agente, `ligar` cria na conexão daquele pedido uma tabela e
//! gatilhos **temporários** nas tabelas de `RASTREADAS`. Cada INSERT, UPDATE e DELETE vira um passo com a linha inteira
//! antes e depois (JSON). A conexão morre no fim do pedido e leva os gatilhos junto: nenhum outro código, nem o sqlite3
//! na mão, depende deles. O agrupamento: header `X-Relay-Execucao`, ou a última execução do mesmo agente e origem com
//! menos de 10 min parada.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, Method};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Map, Value};

use crate::acesso::{self, Escopo, Perfil};
use crate::auth::Quem;
use crate::comum::{
    self, agora, erro_db, executar, iso, linhas, nao_encontrado, proibido, uma, Area, Consulta, Corpo, Rota,
};
use crate::erro::Resultado;
use crate::Estado;

/// Janela sem atividade que fecha uma execução.
const JANELA_S: f64 = 600.0;
/// Passos guardados por este tempo (a faxina apaga os mais velhos).
pub const RETENCAO_S: f64 = 90.0 * 86_400.0;
const LIMITE_MAX: i64 = 200;

/// Tabelas rastreadas e a expressão da sala de cada linha (`{R}` vira `NEW` ou `OLD`).
const RASTREADAS: &[(&str, &str)] = &[
    ("msg", "{R}.sala"),
    ("tarefa", "{R}.sala"),
    ("checklist", "(SELECT sala FROM main.tarefa WHERE id={R}.tarefa_id)"),
    ("tarefa_etiqueta", "(SELECT sala FROM main.tarefa WHERE id={R}.tarefa_id)"),
    ("sprint", "{R}.sala"),
    ("etiqueta", "{R}.sala"),
    ("fato", "{R}.sala"),
    ("alias", "{R}.sala"),
    ("artefato", "{R}.sala"),
    ("artefato_versao", "(SELECT sala FROM main.artefato WHERE id={R}.artefato_id)"),
    ("canal", "{R}.nome"),
    ("canal_membro", "{R}.canal"),
];

fn rastreada(area: &str) -> Option<&'static str> {
    RASTREADAS.iter().find(|(t, _)| *t == area).map(|(t, _)| *t)
}

/// Colunas da tabela, sem as BLOB (o JSON não guarda). O nome vem de `RASTREADAS`, nunca do pedido.
fn colunas(con: &Connection, tabela: &str) -> Resultado<Vec<String>> {
    let cols: Vec<(String, String)> =
        linhas(con, &format!("SELECT name, type FROM pragma_table_info('{tabela}')"), [], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(cols.into_iter().filter(|(_, tipo)| !tipo.eq_ignore_ascii_case("blob")).map(|(n, _)| n).collect())
}

/// `json_object('_rowid', P.rowid, 'col', P."col", ...)`: a linha inteira, sempre na mesma ordem.
fn objeto(cols: &[String], prefixo: &str) -> String {
    let pares: Vec<String> = cols.iter().map(|c| format!("'{c}', {prefixo}\"{c}\"")).collect();
    format!("json_object('_rowid', {prefixo}rowid, {})", pares.join(", "))
}

/// Quem escreve é agente? Só token de agente (nem sessão de navegador, nem token mestre).
fn agente_do_pedido(con: &Connection, quem: &Quem) -> Resultado<Option<(String, Option<String>)>> {
    let Some(nome) = quem.nome.as_deref().filter(|_| !quem.via_cookie && !quem.mestre) else { return Ok(None) };
    uma(con, "SELECT nome, dono FROM agente WHERE nome=? AND tipo='ia'", [nome], |r| Ok((r.get(0)?, r.get(1)?)))
}

fn origem(headers: &HeaderMap, quem: &Quem) -> String {
    if let Some(t) = &quem.oauth {
        return format!("oauth:{}", t.cliente_nome.chars().take(40).collect::<String>());
    }
    headers
        .get("x-relay-origem")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty() && s.len() <= 32 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
        .unwrap_or_else(|| "api".to_owned())
}

/// Liga a gravação de passos nesta conexão, se quem escreve é agente. Devolve a execução, para `fechar`.
pub fn ligar(con: &Connection, quem: &Quem, headers: &HeaderMap) -> Resultado<Option<String>> {
    let Some((agente, dono)) = agente_do_pedido(con, quem)? else { return Ok(None) };
    let origem = origem(headers, quem);
    let t = agora();
    let pedido = headers
        .get("x-relay-execucao")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    let id = match pedido {
        // O id do cliente vale só para o próprio agente: com outro dono, vira um id novo.
        Some(p) => {
            let id = format!("{agente}:{p}");
            executar(
                con,
                "INSERT OR IGNORE INTO execucao (id, agente, dono, origem, inicio, fim) VALUES (?,?,?,?,?,?)",
                params![id, agente, dono, origem, t, t],
            )?;
            id
        }
        None => {
            let aberta: Option<String> = uma(
                con,
                "SELECT id FROM execucao WHERE agente=? AND origem=? AND desfeita IS NULL AND fim>? ORDER BY fim DESC LIMIT 1",
                params![agente, origem, t - JANELA_S],
                |r| r.get(0),
            )?;
            match aberta {
                Some(id) => id,
                None => {
                    let id = format!("{agente}:{}", &crate::sessao::novo_id()?[..16]);
                    executar(
                        con,
                        "INSERT INTO execucao (id, agente, dono, origem, inicio, fim) VALUES (?,?,?,?,?,?)",
                        params![id, agente, dono, origem, t, t],
                    )?;
                    id
                }
            }
        }
    };
    let mut sql = String::from(
        "CREATE TEMP TABLE IF NOT EXISTS exec_atual (id TEXT NOT NULL); DELETE FROM temp.exec_atual;",
    );
    for (tabela, sala) in RASTREADAS {
        let cols = colunas(con, tabela)?;
        if cols.is_empty() {
            continue;
        }
        let novo = objeto(&cols, "NEW.");
        let velho = objeto(&cols, "OLD.");
        let (sala_n, sala_o) = (sala.replace("{R}", "NEW"), sala.replace("{R}", "OLD"));
        let ins = "INSERT INTO main.execucao_passo (execucao_id, area, alvo, sala, operacao, antes, depois, quando)";
        let quando = "(julianday('now') - 2440587.5) * 86400.0";
        sql.push_str(&format!(
            "CREATE TEMP TRIGGER IF NOT EXISTS exec_{tabela}_i AFTER INSERT ON main.{tabela} BEGIN
               {ins} SELECT id, '{tabela}', NEW.rowid, {sala_n}, 'criar', NULL, {novo}, {quando} FROM temp.exec_atual; END;
             CREATE TEMP TRIGGER IF NOT EXISTS exec_{tabela}_u AFTER UPDATE ON main.{tabela} BEGIN
               {ins} SELECT id, '{tabela}', NEW.rowid, {sala_n}, 'editar', {velho}, {novo}, {quando} FROM temp.exec_atual
                WHERE {velho} IS NOT {novo}; END;
             CREATE TEMP TRIGGER IF NOT EXISTS exec_{tabela}_d AFTER DELETE ON main.{tabela} BEGIN
               {ins} SELECT id, '{tabela}', OLD.rowid, {sala_o}, 'apagar', {velho}, NULL, {quando} FROM temp.exec_atual; END;"
        ));
    }
    con.execute_batch(&sql).map_err(erro_db)?;
    executar(con, "INSERT INTO temp.exec_atual (id) VALUES (?)", [&id])?;
    Ok(Some(id))
}

/// Fim do pedido: desliga a gravação e estica a execução, se ela ganhou passos.
///
/// A vazia fica: outro pedido do mesmo agente, rodando ao mesmo tempo (o status "trabalhando" do MCP vai junto com
/// cada escrita), pode estar usando a mesma execução, e apagá-la aqui derrubava a escrita dele por chave estrangeira.
/// A lista esconde as vazias, e a faxina as apaga depois.
pub fn fechar(con: &Connection, execucao: Option<String>) -> Resultado<()> {
    let Some(id) = execucao else { return Ok(()) };
    executar(con, "DELETE FROM temp.exec_atual", [])?;
    executar(
        con,
        "UPDATE execucao SET fim=? WHERE id=? AND EXISTS (SELECT 1 FROM execucao_passo p WHERE p.execucao_id=execucao.id)",
        params![agora(), id],
    )?;
    Ok(())
}

/// Ação fora do relay (Jira, push dos fluxos): não se desfaz, fica marcada para fazer à mão.
pub fn externo(con: &Connection, area: &str, sala: Option<&str>, descricao: &str, link: Option<&str>) -> Resultado<()> {
    let ligado = con
        .query_row("SELECT 1 FROM sqlite_temp_master WHERE type='table' AND name='exec_atual'", [], |_| Ok(()))
        .optional()
        .map_err(erro_db)?
        .is_some();
    if !ligado {
        return Ok(());
    }
    let depois = json!({ "descricao": descricao, "link": link }).to_string();
    executar(
        con,
        "INSERT INTO execucao_passo (execucao_id, area, alvo, sala, operacao, antes, depois, quando)
           SELECT id, ?, NULL, ?, 'externo', NULL, ?, ? FROM temp.exec_atual",
        params![area, sala, depois, agora()],
    )?;
    Ok(())
}

// ---------- leitura ----------

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new()
        .route("/execucoes", get(listar))
        .route("/execucoes/{id}", get(ver))
        .route("/execucoes/{id}/desfazer", post(desfazer))
}

/// Quem pode ver (e, sendo humano, desfazer) as execuções do agente: o dono, o admin do servidor, o admin de um espaço
/// em que o agente está, e o próprio agente (só ver).
fn pode_ver(con: &Connection, quem: &Quem, p: &Perfil, agente: &str) -> Resultado<bool> {
    if p.mestre || quem.admin || quem.nome.as_deref() == Some(agente) {
        return Ok(true);
    }
    let Some(eu) = quem.nome.as_deref() else { return Ok(false) };
    let dono: Option<Option<String>> = uma(con, "SELECT dono FROM agente WHERE nome=?", [agente], |r| r.get(0))?;
    if dono.flatten().as_deref() == Some(eu) {
        return Ok(true);
    }
    Ok(uma(
        con,
        "SELECT 1 FROM espaco_membro a JOIN espaco_membro e ON e.espaco=a.espaco WHERE a.nome=? AND a.papel='admin' AND e.nome=?",
        [eu, agente],
        |_| Ok(()),
    )?
    .is_some())
}

/// Linha curta para a tela, a partir da linha guardada.
fn resumo(area: &str, linha: &Value) -> String {
    let s = |k: &str| linha.get(k).and_then(Value::as_str).unwrap_or("").to_owned();
    let texto = match area {
        "msg" => s("texto"),
        "tarefa" | "artefato" => s("titulo"),
        "checklist" => s("texto"),
        "fato" => format!("{} {} {}", s("sujeito"), s("predicado"), s("objeto")),
        "alias" => format!("{} → {}", s("nome"), s("canonico")),
        "artefato_versao" => format!("versão {}", linha.get("versao").cloned().unwrap_or(Value::Null)),
        "canal" => s("nome"),
        "canal_membro" => format!("{} ({})", s("nome"), s("papel")),
        "sprint" | "etiqueta" => s("nome"),
        "tarefa_etiqueta" => format!("etiqueta {}", linha.get("etiqueta_id").cloned().unwrap_or(Value::Null)),
        _ => s("descricao"),
    };
    let texto = texto.trim().to_owned();
    if texto.chars().count() > 140 { format!("{}…", texto.chars().take(140).collect::<String>()) } else { texto }
}

fn execucao_json(r: &rusqlite::Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": r.get::<_, String>(0)?, "agente": r.get::<_, String>(1)?, "dono": r.get::<_, Option<String>>(2)?,
        "origem": r.get::<_, String>(3)?, "inicio": iso(r.get(4)?), "fim": iso(r.get(5)?),
        "desfeita_em": r.get::<_, Option<f64>>(6)?.map(iso), "desfeita_por": r.get::<_, Option<String>>(7)?,
        "passos": r.get::<_, i64>(8)?, "externos": r.get::<_, i64>(9)?, "pendentes": r.get::<_, i64>(10)?,
    }))
}

const SELECT_EXECUCAO: &str = "SELECT x.id, x.agente, x.dono, x.origem, x.inicio, x.fim, x.desfeita, x.desfeita_por,
       (SELECT COUNT(*) FROM execucao_passo p WHERE p.execucao_id=x.id),
       (SELECT COUNT(*) FROM execucao_passo p WHERE p.execucao_id=x.id AND p.operacao='externo'),
       (SELECT COUNT(*) FROM execucao_passo p WHERE p.execucao_id=x.id AND p.operacao!='externo' AND p.desfeito IS NULL)
  FROM execucao x";
/// Execução sem passo (pedido que só leu ou mudou status) não aparece.
const COM_PASSOS: &str = "EXISTS (SELECT 1 FROM execucao_passo p WHERE p.execucao_id=x.id)";

async fn listar(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let agente = q.texto("agente");
    let limite = q.inteiro("limite")?.unwrap_or(50).clamp(1, LIMITE_MAX);
    // `area` + `alvo`: a execução que mexeu naquele item ("Ver execução" no menu da mensagem ou da tarefa).
    let item = match (q.texto("area"), q.inteiro("alvo")?) {
        (Some(a), Some(id)) => Some((rastreada(&a).ok_or_else(|| comum::invalido("area_invalida", "Área desconhecida."))?, id)),
        _ => None,
    };
    Area::ler(h)
        .escopo(Escopo::ExecucaoLer)
        .rodar(&e, move |con, quem, p| {
            if let Some((area, alvo)) = item {
                let sql = format!(
                    "{SELECT_EXECUCAO} WHERE x.id IN (SELECT execucao_id FROM execucao_passo WHERE area=? AND alvo=?) ORDER BY x.fim DESC LIMIT 5"
                );
                let mut itens = Vec::new();
                for x in linhas(con, &sql, params![area, alvo], execucao_json)? {
                    if pode_ver(con, quem, p, x["agente"].as_str().unwrap_or_default())? {
                        itens.push(x);
                    }
                }
                return Ok(Json(itens.into()));
            }
            let itens = match agente {
                Some(a) => {
                    if !pode_ver(con, quem, p, &a)? {
                        return Err(nao_encontrado("agente_inexistente", "Agente não encontrado."));
                    }
                    let sql = format!("{SELECT_EXECUCAO} WHERE x.agente=? AND {COM_PASSOS} ORDER BY x.fim DESC LIMIT {limite}");
                    linhas(con, &sql, [a], execucao_json)?
                }
                None => {
                    // Sem filtro: as dos agentes de quem pede (o admin do servidor vê todas).
                    let eu = quem.nome.clone().unwrap_or_default();
                    let todas = p.mestre || quem.admin;
                    let sql = format!("{SELECT_EXECUCAO} WHERE (?1 OR x.dono=?2 OR x.agente=?2) AND {COM_PASSOS} ORDER BY x.fim DESC LIMIT {limite}");
                    linhas(con, &sql, params![todas, eu], execucao_json)?
                }
            };
            Ok(Json(itens.into()))
        })
        .await
}

/// O passo pode ser mostrado a quem pede? Canal legível e, nas áreas com nível próprio, o nível de hoje do item.
fn passo_visivel(con: &Connection, p: &Perfil, area: &str, alvo: Option<i64>, sala: Option<&str>) -> Resultado<bool> {
    let Some(sala) = sala.filter(|s| !s.is_empty()) else { return Ok(p.mestre) };
    if acesso::conferir_sala(con, p, sala, false).is_err() {
        return Ok(false);
    }
    if let (Some(id), true) = (alvo, matches!(area, "tarefa" | "fato" | "artefato")) {
        let nivel: Option<Option<i64>> = uma(con, &format!("SELECT nivel FROM {area} WHERE rowid=?"), [id], |r| r.get(0))?;
        return Ok(acesso::exigir_nivel(con, p, sala, nivel.flatten()).is_ok());
    }
    Ok(true)
}

async fn ver(State(e): State<Arc<Estado>>, Rota(id): Rota<String>, h: HeaderMap) -> Resultado<Json<Value>> {
    Area::ler(h)
        .escopo(Escopo::ExecucaoLer)
        .rodar(&e, move |con, quem, p| {
            let sql = format!("{SELECT_EXECUCAO} WHERE x.id=?");
            let x = uma(con, &sql, [&id], execucao_json)?.ok_or_else(inexistente)?;
            let agente = x["agente"].as_str().unwrap_or_default().to_owned();
            if !pode_ver(con, quem, p, &agente)? {
                return Err(inexistente());
            }
            type Linha = (i64, String, Option<i64>, Option<String>, String, Option<String>, Option<String>, f64, Option<f64>);
            let passos: Vec<Linha> = linhas(
                con,
                "SELECT id, area, alvo, sala, operacao, antes, depois, quando, desfeito FROM execucao_passo
                  WHERE execucao_id=? ORDER BY id",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
            )?;
            let mut saida = Vec::new();
            let mut restritos = 0;
            for (pid, area, alvo, sala, op, antes, depois, quando, desfeito) in passos {
                if !passo_visivel(con, p, &area, alvo, sala.as_deref())? {
                    restritos += 1;
                    continue;
                }
                let lido = |j: &Option<String>| j.as_deref().and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or(Value::Null);
                let (a, d) = (lido(&antes), lido(&depois));
                let base = if d.is_null() { &a } else { &d };
                let mut passo = json!({
                    "id": pid, "area": area, "alvo": alvo, "sala": sala, "operacao": op, "quando": iso(quando),
                    "desfeito_em": desfeito.map(iso),
                });
                if op == "externo" {
                    passo["descricao"] = d.get("descricao").cloned().unwrap_or(Value::Null);
                    passo["link"] = d.get("link").cloned().unwrap_or(Value::Null);
                } else {
                    passo["resumo"] = resumo(&area, base).into();
                    if op == "editar" {
                        passo["campos"] = campos_mudados(&a, &d).into();
                    }
                }
                saida.push(passo);
            }
            let mut x = x;
            x["itens"] = saida.into();
            x["restritos"] = restritos.into();
            Ok(Json(x))
        })
        .await
}

fn campos_mudados(antes: &Value, depois: &Value) -> Vec<String> {
    let (Some(a), Some(d)) = (antes.as_object(), depois.as_object()) else { return Vec::new() };
    d.iter().filter(|(k, v)| k.as_str() != "_rowid" && a.get(k.as_str()) != Some(v)).map(|(k, _)| k.clone()).collect()
}

fn inexistente() -> crate::erro::ErroHttp {
    nao_encontrado("execucao_inexistente", "Execução não encontrada.")
}

// ---------- desfazer ----------

#[derive(Default)]
struct Saldo {
    desfeitos: Vec<i64>,
    conflitos: Vec<Value>,
    externos: Vec<Value>,
    salas: BTreeSet<String>,
    anexos: Vec<String>,
}

/// Linha de hoje, no mesmo formato do passo.
fn linha_atual(con: &Connection, area: &str, cols: &[String], alvo: i64) -> Resultado<Option<String>> {
    uma(con, &format!("SELECT {} FROM {area} WHERE rowid=?", objeto(cols, "")), [alvo], |r| r.get(0))
}

fn valor(linha: &Map<String, Value>, col: &str) -> rusqlite::types::Value {
    use rusqlite::types::Value as Sql;
    match linha.get(col) {
        None | Some(Value::Null) => Sql::Null,
        Some(Value::Bool(b)) => Sql::Integer(i64::from(*b)),
        Some(Value::Number(n)) => n.as_i64().map(Sql::Integer).unwrap_or_else(|| Sql::Real(n.as_f64().unwrap_or_default())),
        Some(Value::String(s)) => Sql::Text(s.clone()),
        Some(outro) => Sql::Text(outro.to_string()),
    }
}

fn texto_msg(linha: Option<&Map<String, Value>>) -> Option<String> {
    linha.and_then(|l| l.get("texto")).and_then(Value::as_str).map(str::to_owned)
}

/// Índices de busca (FTS sem gatilho) de mensagem e fato acompanham o desfazer.
fn reindexar(con: &Connection, area: &str, id: i64, saiu: Option<&Map<String, Value>>, entrou: Option<&Map<String, Value>>) -> Resultado<()> {
    match area {
        "msg" => {
            let antigo = texto_msg(saiu);
            let novo = texto_msg(entrou).unwrap_or_default();
            comum::indexar_mensagem(con, id, &novo, antigo.as_deref())?;
        }
        "fato" => {
            let campos = |l: &Map<String, Value>| -> [String; 3] {
                ["sujeito", "predicado", "objeto"].map(|k| l.get(k).and_then(Value::as_str).unwrap_or("").to_owned())
            };
            if let Some(l) = saiu {
                let [s, p, o] = campos(l);
                executar(
                    con,
                    "INSERT INTO fato_busca (fato_busca, rowid, sujeito, predicado, objeto) VALUES ('delete', ?, ?, ?, ?)",
                    params![id, s, p, o],
                )?;
            }
            if let Some(l) = entrou {
                let [s, p, o] = campos(l);
                executar(con, "INSERT INTO fato_busca (rowid, sujeito, predicado, objeto) VALUES (?,?,?,?)", params![id, s, p, o])?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn como_objeto(j: Option<&str>) -> Option<Map<String, Value>> {
    j.and_then(|s| serde_json::from_str::<Value>(s).ok()).and_then(|v| v.as_object().cloned())
}

/// Desfaz um passo. `Ok(false)`: conflito (alguém mexeu depois do agente).
fn desfazer_passo(con: &Connection, area: &str, alvo: i64, op: &str, antes: Option<&str>, depois: Option<&str>, saldo: &mut Saldo) -> Resultado<bool> {
    let cols = colunas(con, area)?;
    let atual = linha_atual(con, area, &cols, alvo)?;
    let (antes_o, depois_o) = (como_objeto(antes), como_objeto(depois));
    match op {
        "criar" => {
            let Some(atual) = atual else { return Ok(true) }; // já não existe
            if Some(atual.as_str()) != depois {
                return Ok(false);
            }
            if area == "msg" {
                saldo.anexos.extend(comum::tirar_anexos(con, "msg_id=?", &[alvo.into()])?);
            }
            reindexar(con, area, alvo, depois_o.as_ref(), None)?;
            executar(con, &format!("DELETE FROM {area} WHERE rowid=?"), [alvo])?;
        }
        "editar" => {
            let Some(a) = antes_o.as_ref() else { return Ok(false) };
            if atual.as_deref() != depois {
                return Ok(false);
            }
            let sets: Vec<String> = cols.iter().map(|c| format!("\"{c}\"=?")).collect();
            let mut args: Vec<rusqlite::types::Value> = cols.iter().map(|c| valor(a, c)).collect();
            args.push(alvo.into());
            executar(con, &format!("UPDATE {area} SET {} WHERE rowid=?", sets.join(", ")), rusqlite::params_from_iter(args))?;
            reindexar(con, area, alvo, depois_o.as_ref(), Some(a))?;
        }
        "apagar" => {
            let Some(a) = antes_o.as_ref() else { return Ok(false) };
            if atual.is_some() {
                return Ok(false);
            }
            let nomes: Vec<String> = cols.iter().map(|c| format!("\"{c}\"")).collect();
            let marcas = vec!["?"; cols.len() + 1].join(",");
            let mut args: Vec<rusqlite::types::Value> = vec![alvo.into()];
            args.extend(cols.iter().map(|c| valor(a, c)));
            executar(con, &format!("INSERT INTO {area} (rowid, {}) VALUES ({marcas})", nomes.join(", ")), rusqlite::params_from_iter(args))?;
            reindexar(con, area, alvo, None, Some(a))?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

async fn desfazer(State(e): State<Arc<Estado>>, Rota(id): Rota<String>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<Json<Value>> {
    let escolhidos: Option<BTreeSet<i64>> = match c.get("passos") {
        None | Some(Value::Null) => None,
        Some(Value::Array(v)) => Some(v.iter().filter_map(Value::as_i64).collect()),
        Some(_) => return Err(comum::invalido("passos_invalidos", "`passos` é uma lista de ids.")),
    };
    let pasta = e.pasta_arquivos.clone();
    let (saida, anexos) = Area::escrever(Method::POST, h)
        .escopo(Escopo::ExecucaoLer)
        .rodar(&e, move |con, quem, p| {
            // Agentes propõem, humanos decidem: agente nenhum desfaz, nem a si mesmo.
            if p.dono().is_some() || agente_do_pedido(con, quem)?.is_some() {
                return Err(proibido("Só humano desfaz execução."));
            }
            let (agente, dono): (String, Option<String>) =
                uma(con, "SELECT agente, dono FROM execucao WHERE id=?", [&id], |r| Ok((r.get(0)?, r.get(1)?)))?.ok_or_else(inexistente)?;
            if !pode_ver(con, quem, p, &agente)? {
                return Err(inexistente());
            }
            let eu = quem.nome.clone().unwrap_or_else(|| "admin".to_owned());
            let sou_dono = p.mestre || quem.admin || dono.as_deref() == Some(eu.as_str());
            type Linha = (i64, String, Option<i64>, Option<String>, String, Option<String>, Option<String>);
            let passos: Vec<Linha> = linhas(
                con,
                "SELECT id, area, alvo, sala, operacao, antes, depois FROM execucao_passo
                  WHERE execucao_id=? AND desfeito IS NULL ORDER BY id DESC",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
            )?;
            let mut saldo = Saldo::default();
            let t = agora();
            for (pid, area, alvo, sala, op, antes, depois) in passos {
                if escolhidos.as_ref().is_some_and(|s| !s.contains(&pid)) {
                    continue;
                }
                if op == "externo" {
                    let d = como_objeto(depois.as_deref()).unwrap_or_default();
                    saldo.externos.push(json!({ "id": pid, "area": area, "descricao": d.get("descricao"), "link": d.get("link") }));
                    continue;
                }
                // Quem não é dono do agente só desfaz o que acontece em espaço que administra, e só o que lê.
                if !passo_visivel(con, p, &area, alvo, sala.as_deref())? {
                    saldo.conflitos.push(json!({ "id": pid, "motivo": "restrito" }));
                    continue;
                }
                if !sou_dono {
                    let espaco = match sala.as_deref() {
                        Some(s) => Some(acesso::espaco_do_nome(con, s)?),
                        None => None,
                    };
                    let admin = match espaco {
                        Some(esp) => acesso::papel_espaco(con, p, &esp)?.as_deref() == Some("admin"),
                        None => false,
                    };
                    if !admin {
                        saldo.conflitos.push(json!({ "id": pid, "motivo": "sem_permissao" }));
                        continue;
                    }
                }
                let (Some(tabela), Some(alvo)) = (rastreada(&area), alvo) else {
                    saldo.conflitos.push(json!({ "id": pid, "motivo": "desconhecido" }));
                    continue;
                };
                if desfazer_passo(con, tabela, alvo, &op, antes.as_deref(), depois.as_deref(), &mut saldo)? {
                    executar(con, "UPDATE execucao_passo SET desfeito=? WHERE id=?", params![t, pid])?;
                    saldo.desfeitos.push(pid);
                    if let Some(s) = sala {
                        saldo.salas.insert(s);
                    }
                } else {
                    saldo.conflitos.push(json!({ "id": pid, "motivo": "mudou_depois", "area": area, "alvo": alvo }));
                }
            }
            let restam: i64 = con
                .query_row(
                    "SELECT COUNT(*) FROM execucao_passo WHERE execucao_id=? AND desfeito IS NULL AND operacao!='externo'",
                    [&id],
                    |r| r.get(0),
                )
                .map_err(erro_db)?;
            if restam == 0 {
                executar(con, "UPDATE execucao SET desfeita=?, desfeita_por=? WHERE id=?", params![t, eu, id])?;
            }
            if !saldo.desfeitos.is_empty() {
                let rotulo = uma(con, "SELECT apelido FROM apelido WHERE nome=?", [&agente], |r| r.get::<_, String>(0))?.unwrap_or(agente.clone());
                let n = saldo.desfeitos.len();
                for sala in &saldo.salas {
                    let ainda_existe = sala.is_empty()
                        || con.query_row("SELECT 1 FROM canal WHERE nome=?", [sala], |_| Ok(())).optional().map_err(erro_db)?.is_some()
                        || con.query_row("SELECT 1 FROM msg WHERE sala=? LIMIT 1", [sala], |_| Ok(())).optional().map_err(erro_db)?.is_some();
                    if ainda_existe && !sala.is_empty() {
                        let acoes = if n == 1 { "1 ação".to_owned() } else { format!("{n} ações") };
                        comum::mensagem_sistema(con, sala, &format!("{eu} desfez {acoes} de {rotulo}."))?;
                        comum::registrar_evento(con, "desfeito", sala, 0)?;
                    }
                }
            }
            let anexos = std::mem::take(&mut saldo.anexos);
            Ok((json!({ "desfeitos": saldo.desfeitos, "conflitos": saldo.conflitos, "externos": saldo.externos }), anexos))
        })
        .await?;
    comum::apagar_do_disco(&pasta, &anexos);
    Ok(Json(saida))
}

/// Usado pela faxina: passos velhos saem; execução sem passo, também.
pub fn faxina(con: &Connection) -> Resultado<()> {
    let limite = agora() - RETENCAO_S;
    executar(con, "DELETE FROM execucao_passo WHERE quando<?", [limite])?;
    // Vazia: passada a janela de reuso, ninguém mais a pega.
    let vazia = agora() - 2.0 * JANELA_S;
    executar(con, "DELETE FROM execucao WHERE fim<? AND NOT EXISTS (SELECT 1 FROM execucao_passo p WHERE p.execucao_id=execucao.id)", [vazia])?;
    Ok(())
}
