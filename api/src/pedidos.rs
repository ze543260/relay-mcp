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

use std::collections::HashSet;
use std::sync::Arc;

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use regex::Regex;
use rusqlite::{params, Connection};
use serde_json::{json, Value};
use std::sync::LazyLock;

use crate::comum::{self, agora, executar, iso, linhas, uma};
use crate::erro::{ErroHttp, Resultado};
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
pub fn ao_postar(con: &Connection, sala: &str, msg_id: i64, de: &str, para: Option<&str>, texto: &str, edicao: bool) -> Resultado<()> {
    let mut alvos: Vec<String> = para.map(str::to_owned).into_iter().collect();
    alvos.extend(MENCAO.captures_iter(texto).map(|c| c[1].to_owned()));
    let mut vistos = HashSet::new();
    let trabalho = !cumprimento(texto);
    for agente in alvos.into_iter().filter(|a| vistos.insert(a.to_lowercase())) {
        let Some(dono) = dono_de(con, &agente)? else { continue };
        if livre(con, de, &agente, &dono)? {
            continue;
        }
        let existente: Option<(i64, String)> =
            uma(con, "SELECT id, estado FROM pedido WHERE msg_id=? AND agente=?", params![msg_id, agente], |r| Ok((r.get(0)?, r.get(1)?)))?;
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
        return Err(ErroHttp::novo(StatusCode::FORBIDDEN, "so_dono", format!("Só {} decide os pedidos dos agentes dele.", p.dono)));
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
        let tx = con.transaction().map_err(|e| ErroHttp::interno("sqlite", e))?;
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
        // Agente antigo, criado antes do campo dono, só se acha pelo nome (`claude-julio` é do julio).
        "SELECT nome FROM agente WHERE tipo='ia' AND revogado IS NULL AND nome<>?1
            AND (dono=?1 OR ((dono IS NULL OR dono='') AND nome LIKE '%-' || ?1))
          ORDER BY (dono=?1) DESC, (nome LIKE 'claude%') DESC, (via_oauth IS NULL) DESC, criado",
        params![de],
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
