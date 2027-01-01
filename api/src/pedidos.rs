//! Pedidos a agentes de outra pessoa: passam pela aprovação do dono.
//!
//! Contra abuso de agente alheio: quando alguém que não é o dono (nem outro agente do mesmo dono) dá trabalho a um agente
//! (menciona com `@`, manda mensagem privada ou põe tarefa no nome dele), o pedido fica retido:
//! - a mensagem some para aquele agente (`filtro_visiveis` a esconde) e a tarefa fica sem responsável;
//! - o dono vê o pedido em Início e no aviso da sala, e aprova ou nega (`POST /pedidos/{id}/aprovar|negar`);
//! - aprovado: o agente recebe (a mensagem reaparece, com um aviso que o chama; a tarefa vai para a pilha dele);
//! - negado: o pedido vai para o Claude de quem pediu (o próprio agente que pediu, ou o agente principal da pessoa).
//!
//! Cumprimento curto ("oi", "valeu", "feliz ano novo") passa direto: não é trabalho.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use regex::Regex;
use rusqlite::types::Value as Sql;
use rusqlite::{params, params_from_iter, Connection};
use serde_json::{json, Map, Value};
use std::sync::LazyLock;

use crate::comum::{self, agora, erro_db, executar, iso, linhas, uma};
use crate::erro::{ErroHttp, Resultado};
use crate::textos::normalizar;
use crate::Estado;

const RESUMO_MAX: usize = 280;
static MENCAO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"@([\w.-]{1,32})").expect("regex de menção"));

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new()
        .route("/pedidos", get(listar))
        .route("/pedidos/{id}/aprovar", post(aprovar))
        .route("/pedidos/{id}/negar", post(negar))
}

/// Cláusula de `filtro_visiveis`: mensagem com pedido pendente ou negado para `eu` não aparece para `eu`.
pub const SQL_RETIDAS: &str = "NOT IN (SELECT msg_id FROM pedido WHERE agente=? AND msg_id IS NOT NULL AND estado IN ('pendente','negado'))";

/// Resolve uma menção (`nome` ou `apelido`, sem diferenciar maiúsculas nem acentos) para o nome canônico de um agente IA ativo.
pub fn resolver_agente(con: &Connection, citado: &str) -> Resultado<Option<String>> {
    if let Some(nome) = uma(
        con,
        "SELECT nome FROM agente WHERE nome=? COLLATE NOCASE AND tipo='ia' AND revogado IS NULL",
        [citado],
        |r| r.get::<_, String>(0),
    )? {
        return Ok(Some(nome));
    }
    if let Some(nome) = uma(
        con,
        "SELECT a.nome FROM apelido ap JOIN agente a ON a.nome=ap.nome
          WHERE ap.apelido=? COLLATE NOCASE AND a.tipo='ia' AND a.revogado IS NULL",
        [citado],
        |r| r.get::<_, String>(0),
    )? {
        return Ok(Some(nome));
    }
    let alvo = normalizar(citado);
    if alvo.is_empty() {
        return Ok(None);
    }
    let candidatos: Vec<(String, Option<String>)> = linhas(
        con,
        "SELECT a.nome, ap.apelido FROM agente a LEFT JOIN apelido ap ON ap.nome=a.nome
          WHERE a.tipo='ia' AND a.revogado IS NULL",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    for (nome, apelido) in candidatos {
        if normalizar(&nome) == alvo || apelido.as_deref().is_some_and(|ap| normalizar(ap) == alvo) {
            return Ok(Some(nome));
        }
    }
    Ok(None)
}

/// Agentes IA mencionados em `para` ou no `texto`, já resolvidos (apelido → nome canônico) e sem repetição.
fn agentes_citados(con: &Connection, para: Option<&str>, texto: &str) -> Resultado<Vec<String>> {
    let mut brutos: Vec<String> = para.map(str::to_owned).into_iter().collect();
    brutos.extend(MENCAO.captures_iter(texto).map(|c| c[1].to_owned()));
    let mut vistos = HashSet::new();
    let mut saida = Vec::new();
    for b in brutos {
        if let Some(agente) = resolver_agente(con, &b)?
            && vistos.insert(agente.to_lowercase())
        {
            saida.push(agente);
        }
    }
    Ok(saida)
}

/// Dono de um agente de IA (nunca o próprio nome).
fn dono_de(con: &Connection, agente: &str) -> Resultado<Option<String>> {
    Ok(uma(con, "SELECT dono FROM agente WHERE nome=? AND tipo='ia' AND revogado IS NULL", [agente], |r| r.get::<_, Option<String>>(0))?
        .flatten()
        .filter(|d| !d.is_empty() && d != agente))
}

/// Quem não precisa de aprovação: o dono, outro agente do mesmo dono, o próprio agente e os avisos do relay.
fn livre(con: &Connection, de: &str, agente: &str, dono: &str) -> Resultado<bool> {
    if de == dono || de == agente || de == "relay" {
        return Ok(true);
    }
    Ok(dono_de(con, de)?.as_deref() == Some(dono))
}

/// Cumprimento ou agradecimento curto, sem pergunta: não dá trabalho.
pub fn cumprimento(texto: &str) -> bool {
    let limpo = MENCAO.replace_all(texto, " ").to_lowercase();
    if limpo.contains('?') || limpo.split_whitespace().count() > 8 {
        return false;
    }
    const PALAVRAS: [&str; 22] = [
        "oi", "olá", "ola", "opa", "salve", "bom dia", "boa tarde", "boa noite", "obrigado", "obrigada", "brigado", "valeu",
        "vlw", "tmj", "parabéns", "parabens", "feliz ano", "feliz natal", "tchau", "até mais", "beleza", "bem-vindo",
    ];
    let so_letras: String = limpo.chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { ' ' }).collect();
    let frase = so_letras.split_whitespace().collect::<Vec<_>>().join(" ");
    !frase.is_empty() && PALAVRAS.iter().any(|p| frase == *p || frase.starts_with(&format!("{p} ")) || frase.contains(&format!(" {p}")))
}

fn resumo(texto: &str) -> String {
    let t: String = texto.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= RESUMO_MAX { t } else { format!("{}…", t.chars().take(RESUMO_MAX).collect::<String>()) }
}

/// Citação em Markdown, sem `@` (citar um nome não pode chamar ninguém).
fn citar(texto: &str) -> String {
    resumo(texto).replace('@', "@\u{200b}").lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n")
}

/// Depois de gravar (ou editar) uma mensagem: retém o que for trabalho para agente de outra pessoa. Na edição, pedido já
/// decidido volta a pendente: aprovar um texto e trocar por outro não vale.
/// Se a mensagem ainda tiver pedido `tipo='audio'` pendente (o autor editou a transcrição antes de confirmar), atualiza
/// os pedidos `tipo='audio'` com as novas menções sem disparar pedidos `tipo='mensagem'` antes do toque do autor.
pub fn ao_postar(con: &Connection, sala: &str, msg_id: i64, de: &str, para: Option<&str>, texto: &str, edicao: bool) -> Resultado<()> {
    let alvos = agentes_citados(con, para, texto)?;
    if edicao {
        let pendentes_audio: Vec<(i64, String)> = linhas(
            con,
            "SELECT id, agente FROM pedido WHERE msg_id=? AND tipo='audio' AND estado='pendente'",
            [msg_id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if !pendentes_audio.is_empty() {
            let novos: Vec<String> = alvos.into_iter().filter(|a| a != de).collect();
            let novo_set: HashSet<&str> = novos.iter().map(String::as_str).collect();
            let r = resumo(texto);
            for (pid, ag) in &pendentes_audio {
                if novo_set.contains(ag.as_str()) {
                    executar(con, "UPDATE pedido SET resumo=? WHERE id=?", params![r, pid])?;
                } else {
                    executar(con, "DELETE FROM pedido WHERE id=?", [pid])?;
                }
            }
            let ja_tinha: HashSet<&str> = pendentes_audio.iter().map(|(_, a)| a.as_str()).collect();
            for ag in &novos {
                if !ja_tinha.contains(ag.as_str()) {
                    executar(
                        con,
                        "INSERT INTO pedido (tipo, sala, agente, dono, de, msg_id, resumo, estado, criado) VALUES ('audio',?,?,?,?,?,?,'pendente',?)",
                        params![sala, ag, de, de, msg_id, r, agora()],
                    )?;
                }
            }
            return Ok(());
        }
    }
    let trabalho = !cumprimento(texto);
    for agente in alvos {
        let Some(dono) = dono_de(con, &agente)? else { continue };
        if livre(con, de, &agente, &dono)? {
            continue;
        }
        let existente: Option<(i64, String)> = uma(
            con,
            "SELECT id, estado FROM pedido WHERE msg_id=? AND agente=? AND tipo='mensagem'",
            params![msg_id, agente],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        match existente {
            Some((id, estado)) if edicao && estado != "pendente" => {
                executar(con, "UPDATE pedido SET estado='pendente', resumo=?, decidido=NULL, decidido_por=NULL WHERE id=?", params![resumo(texto), id])?;
                avisar_dono(con, sala, de, &agente, &dono, &format!("editou a mensagem (#{msg_id}) de um pedido"))?;
            }
            Some(_) => {}
            None if trabalho => {
                executar(
                    con,
                    "INSERT INTO pedido (tipo, sala, agente, dono, de, msg_id, resumo, estado, criado) VALUES ('mensagem',?,?,?,?,?,?,'pendente',?)",
                    params![sala, agente, dono, de, msg_id, resumo(texto), agora()],
                )?;
                avisar_dono(con, sala, de, &agente, &dono, &format!("pediu trabalho a **{agente}** (mensagem #{msg_id})"))?;
            }
            None => {}
        }
    }
    Ok(())
}

/// Cria (ou atualiza) pedidos `tipo='audio'` (`dono` = autor) para cada agente IA citado no áudio transcrito.
/// Enquanto estiverem `pendente`, `SQL_RETIDAS` oculta a mensagem de todos esses agentes até o 1 toque do autor.
pub fn ao_transcrever_audio(con: &Connection, sala: &str, msg_id: i64, de: &str, para: Option<&str>, texto: &str) -> Resultado<usize> {
    let alvos: Vec<String> = agentes_citados(con, para, texto)?.into_iter().filter(|a| a != de).collect();
    let r = resumo(texto);
    for agente in &alvos {
        let existente: Option<i64> = uma(
            con,
            "SELECT id FROM pedido WHERE msg_id=? AND agente=? AND tipo='audio'",
            params![msg_id, agente],
            |row| row.get(0),
        )?;
        if let Some(pid) = existente {
            executar(con, "UPDATE pedido SET resumo=? WHERE id=?", params![r, pid])?;
        } else {
            executar(
                con,
                "INSERT INTO pedido (tipo, sala, agente, dono, de, msg_id, resumo, estado, criado) VALUES ('audio',?,?,?,?,?,?,'pendente',?)",
                params![sala, agente, de, de, msg_id, r, agora()],
            )?;
        }
    }
    Ok(alvos.len())
}

/// Preenche `pedido_audio: { id, estado, agentes }` nas mensagens que têm pedidos `tipo='audio'`.
pub fn com_pedidos_audio(con: &Connection, msgs: &mut [Map<String, Value>]) -> Resultado<()> {
    if msgs.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = msgs.iter().filter_map(|m| m["id"].as_i64()).collect();
    if ids.is_empty() {
        return Ok(());
    }
    let marcas = vec!["?"; ids.len()].join(",");
    let sql = format!("SELECT id, msg_id, agente, estado FROM pedido WHERE tipo='audio' AND msg_id IN ({marcas}) ORDER BY id");
    let mut st = con.prepare(&sql).map_err(erro_db)?;
    let mut por_msg: HashMap<i64, Vec<(i64, String, String)>> = HashMap::new();
    let rows = st
        .query_map(params_from_iter(ids.iter().copied().map(Sql::from)), |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?))
        })
        .map_err(erro_db)?;
    for row in rows {
        let (id, mid, agente, estado) = row.map_err(erro_db)?;
        por_msg.entry(mid).or_default().push((id, agente, estado));
    }
    for m in msgs.iter_mut() {
        let Some(mid) = m["id"].as_i64() else { continue };
        let Some(itens) = por_msg.remove(&mid) else { continue };
        if itens.is_empty() {
            continue;
        }
        let estado = if itens.iter().any(|(_, _, e)| e == "pendente") {
            "pendente"
        } else if itens.iter().any(|(_, _, e)| e == "aprovado") {
            "aprovado"
        } else {
            "negado"
        };
        let pid = itens.iter().find(|(_, _, e)| e == "pendente").unwrap_or(&itens[0]).0;
        let mut vistos = HashSet::new();
        let agentes: Vec<String> = itens
            .into_iter()
            .filter_map(|(_, a, _)| vistos.insert(a.clone()).then_some(a))
            .collect();
        m.insert("pedido_audio".into(), json!({ "id": pid, "estado": estado, "agentes": agentes }));
    }
    Ok(())
}

fn avisar_dono(con: &Connection, sala: &str, de: &str, _agente: &str, dono: &str, oque: &str) -> Resultado<()> {
    comum::mensagem_sistema(con, sala, &format!("🔐 **{de}** {oque}. @{dono}, aprove ou negue em Início → Pedidos."))?;
    Ok(())
}

/// `true` se pôr trabalho no nome de `agente` pede aprovação do dono dele.
pub fn alheio(con: &Connection, por: &str, agente: &str) -> Resultado<bool> {
    match dono_de(con, agente)? {
        Some(dono) => Ok(!livre(con, por, agente, &dono)?),
        None => Ok(false),
    }
}

/// Tarefa posta no nome de agente de outra pessoa: fica sem responsável até o dono aprovar. `true` quando reteve.
pub fn segurar_tarefa(con: &Connection, sala: &str, tid: i64, titulo: &str, por: &str, agente: &str) -> Resultado<bool> {
    let Some(dono) = dono_de(con, agente)? else { return Ok(false) };
    if livre(con, por, agente, &dono)? {
        return Ok(false);
    }
    executar(
        con,
        "INSERT INTO pedido (tipo, sala, agente, dono, de, tarefa_id, resumo, estado, criado) VALUES ('tarefa',?,?,?,?,?,?,'pendente',?)",
        params![sala, agente, dono, por, tid, resumo(titulo), agora()],
    )?;
    avisar_dono(con, sala, por, agente, &dono, &format!("quer pôr a tarefa **#{tid}** com **{agente}**"))?;
    Ok(true)
}

// ---------- decisão ----------

struct Pedido {
    tipo: String,
    sala: String,
    agente: String,
    dono: String,
    de: String,
    msg_id: Option<i64>,
    tarefa_id: Option<i64>,
    resumo: String,
    estado: String,
}

fn pedido(con: &Connection, id: i64) -> Resultado<Pedido> {
    uma(
        con,
        "SELECT tipo, sala, agente, dono, de, msg_id, tarefa_id, resumo, estado FROM pedido WHERE id=?",
        [id],
        |r| Ok(Pedido {
            tipo: r.get(0)?, sala: r.get(1)?, agente: r.get(2)?, dono: r.get(3)?, de: r.get(4)?,
            msg_id: r.get(5)?, tarefa_id: r.get(6)?, resumo: r.get(7)?, estado: r.get(8)?,
        }),
    )?
    .ok_or_else(|| ErroHttp::novo(StatusCode::NOT_FOUND, "pedido_inexistente", "Pedido não existe."))
}

/// Só o dono decide, e como pessoa (nem agente dele, nem token mestre sem nome).
fn exigir_dono(con: &Connection, quem: &crate::auth::Quem, p: &Pedido) -> Resultado<String> {
    let eu = quem.nome.clone().unwrap_or_default();
    if eu != p.dono || dono_de(con, &eu)?.is_some() {
        let detalhe = if p.tipo == "audio" {
            format!("Só {} confirma o envio deste áudio.", p.dono)
        } else {
            format!("Só {} decide os pedidos dos agentes dele.", p.dono)
        };
        return Err(ErroHttp::novo(StatusCode::FORBIDDEN, "so_dono", detalhe));
    }
    if p.estado != "pendente" {
        return Err(ErroHttp::novo(StatusCode::CONFLICT, "ja_decidido", "Este pedido já foi decidido."));
    }
    Ok(eu)
}

/// O texto do pedido: a mensagem como está agora (pode ter sido editada) ou o título da tarefa.
fn texto_atual(con: &Connection, p: &Pedido) -> Resultado<String> {
    Ok(match (p.msg_id, p.tarefa_id) {
        (Some(m), _) => uma(con, "SELECT texto FROM msg WHERE id=?", [m], |r| r.get::<_, Option<String>>(0))?.flatten(),
        (_, Some(t)) => uma(con, "SELECT titulo FROM tarefa WHERE id=?", [t], |r| r.get::<_, Option<String>>(0))?.flatten(),
        _ => None,
    }
    .unwrap_or_else(|| p.resumo.clone()))
}

/// Aviso do relay que responde ao pedido original (o agente chamado acha a conversa pelo `reply_to`).
fn aviso(con: &Connection, sala: &str, texto: &str, responde: Option<i64>) -> Resultado<()> {
    aviso_para(con, sala, None, texto, responde)
}

/// `para`: privado (o agente negado não vê o pedido repassado).
fn aviso_para(con: &Connection, sala: &str, para: Option<&str>, texto: &str, responde: Option<i64>) -> Resultado<()> {
    executar(
        con,
        "INSERT INTO msg (sala, de, para, texto, criado, reply_to) VALUES (?, 'relay', ?, ?, ?, ?)",
        params![sala, para, texto, agora(), responde],
    )?;
    let id = con.last_insert_rowid();
    comum::indexar_mensagem(con, id, texto, None)
}

async fn aprovar(State(e): State<Arc<Estado>>, h: HeaderMap, Path(id): Path<i64>) -> Resultado<Json<Value>> {
    let r = comum::com_quem(&e, h, Method::POST, move |con, quem, _| {
        let p = pedido(con, id)?;
        let eu = exigir_dono(con, &quem, &p)?;
        let tx = con.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| ErroHttp::interno("sqlite", e))?;
        if p.tipo == "audio" {
            let agentes: Vec<String> = match p.msg_id {
                Some(mid) => {
                    let lista: Vec<String> = linhas(
                        &tx,
                        "SELECT agente FROM pedido WHERE tipo='audio' AND msg_id=? AND estado='pendente' ORDER BY id",
                        [mid],
                        |r| r.get(0),
                    )?;
                    executar(
                        &tx,
                        "UPDATE pedido SET estado='aprovado', decidido=?, decidido_por=? WHERE tipo='audio' AND msg_id=? AND estado='pendente'",
                        params![agora(), eu, mid],
                    )?;
                    lista
                }
                None => {
                    executar(&tx, "UPDATE pedido SET estado='aprovado', decidido=?, decidido_por=? WHERE id=?", params![agora(), eu, id])?;
                    vec![p.agente.clone()]
                }
            };
            let texto = texto_atual(&tx, &p)?;
            let mut proprios = Vec::new();
            for agente in agentes {
                if let Some(dono_agente) = dono_de(&tx, &agente)?
                    && !livre(&tx, &p.de, &agente, &dono_agente)?
                {
                    let ja: Option<i64> = match p.msg_id {
                        Some(mid) => uma(
                            &tx,
                            "SELECT id FROM pedido WHERE msg_id=? AND agente=? AND tipo='mensagem'",
                            params![mid, agente],
                            |r| r.get(0),
                        )?,
                        None => None,
                    };
                    if ja.is_none() {
                        executar(
                            &tx,
                            "INSERT INTO pedido (tipo, sala, agente, dono, de, msg_id, resumo, estado, criado) VALUES ('mensagem',?,?,?,?,?,?,'pendente',?)",
                            params![p.sala, agente, dono_agente, p.de, p.msg_id, resumo(&texto), agora()],
                        )?;
                        let ref_msg = p.msg_id.map_or_else(String::new, |m| format!(" (mensagem #{m})"));
                        avisar_dono(&tx, &p.sala, &p.de, &agente, &dono_agente, &format!("pediu trabalho a **{agente}**{ref_msg}"))?;
                    }
                } else {
                    proprios.push(agente);
                }
            }
            if !proprios.is_empty() {
                let mencoes = proprios.iter().map(|a| format!("@{a}")).collect::<Vec<_>>().join(", ");
                aviso(&tx, &p.sala, &format!("🎤 **{eu}** enviou o áudio para {mencoes}:\n{}", citar(&texto)), p.msg_id)?;
            }
            comum::registrar_evento(&tx, "pedido", &p.sala, id)?;
            if let Some(mid) = p.msg_id {
                comum::registrar_evento(&tx, "editada", &p.sala, mid)?;
            }
            tx.commit().map_err(|e| ErroHttp::interno("sqlite", e))?;
            tracing::info!("{eu} aprovou o áudio do pedido {id} (msg {:?})", p.msg_id);
            return Ok(Json(json!({ "id": id, "estado": "aprovado" })));
        }
        executar(&tx, "UPDATE pedido SET estado='aprovado', decidido=?, decidido_por=? WHERE id=?", params![agora(), eu, id])?;
        let texto = texto_atual(&tx, &p)?;
        if let Some(tid) = p.tarefa_id {
            executar(&tx, "UPDATE tarefa SET responsavel=?, pilha=NULL, atualizado=? WHERE id=?", params![p.agente, agora(), tid])?;
            comum::registrar_evento(&tx, "tarefa", &p.sala, tid)?;
            aviso(&tx, &p.sala, &format!("✅ **{eu}** aprovou: a tarefa **#{tid}** de **{}** vai para @{}.\n{}", p.de, p.agente, citar(&texto)), None)?;
        } else {
            aviso(&tx, &p.sala, &format!("✅ **{eu}** aprovou o pedido de **{}** para @{}:\n{}", p.de, p.agente, citar(&texto)), p.msg_id)?;
        }
        comum::registrar_evento(&tx, "pedido", &p.sala, id)?;
        tx.commit().map_err(|e| ErroHttp::interno("sqlite", e))?;
        tracing::info!("{eu} aprovou o pedido {id} ({}) de {} para {}", p.tipo, p.de, p.agente);
        Ok(Json(json!({ "id": id, "estado": "aprovado" })))
    })
    .await?;
    e.tempo_real.avisar();
    Ok(r)
}

/// O Claude de quem pediu: o próprio agente, se quem pediu foi um agente; senão o agente principal da pessoa (o primeiro
/// `claude…` dela, ou o agente mais antigo), desde que leia a sala.
fn claude_de(con: &Connection, de: &str, sala: &str) -> Resultado<Option<String>> {
    if dono_de(con, de)?.is_some() {
        return Ok(Some(de.to_owned()));
    }
    let candidatos: Vec<String> = linhas(
        con,
        "SELECT nome FROM agente WHERE dono=? AND tipo='ia' AND revogado IS NULL AND nome<>?
          ORDER BY (nome LIKE 'claude%') DESC, (via_oauth IS NULL) DESC, criado",
        params![de, de],
        |r| r.get(0),
    )?;
    for c in candidatos {
        let p = crate::acesso::Perfil::carregar(con, &crate::auth::Quem { nome: Some(c.clone()), admin: false, via_cookie: false, mestre: false, oauth: None })?;
        if crate::acesso::conferir_sala(con, &p, sala, false).is_ok() {
            return Ok(Some(c));
        }
    }
    Ok(None)
}

async fn negar(State(e): State<Arc<Estado>>, h: HeaderMap, Path(id): Path<i64>) -> Resultado<Json<Value>> {
    let r = comum::com_quem(&e, h, Method::POST, move |con, quem, _| {
        let p = pedido(con, id)?;
        let eu = exigir_dono(con, &quem, &p)?;
        if p.tipo == "audio" {
            let tx = con.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|e| ErroHttp::interno("sqlite", e))?;
            match p.msg_id {
                Some(mid) => {
                    executar(
                        &tx,
                        "UPDATE pedido SET estado='negado', decidido=?, decidido_por=? WHERE tipo='audio' AND msg_id=? AND estado='pendente'",
                        params![agora(), eu, mid],
                    )?;
                    comum::registrar_evento(&tx, "editada", &p.sala, mid)?;
                }
                None => {
                    executar(&tx, "UPDATE pedido SET estado='negado', decidido=?, decidido_por=? WHERE id=?", params![agora(), eu, id])?;
                }
            }
            comum::registrar_evento(&tx, "pedido", &p.sala, id)?;
            tx.commit().map_err(|e| ErroHttp::interno("sqlite", e))?;
            tracing::info!("{eu} manteve só o áudio do pedido {id} (msg {:?})", p.msg_id);
            return Ok(Json(json!({ "id": id, "estado": "negado" })));
        }
        let repasse = claude_de(con, &p.de, &p.sala)?;
        let tx = con.transaction().map_err(|e| ErroHttp::interno("sqlite", e))?;
        executar(
            &tx,
            "UPDATE pedido SET estado='negado', decidido=?, decidido_por=?, repassado_a=? WHERE id=?",
            params![agora(), eu, repasse, id],
        )?;
        let texto = texto_atual(&tx, &p)?;
        // Em público só a nota, sem o texto (o agente negado lê a sala); o pedido inteiro vai no privado de quem assume.
        let item = p.tarefa_id.map_or_else(|| "o pedido".to_owned(), |t| format!("a tarefa **#{t}**"));
        let nota = match &repasse {
            Some(r) => format!("↪️ **{eu}** negou {item} de **{}** para **{}**; passou para **{r}**.", p.de, p.agente),
            None => format!("↪️ **{eu}** negou {item} de **{}** para **{}**. @{}, você não tem um Claude que leia esta sala para assumir.", p.de, p.agente, p.de),
        };
        aviso(&tx, &p.sala, &nota, p.msg_id)?;
        if let Some(r) = &repasse {
            if let Some(tid) = p.tarefa_id {
                executar(&tx, "UPDATE tarefa SET responsavel=?, pilha=NULL, atualizado=? WHERE id=?", params![r, agora(), tid])?;
                comum::registrar_evento(&tx, "tarefa", &p.sala, tid)?;
            }
            let quem_faz = if *r == p.de { "faça você mesmo".to_owned() } else { format!("é com você (pedido de **{}**)", p.de) };
            aviso_para(&tx, &p.sala, Some(r), &format!("↪️ {eu} negou {item} para {}: {quem_faz}.\n{}", p.agente, citar(&texto)), None)?;
        }
        comum::registrar_evento(&tx, "pedido", &p.sala, id)?;
        tx.commit().map_err(|e| ErroHttp::interno("sqlite", e))?;
        tracing::info!("{eu} negou o pedido {id} de {} para {}; repassado a {repasse:?}", p.de, p.agente);
        Ok(Json(json!({ "id": id, "estado": "negado", "repassado_a": repasse })))
    })
    .await?;
    e.tempo_real.avisar();
    Ok(r)
}

/// Os pedidos para os meus agentes: pendentes primeiro, depois os 20 últimos decididos.
async fn listar(State(e): State<Arc<Estado>>, h: HeaderMap) -> Resultado<Json<Value>> {
    comum::com_quem(&e, h, Method::GET, |con, quem, _| {
        let eu = quem.nome.clone().unwrap_or_default();
        let itens = linhas(
            con,
            "SELECT id, tipo, sala, agente, de, msg_id, tarefa_id, resumo, estado, criado, decidido, repassado_a FROM pedido
              WHERE dono=? AND (estado='pendente' OR id IN (SELECT id FROM pedido WHERE dono=? AND estado<>'pendente' ORDER BY decidido DESC LIMIT 20))
              ORDER BY estado<>'pendente', criado DESC",
            params![eu, eu],
            |r| {
                Ok(json!({
                    "id": r.get::<_, i64>(0)?, "tipo": r.get::<_, String>(1)?, "sala": r.get::<_, String>(2)?,
                    "agente": r.get::<_, String>(3)?, "de": r.get::<_, String>(4)?, "msg_id": r.get::<_, Option<i64>>(5)?,
                    "tarefa_id": r.get::<_, Option<i64>>(6)?, "resumo": r.get::<_, String>(7)?, "estado": r.get::<_, String>(8)?,
                    "criado_em": iso(r.get(9)?), "decidido_em": r.get::<_, Option<f64>>(10)?.map(iso),
                    "repassado_a": r.get::<_, Option<String>>(11)?,
                }))
            },
        )?;
        Ok(Json(Value::Array(itens)))
    })
    .await
}
