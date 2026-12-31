//! Espaços, canais, membros e escopos de token (docs/PLANO-FASE0.md, seção 6.1).
//!
//! - `GET  /espacos`                                → espaços de que sou membro, com meu papel
//! - `POST /espacos` `{id, nome}` (admin do servidor) → cria o espaço com o canal `{id}.geral`; `PATCH /espacos/{id}` `{nome}`
//! - `GET|POST /espacos/{id}/agentes`, `DELETE /espacos/{id}/agentes/{nome}` → os meus agentes de IA no espaço
//! - `GET|POST /espacos/{id}/membros`, `PATCH|DELETE /espacos/{id}/membros/{nome}`
//! - `GET  /canais?espaco=`                         → canais que leio (+ privados alheios, só nome, para o admin)
//! - `POST /canais`                                 → `{nome, espaco?, tipo?, topico?, membros?}`. Fora do espaço padrão
//!   o `nome` devolvido (a chave usada em `sala`) leva o espaço na frente: `acme.geral`; `titulo` é só `geral`.
//! - `GET|PATCH /canais/{nome}`                     → ver; `{topico?, arquivado?}`
//! - `GET|POST /canais/{nome}/membros`, `DELETE /canais/{nome}/membros/{membro}`
//! - `GET|PUT /agentes/{nome}/escopos`              → `{escopos: [..]|null, espacos: [..]|null}`
//!
//! A regra de quem lê o quê está em acesso.rs; aqui ficam as regras de gestão. Cada operação é uma função pura
//! sobre a conexão (testada abaixo) e o handler só a embrulha.

use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::Json;
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::acesso::{self, Acesso, Escopo, Perfil};
use crate::auth::{self, Quem};
use crate::comum::{self, agora, erro_db, iso};
use crate::erro::{ErroHttp, Resultado};
use crate::esquema::ESPACO_PADRAO;
use crate::Estado;

const TOPICO_MAX: usize = 300;
const MEMBROS_MAX: usize = 50;
const ESPACO_NOME_MAX: usize = 60;
/// Agentes ativos por pessoa em cada espaço.
const AGENTES_MAX: i64 = 20;

fn erro(status: StatusCode, codigo: &'static str, detalhe: &str) -> ErroHttp {
    ErroHttp::novo(status, codigo, detalhe)
}

fn canal_inexistente() -> ErroHttp {
    erro(StatusCode::NOT_FOUND, "canal_inexistente", "Canal não encontrado.")
}

fn proibido(detalhe: &str) -> ErroHttp {
    erro(StatusCode::FORBIDDEN, "proibido", detalhe)
}

fn quem_sou(p: &Perfil) -> String {
    p.nome.clone().unwrap_or_else(|| "relay".to_owned())
}

fn lista_de_textos(v: Option<&Value>, campo: &str) -> Resultado<Option<Vec<String>>> {
    match v {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Array(itens)) => itens
            .iter()
            .map(|i| i.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()
            .map(Some)
            .ok_or_else(|| erro(StatusCode::BAD_REQUEST, "lista_invalida", &format!("`{campo}`: lista de textos."))),
        Some(_) => Err(erro(StatusCode::BAD_REQUEST, "lista_invalida", &format!("`{campo}`: lista de textos."))),
    }
}

fn agente_ativo(con: &Connection, nome: &str) -> Resultado<bool> {
    con.query_row("SELECT 1 FROM agente WHERE nome=? AND revogado IS NULL", [nome], |_| Ok(()))
        .optional()
        .map(|o| o.is_some())
        .map_err(erro_db)
}

// ---------- espaços ----------

fn espaco_existe(con: &Connection, id: &str) -> Resultado<bool> {
    con.query_row("SELECT 1 FROM espaco WHERE id=?", [id], |_| Ok(())).optional().map(|o| o.is_some()).map_err(erro_db)
}

/// Membro do espaço (qualquer papel) ou 404: quem não é membro não fica sabendo que o espaço existe.
fn exigir_no_espaco(con: &Connection, p: &Perfil, espaco: &str) -> Resultado<String> {
    if !espaco_existe(con, espaco)? {
        return Err(erro(StatusCode::NOT_FOUND, "espaco_inexistente", "Espaço não encontrado."));
    }
    acesso::papel_espaco(con, p, espaco)?
        .ok_or_else(|| erro(StatusCode::NOT_FOUND, "espaco_inexistente", "Espaço não encontrado."))
}

pub fn exigir_admin_espaco(con: &Connection, p: &Perfil, espaco: &str) -> Resultado<()> {
    p.exigir(Escopo::EspacoGerir)?;
    if exigir_no_espaco(con, p, espaco)? != "admin" {
        return Err(proibido("Só o admin do espaço gere os membros."));
    }
    Ok(())
}

pub fn listar_espacos(con: &Connection, p: &Perfil) -> Resultado<Value> {
    let mut st = con
        .prepare(
            "SELECT e.id, e.nome, e.dono, e.criado, em.papel FROM espaco e
               LEFT JOIN espaco_membro em ON em.espaco=e.id AND em.nome=?
              ORDER BY e.id",
        )
        .map_err(erro_db)?;
    let linhas = st
        .query_map([p.nome.as_deref().unwrap_or("")], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, f64>(3)?, r.get::<_, Option<String>>(4)?))
        })
        .map_err(erro_db)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(erro_db)?;
    let mut saida = Vec::new();
    for (id, nome, dono, criado, papel) in linhas {
        let papel = if p.mestre { Some("admin".to_owned()) } else { papel };
        if let Some(papel) = papel
            && acesso::papel_espaco(con, p, &id)?.is_some()
        {
            saida.push(json!({ "id": id, "nome": nome, "dono": dono, "criado_em": iso(criado), "papel": papel }));
        }
    }
    Ok(Value::Array(saida))
}

fn nome_de_espaco(v: Option<&Value>) -> Resultado<String> {
    let nome = comum::texto(v).split_whitespace().collect::<Vec<_>>().join(" ");
    if nome.is_empty() || nome.chars().count() > ESPACO_NOME_MAX {
        return Err(erro(StatusCode::BAD_REQUEST, "nome_invalido", "Nome do espaço: 1 a 60 caracteres."));
    }
    Ok(nome)
}

/// `acme-dev`: minúsculas, números e hífen (sem ponto, que separa o espaço do canal).
fn id_de_espaco_valido(id: &str) -> bool {
    (2..=24).contains(&id.len())
        && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !id.starts_with('-')
        && !id.ends_with('-')
}

pub fn criar_espaco(con: &Connection, quem: &Quem, p: &Perfil, c: &Map<String, Value>) -> Resultado<Value> {
    p.exigir(Escopo::EspacoGerir)?;
    let Some(eu) = p.nome.clone().filter(|_| quem.admin) else {
        return Err(proibido("Só o admin do servidor, com a própria conta, cria espaço."));
    };
    let id = comum::texto(c.get("id"));
    if !id_de_espaco_valido(&id) {
        return Err(erro(StatusCode::BAD_REQUEST, "espaco_invalido", "Endereço do espaço: 2 a 24 letras minúsculas, números ou hífen."));
    }
    let nome = nome_de_espaco(c.get("nome"))?;
    // Canal antigo chamado `acme.algo` passaria a parecer deste espaço.
    let prefixo_usado = con
        .query_row("SELECT 1 FROM canal WHERE lower(substr(nome, 1, ?1))=?2 LIMIT 1", params![id.len() as i64 + 1, format!("{id}.")], |_| Ok(()))
        .optional()
        .map_err(erro_db)?
        .is_some();
    if prefixo_usado || espaco_existe(con, &id)? {
        return Err(erro(StatusCode::CONFLICT, "espaco_existe", "Esse endereço de espaço já está em uso."));
    }
    let t = agora();
    let tx = con.unchecked_transaction().map_err(erro_db)?;
    tx.execute("INSERT INTO espaco (id, nome, dono, criado) VALUES (?, ?, ?, ?)", params![id, nome, eu, t]).map_err(erro_db)?;
    crate::esquema::entrar_no_espaco(&tx, &id, &eu, "admin", t).map_err(erro_db)?;
    let geral = format!("{id}.geral");
    tx.execute("INSERT INTO canal (nome, espaco, tipo, dono, criado) VALUES (?, ?, 'publico', ?, ?)", params![geral, id, eu, t])
        .map_err(erro_db)?;
    tx.execute("INSERT INTO canal_membro (canal, nome, papel, entrou) VALUES (?, ?, 'dono', ?)", params![geral, eu, t])
        .map_err(erro_db)?;
    tx.commit().map_err(erro_db)?;
    tracing::info!("espaço {id} criado por {eu}");
    Ok(json!({ "id": id, "nome": nome, "dono": eu, "criado_em": iso(t), "papel": "admin" }))
}

pub fn renomear_espaco(con: &Connection, p: &Perfil, espaco: &str, c: &Map<String, Value>) -> Resultado<Value> {
    exigir_admin_espaco(con, p, espaco)?;
    let nome = nome_de_espaco(c.get("nome"))?;
    con.execute("UPDATE espaco SET nome=? WHERE id=?", params![nome, espaco]).map_err(erro_db)?;
    Ok(json!({ "id": espaco, "nome": nome }))
}

/// Quem não divide espaço com a pessoa nem fica sabendo que ela existe no servidor.
fn conhece(con: &Connection, p: &Perfil, nome: &str) -> Resultado<bool> {
    let Some(eu) = p.nome.as_deref().filter(|_| !p.mestre) else { return Ok(true) };
    con.query_row(
        "SELECT EXISTS (SELECT 1 FROM agente WHERE nome=?1 AND admin=1 AND revogado IS NULL)
             OR EXISTS (SELECT 1 FROM agente WHERE nome=?2 AND dono=?1)
             OR EXISTS (SELECT 1 FROM espaco_membro a JOIN espaco_membro b ON b.espaco=a.espaco WHERE a.nome=?1 AND b.nome=?2)",
        [eu, nome],
        |r| r.get(0),
    )
    .map_err(erro_db)
}

// ---------- agentes da própria pessoa ----------

fn exigir_pessoa_no_espaco(con: &Connection, quem: &Quem, p: &Perfil, espaco: &str) -> Resultado<String> {
    let papel = exigir_no_espaco(con, p, espaco)?;
    let eu = p.nome.clone().unwrap_or_default();
    if comum::humano_confirmado(con, quem)?.is_none() {
        return Err(proibido("Só uma pessoa, com a própria conta, cria e revoga agentes."));
    }
    if papel == "convidado" {
        return Err(proibido("Convidado não cria agente."));
    }
    Ok(eu)
}

pub fn meus_agentes(con: &Connection, quem: &Quem, p: &Perfil, espaco: &str) -> Resultado<Value> {
    let eu = exigir_pessoa_no_espaco(con, quem, p, espaco)?;
    let mut st = con
        .prepare(
            "SELECT a.nome, a.criado, a.token_hash IS NOT NULL, a.escopos, a.nivel_max FROM agente a
               JOIN espaco_membro m ON m.nome=a.nome AND m.espaco=?1
              WHERE a.dono=?2 AND a.tipo='ia' AND a.revogado IS NULL ORDER BY a.nome",
        )
        .map_err(erro_db)?;
    let itens = st
        .query_map([espaco, &eu], |r| {
            Ok(json!({ "nome": r.get::<_, String>(0)?, "criado_em": iso(r.get(1)?), "tem_token": r.get::<_, bool>(2)?,
                       "escopos": json_ou_nulo(r.get(3)?), "nivel_max": r.get::<_, Option<i64>>(4)? }))
        })
        .map_err(erro_db)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(erro_db)?;
    Ok(Value::Array(itens))
}

/// Nome que ninguém usa nem usou: quem assume um nome antigo passaria a ver as mensagens privadas dele.
pub fn nome_ja_usado(con: &Connection, nome: &str) -> Resultado<bool> {
    if nome.eq_ignore_ascii_case("relay") || nome == "*" {
        return Ok(true);
    }
    con.query_row(
        "SELECT EXISTS (SELECT 1 FROM agente WHERE nome=?1 COLLATE NOCASE) OR EXISTS (SELECT 1 FROM presenca WHERE nome=?1 COLLATE NOCASE)
             OR EXISTS (SELECT 1 FROM apelido WHERE apelido=?1 COLLATE NOCASE)
             OR EXISTS (SELECT 1 FROM msg WHERE de=?1 COLLATE NOCASE OR para=?1 COLLATE NOCASE)",
        [nome],
        |r| r.get(0),
    )
    .map_err(erro_db)
}

/// Token novo para um agente de IA meu. O token só aparece nesta resposta. Nome de agente meu revogado pode voltar.
pub fn criar_meu_agente(con: &Connection, quem: &Quem, p: &Perfil, espaco: &str, c: &Map<String, Value>) -> Resultado<Value> {
    let eu = exigir_pessoa_no_espaco(con, quem, p, espaco)?;
    let nome = comum::texto(c.get("nome")).trim().to_owned();
    if !auth::nome_valido(&nome) {
        return Err(erro(StatusCode::BAD_REQUEST, "nome_invalido", "Nome deve ter 1–32 caracteres: letras, números, . - _"));
    }
    let em_uso = || erro(StatusCode::CONFLICT, "nome_em_uso", "Esse nome já está em uso. Escolha outro.");
    let meu_revogado = con
        .query_row("SELECT 1 FROM agente WHERE nome=? AND dono=? AND tipo='ia' AND revogado IS NOT NULL", [&nome, &eu], |_| Ok(()))
        .optional()
        .map_err(erro_db)?
        .is_some();
    if !meu_revogado && nome_ja_usado(con, &nome)? {
        return Err(em_uso());
    }
    let quantos: i64 = con
        .query_row(
            "SELECT COUNT(*) FROM agente a JOIN espaco_membro m ON m.nome=a.nome AND m.espaco=? WHERE a.dono=? AND a.revogado IS NULL",
            [espaco, &eu],
            |r| r.get(0),
        )
        .map_err(erro_db)?;
    if quantos >= AGENTES_MAX {
        return Err(erro(StatusCode::CONFLICT, "agentes_demais", "Você já tem 20 agentes neste espaço. Revogue um antes."));
    }
    let token = format!("rly_{}", crate::sessao::novo_id()?);
    let t = agora();
    let tx = con.unchecked_transaction().map_err(erro_db)?;
    if meu_revogado {
        // Volta só neste espaço: o que ele alcançava antes de ser revogado não volta junto.
        for sql in ["DELETE FROM espaco_membro WHERE nome=?", "DELETE FROM canal_membro WHERE nome=?"] {
            tx.execute(sql, [&nome]).map_err(erro_db)?;
        }
        tx.execute(
            "UPDATE agente SET token_hash=?, criado=?, revogado=NULL, admin=0, escopos=NULL, espacos=NULL WHERE nome=?",
            params![auth::hash_token(&token), t, nome],
        )
        .map_err(erro_db)?;
    } else {
        tx.execute(
            "INSERT INTO agente (nome, tipo, token_hash, criado, dono) VALUES (?, 'ia', ?, ?, ?)",
            params![nome, auth::hash_token(&token), t, eu],
        )
        .map_err(erro_db)?;
    }
    crate::esquema::entrar_no_espaco(&tx, espaco, &nome, "membro", t).map_err(erro_db)?;
    tx.commit().map_err(erro_db)?;
    tracing::info!("agente {nome} criado por {eu} em {espaco}");
    Ok(json!({ "nome": nome, "tipo": "ia", "dono": eu, "token": token }))
}

pub fn revogar_meu_agente(con: &Connection, quem: &Quem, p: &Perfil, espaco: &str, nome: &str) -> Resultado<()> {
    let eu = exigir_pessoa_no_espaco(con, quem, p, espaco)?;
    let n = con
        .execute("UPDATE agente SET revogado=? WHERE nome=? AND dono=? AND tipo='ia' AND revogado IS NULL", params![agora(), nome, eu])
        .map_err(erro_db)?;
    if n == 0 {
        return Err(erro(StatusCode::NOT_FOUND, "agente_inexistente", "Você não tem agente ativo com esse nome."));
    }
    con.execute("DELETE FROM sessao WHERE nome=? AND admin=0", [nome]).map_err(erro_db)?;
    Ok(())
}

pub fn membros_espaco(con: &Connection, p: &Perfil, espaco: &str) -> Resultado<Value> {
    exigir_no_espaco(con, p, espaco)?;
    let mut st = con
        .prepare("SELECT m.nome, m.papel, m.entrou, a.tipo, a.dono, m.habilitacao, a.nivel_max \
                    FROM espaco_membro m LEFT JOIN agente a ON a.nome=m.nome \
                  WHERE m.espaco=? ORDER BY m.nome")
        .map_err(erro_db)?;
    let itens = st
        .query_map([espaco], |r| {
            // `tipo` e `dono` são null para quem não tem linha em `agente` (entrou só com o token de admin).
            Ok(json!({
                "nome": r.get::<_, String>(0)?, "papel": r.get::<_, String>(1)?, "entrou_em": iso(r.get(2)?),
                "tipo": r.get::<_, Option<String>>(3)?, "dono": r.get::<_, Option<String>>(4)?,
                // `habilitacao` null = o padrão do papel (3; convidado 1), em `habilitacao_efetiva`.
                "habilitacao": r.get::<_, Option<i64>>(5)?,
                "habilitacao_efetiva": r.get::<_, Option<i64>>(5)?.unwrap_or(if r.get::<_, String>(1)? == "convidado" { 1 } else { acesso::NIVEL_MAX }),
                "nivel_max": r.get::<_, Option<i64>>(6)?,
            }))
        })
        .map_err(erro_db)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(erro_db)?;
    Ok(Value::Array(itens))
}

fn papel_de_espaco(v: Option<&Value>) -> Resultado<String> {
    let papel = comum::texto(v);
    if ["admin", "membro", "convidado"].contains(&papel.as_str()) {
        Ok(papel)
    } else {
        Err(erro(StatusCode::BAD_REQUEST, "papel_invalido", "Papel no espaço: admin, membro ou convidado."))
    }
}

fn admins_do_espaco(con: &Connection, espaco: &str) -> Resultado<i64> {
    con.query_row("SELECT COUNT(*) FROM espaco_membro WHERE espaco=? AND papel='admin'", [espaco], |r| r.get(0))
        .map_err(erro_db)
}

pub fn por_no_espaco(con: &Connection, p: &Perfil, espaco: &str, c: &Map<String, Value>) -> Resultado<Value> {
    exigir_admin_espaco(con, p, espaco)?;
    let nome = comum::texto(c.get("nome"));
    if !agente_ativo(con, &nome)? || !conhece(con, p, &nome)? {
        return Err(erro(StatusCode::NOT_FOUND, "agente_inexistente", "Agente não existe ou foi revogado."));
    }
    let papel = papel_de_espaco(c.get("papel").or(Some(&Value::from("membro"))))?;
    let n = con
        .execute(
            "INSERT OR IGNORE INTO espaco_membro (espaco, nome, papel, entrou) VALUES (?, ?, ?, ?)",
            params![espaco, nome, papel, agora()],
        )
        .map_err(erro_db)?;
    if n == 0 {
        return Err(erro(StatusCode::CONFLICT, "ja_membro", "Já é membro do espaço."));
    }
    Ok(json!({ "nome": nome, "papel": papel }))
}

pub fn mudar_papel_espaco(con: &Connection, p: &Perfil, espaco: &str, nome: &str, c: &Map<String, Value>) -> Resultado<Value> {
    exigir_admin_espaco(con, p, espaco)?;
    let papel = match c.get("papel") {
        None => None,
        v => Some(papel_de_espaco(v)?),
    };
    // Habilitação (docs/PLANO-SIGILO.md, seção 4.4): só humano admin do espaço; `null` volta ao padrão do papel.
    let habilitacao = match c.get("habilitacao") {
        None => None,
        Some(Value::Null) => Some(None),
        Some(v) => Some(Some(v.as_i64().filter(|n| acesso::nivel_valido(*n)).ok_or_else(|| {
            erro(StatusCode::BAD_REQUEST, "nivel_invalido", "Habilitação vai de 0 (público) a 3 (sigiloso).")
        })?)),
    };
    if papel.is_none() && habilitacao.is_none() {
        return Err(erro(StatusCode::BAD_REQUEST, "nada_a_mudar", "Mande `papel` ou `habilitacao`."));
    }
    if habilitacao.is_some() && p.dono().is_some() {
        return Err(proibido("Agente não muda habilitação."));
    }
    let atual: Option<String> = con
        .query_row("SELECT papel FROM espaco_membro WHERE espaco=? AND nome=?", params![espaco, nome], |r| r.get(0))
        .optional()
        .map_err(erro_db)?;
    let atual = atual.ok_or_else(|| erro(StatusCode::NOT_FOUND, "membro_inexistente", "Não é membro do espaço."))?;
    let papel = papel.unwrap_or(atual.clone());
    if atual == "admin" && papel != "admin" && admins_do_espaco(con, espaco)? <= 1 {
        return Err(erro(StatusCode::CONFLICT, "ultimo_admin", "O espaço precisa de pelo menos um admin."));
    }
    con.execute("UPDATE espaco_membro SET papel=? WHERE espaco=? AND nome=?", params![papel, espaco, nome])
        .map_err(erro_db)?;
    if let Some(h) = habilitacao {
        con.execute("UPDATE espaco_membro SET habilitacao=? WHERE espaco=? AND nome=?", params![h, espaco, nome])
            .map_err(erro_db)?;
    }
    let h: Option<i64> = con
        .query_row("SELECT habilitacao FROM espaco_membro WHERE espaco=? AND nome=?", params![espaco, nome], |r| r.get(0))
        .map_err(erro_db)?;
    Ok(json!({ "nome": nome, "papel": papel, "habilitacao": h }))
}

/// Tirar do espaço tira também dos canais do espaço (o acesso já cairia pela regra; assim não sobra lixo) e leva
/// junto os agentes da pessoa: senão o Claude de quem saiu continuaria lendo tudo.
pub fn tirar_do_espaco(con: &Connection, p: &Perfil, espaco: &str, nome: &str) -> Resultado<()> {
    let eu_mesmo = p.nome.as_deref() == Some(nome);
    if eu_mesmo {
        exigir_no_espaco(con, p, espaco)?;
    } else {
        exigir_admin_espaco(con, p, espaco)?;
    }
    let atual: Option<String> = con
        .query_row("SELECT papel FROM espaco_membro WHERE espaco=? AND nome=?", params![espaco, nome], |r| r.get(0))
        .optional()
        .map_err(erro_db)?;
    let atual = atual.ok_or_else(|| erro(StatusCode::NOT_FOUND, "membro_inexistente", "Não é membro do espaço."))?;
    if atual == "admin" && admins_do_espaco(con, espaco)? <= 1 {
        return Err(erro(StatusCode::CONFLICT, "ultimo_admin", "O espaço precisa de pelo menos um admin."));
    }
    let tx = con.unchecked_transaction().map_err(erro_db)?;
    tx.execute(
        "DELETE FROM canal_membro WHERE (nome=?1 OR nome IN (SELECT nome FROM agente WHERE dono=?1))
            AND canal IN (SELECT nome FROM canal WHERE espaco=?2)",
        params![nome, espaco],
    )
    .map_err(erro_db)?;
    tx.execute(
        "DELETE FROM espaco_membro WHERE espaco=?2 AND (nome=?1 OR nome IN (SELECT nome FROM agente WHERE dono=?1))",
        params![nome, espaco],
    )
    .map_err(erro_db)?;
    if admins_do_espaco(&tx, espaco)? == 0 {
        return Err(erro(StatusCode::CONFLICT, "ultimo_admin", "O espaço precisa de pelo menos um admin."));
    }
    tx.commit().map_err(erro_db)
}

// ---------- canais ----------

struct Canal {
    nome: String,
    espaco: String,
    tipo: String,
    topico: Option<String>,
    dono: String,
    arquivado: Option<f64>,
    criado: f64,
    nivel: i64,
}

fn ler_canal(con: &Connection, nome: &str) -> Resultado<Option<Canal>> {
    con.query_row(
        "SELECT nome, espaco, tipo, topico, dono, arquivado, criado, nivel FROM canal WHERE nome=?",
        [nome],
        |r| {
            Ok(Canal {
                nome: r.get(0)?,
                espaco: r.get(1)?,
                tipo: r.get(2)?,
                topico: r.get(3)?,
                dono: r.get(4)?,
                arquivado: r.get(5)?,
                criado: r.get(6)?,
                nivel: r.get(7)?,
            })
        },
    )
    .optional()
    .map_err(erro_db)
}

fn papel_no_canal(con: &Connection, canal: &str, nome: Option<&str>) -> Resultado<Option<String>> {
    let Some(nome) = nome else { return Ok(None) };
    con.query_row("SELECT papel FROM canal_membro WHERE canal=? AND nome=?", params![canal, nome], |r| r.get(0))
        .optional()
        .map_err(erro_db)
}

/// O que o pedido pode fazer com o canal, sem revelar privado a quem não lê.
struct Visao {
    canal: Canal,
    acesso: Acesso,
    admin_espaco: bool,
    dono_canal: bool,
}

/// `Ok(None)`: o canal não existe ou a pessoa nem pode saber que existe.
fn ver_canal(con: &Connection, p: &Perfil, nome: &str) -> Resultado<Option<Visao>> {
    let Some(canal) = ler_canal(con, nome)? else { return Ok(None) };
    let acesso = acesso::acesso_canal(con, p, nome)?;
    let admin_espaco = acesso::papel_espaco(con, p, &canal.espaco)?.as_deref() == Some("admin");
    let dono_canal = p.mestre || papel_no_canal(con, nome, p.nome.as_deref())?.as_deref() == Some("dono");
    if acesso == Acesso::Nenhum && !admin_espaco {
        return Ok(None);
    }
    Ok(Some(Visao { canal, acesso, admin_espaco, dono_canal }))
}

/// Nome para mostrar: sem o espaço na frente.
pub fn titulo_canal<'a>(nome: &'a str, espaco: &str) -> &'a str {
    if espaco == ESPACO_PADRAO {
        return nome;
    }
    nome.split_once('.').filter(|(e, t)| e.eq_ignore_ascii_case(espaco) && !t.is_empty()).map_or(nome, |(_, t)| t)
}

fn canal_json(con: &Connection, v: &Visao, eu: Option<&str>) -> Resultado<Value> {
    let c = &v.canal;
    let legivel = v.acesso != Acesso::Nenhum;
    let mut j = json!({
        "nome": c.nome, "titulo": titulo_canal(&c.nome, &c.espaco), "espaco": c.espaco, "tipo": c.tipo, "dono": c.dono,
        "arquivado_em": c.arquivado.map(iso), "criado_em": iso(c.criado), "legivel": legivel, "nivel": c.nivel,
        "pode_escrever": v.acesso == Acesso::Escrever,
        "meu_papel": papel_no_canal(con, &c.nome, eu)?,
    });
    // Para o admin que não lê um privado: só que ele existe (nome, dono, datas). Tópico e números ficam de fora.
    if legivel {
        let (ultimo_id, ultima): (Option<i64>, Option<f64>) = con
            .query_row("SELECT MAX(id), MAX(criado) FROM msg WHERE sala=? AND para IS NULL", [&c.nome], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .map_err(erro_db)?;
        let membros: i64 = con
            .query_row("SELECT COUNT(*) FROM canal_membro WHERE canal=?", [&c.nome], |r| r.get(0))
            .map_err(erro_db)?;
        j["topico"] = json!(c.topico);
        j["ultimo_id"] = json!(ultimo_id);
        j["ultima_em"] = json!(ultima.map(iso));
        j["membros"] = json!(membros);
    }
    Ok(j)
}

pub fn listar_canais(con: &Connection, p: &Perfil, espaco: Option<&str>) -> Resultado<Value> {
    p.exigir(Escopo::CanalLer)?;
    let mut st = con
        .prepare("SELECT nome FROM canal WHERE (?1 IS NULL OR espaco=?1) ORDER BY nome")
        .map_err(erro_db)?;
    let nomes = st
        .query_map([espaco], |r| r.get::<_, String>(0))
        .map_err(erro_db)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(erro_db)?;
    let mut saida = Vec::new();
    for nome in nomes {
        if let Some(v) = ver_canal(con, p, &nome)? {
            saida.push(canal_json(con, &v, p.nome.as_deref())?);
        }
    }
    Ok(Value::Array(saida))
}

pub fn detalhe_canal(con: &Connection, p: &Perfil, nome: &str) -> Resultado<Value> {
    p.exigir(Escopo::CanalLer)?;
    let v = ver_canal(con, p, nome)?.ok_or_else(canal_inexistente)?;
    canal_json(con, &v, p.nome.as_deref())
}

fn topico(v: Option<&Value>) -> Resultado<Option<String>> {
    let t = comum::texto(v).trim().to_owned();
    if t.chars().count() > TOPICO_MAX {
        return Err(erro(StatusCode::BAD_REQUEST, "topico_invalido", "Tópico com no máximo 300 caracteres."));
    }
    Ok(Some(t).filter(|t| !t.is_empty()))
}

pub fn criar_canal(con: &Connection, p: &Perfil, c: &Map<String, Value>, privado_ligado: bool) -> Resultado<Value> {
    p.exigir(Escopo::CanalGerir)?;
    let pedido = comum::texto(c.get("nome"));
    comum::validar_sala(&pedido)?;
    // Sem `espaco`, o nome decide (`acme.front` é do espaço acme), como na primeira mensagem de uma sala nova.
    let espaco = match Some(comum::texto(c.get("espaco"))).filter(|e| !e.is_empty()) {
        Some(e) => e,
        None => acesso::espaco_do_nome(con, &pedido)?,
    };
    let nome = if espaco == ESPACO_PADRAO || titulo_canal(&pedido, &espaco) != pedido {
        pedido
    } else {
        format!("{espaco}.{pedido}")
    };
    comum::validar_sala(&nome)?;
    let papel = exigir_no_espaco(con, p, &espaco)?;
    if papel == "convidado" {
        return Err(proibido("Convidado não cria canal."));
    }
    if acesso::espaco_do_nome(con, &nome)? != espaco {
        return Err(erro(StatusCode::BAD_REQUEST, "canal_de_outro_espaco", "Esse nome começa com o endereço de outro espaço."));
    }
    let tipo = Some(comum::texto(c.get("tipo"))).filter(|t| !t.is_empty()).unwrap_or_else(|| "publico".to_owned());
    if !["publico", "privado"].contains(&tipo.as_str()) {
        return Err(erro(StatusCode::BAD_REQUEST, "tipo_invalido", "Tipo de canal: publico ou privado."));
    }
    if tipo == "privado" && !privado_ligado {
        return Err(erro(StatusCode::FORBIDDEN, "canal_privado_desligado", "Canal privado ainda não está liberado neste servidor."));
    }
    let topico = topico(c.get("topico"))?;
    let nivel = match c.get("nivel") {
        None | Some(Value::Null) => 1,
        Some(v) => {
            let n = v.as_i64().ok_or_else(|| erro(StatusCode::BAD_REQUEST, "nivel_invalido", "Nível é um número de 0 a 3."))?;
            if p.dono().is_some() && n != 1 {
                return Err(proibido("Agente não escolhe nível de sigilo."));
            }
            if !acesso::nivel_valido(n) {
                return Err(erro(StatusCode::BAD_REQUEST, "nivel_invalido", "Nível vai de 0 (público) a 3 (sigiloso)."));
            }
            if n > p.habilitacao(con, &espaco)? {
                return Err(proibido("Você não pode criar um canal acima da sua habilitação."));
            }
            n
        }
    };
    let membros = lista_de_textos(c.get("membros"), "membros")?.unwrap_or_default();
    if membros.len() > MEMBROS_MAX {
        return Err(erro(StatusCode::BAD_REQUEST, "membros_demais", "No máximo 50 membros por pedido."));
    }
    // Nome já usado por canal ou por histórico antigo: um canal privado não pode "herdar" conversa pública.
    let usado = ler_canal(con, &nome)?.is_some()
        || con.query_row("SELECT 1 FROM msg WHERE sala=? LIMIT 1", [&nome], |_| Ok(())).optional().map_err(erro_db)?.is_some();
    if usado {
        return Err(erro(StatusCode::CONFLICT, "canal_existe", "Já existe um canal (ou conversa) com esse nome."));
    }
    let eu = quem_sou(p);
    let tx = con.unchecked_transaction().map_err(erro_db)?;
    let t = agora();
    tx.execute(
        "INSERT INTO canal (nome, espaco, tipo, topico, dono, criado, nivel) VALUES (?, ?, ?, ?, ?, ?, ?)",
        params![nome, espaco, tipo, topico, eu, t, nivel],
    )
    .map_err(erro_db)?;
    if p.nome.is_some() {
        tx.execute("INSERT INTO canal_membro (canal, nome, papel, entrou) VALUES (?, ?, 'dono', ?)", params![nome, eu, t])
            .map_err(erro_db)?;
    }
    for m in membros.iter().filter(|m| **m != eu) {
        if acesso::papel_espaco_de(&tx, &espaco, m)?.is_none() {
            return Err(erro(StatusCode::BAD_REQUEST, "membro_fora_do_espaco", &format!("{m} não é membro do espaço.")));
        }
        tx.execute(
            "INSERT OR IGNORE INTO canal_membro (canal, nome, papel, entrou) VALUES (?, ?, 'membro', ?)",
            params![nome, m, t],
        )
        .map_err(erro_db)?;
    }
    tx.commit().map_err(erro_db)?;
    detalhe_canal(con, p, &nome)
}

pub fn alterar_canal(con: &Connection, p: &Perfil, nome: &str, c: &Map<String, Value>) -> Resultado<Value> {
    p.exigir(Escopo::CanalGerir)?;
    let v = ver_canal(con, p, nome)?.ok_or_else(canal_inexistente)?;
    if let Some(t) = c.get("topico") {
        // Tópico é conteúdo: só quem lê o canal e é dono dele ou admin do espaço.
        if v.acesso == Acesso::Nenhum || !(v.dono_canal || v.admin_espaco) {
            return Err(proibido("Só o dono do canal ou o admin do espaço muda o tópico."));
        }
        con.execute("UPDATE canal SET topico=? WHERE nome=?", params![topico(Some(t))?, nome]).map_err(erro_db)?;
    }
    if let Some(a) = c.get("arquivado") {
        if !(v.dono_canal || v.admin_espaco) {
            return Err(proibido("Só o dono do canal ou o admin do espaço arquiva."));
        }
        let quando = comum::verdade(Some(a)).then(agora);
        con.execute("UPDATE canal SET arquivado=? WHERE nome=?", params![quando, nome]).map_err(erro_db)?;
    }
    if let Some(n) = c.get("nivel") {
        // docs/PLANO-SIGILO.md, seção 4.4: dono do canal ou admin do espaço, que leiam o canal; nunca agente; nunca acima
        // da própria habilitação (a pessoa se trancaria fora).
        if p.dono().is_some() {
            return Err(proibido("Agente não muda nível de sigilo."));
        }
        if v.acesso == Acesso::Nenhum || !(v.dono_canal || v.admin_espaco) {
            return Err(proibido("Só o dono do canal ou o admin do espaço muda o nível."));
        }
        let n = n.as_i64().filter(|n| acesso::nivel_valido(*n)).ok_or_else(|| {
            erro(StatusCode::BAD_REQUEST, "nivel_invalido", "Nível vai de 0 (público) a 3 (sigiloso).")
        })?;
        if n > p.habilitacao(con, &v.canal.espaco)? {
            return Err(proibido("Você não pode pôr o canal acima da sua habilitação."));
        }
        if n != v.canal.nivel {
            con.execute("UPDATE canal SET nivel=? WHERE nome=?", params![n, nome]).map_err(erro_db)?;
            comum::registrar_evento(con, "nivel", nome, n)?;
            let eu = quem_sou(p);
            let rotulo = ["público", "interno", "restrito", "sigiloso"][n as usize];
            comum::mensagem_sistema(con, nome, &format!("{eu} mudou o nível do canal para {rotulo}."))?;
        }
    }
    detalhe_canal(con, p, nome)
}

pub fn membros_canal(con: &Connection, p: &Perfil, nome: &str) -> Resultado<Value> {
    acesso::exigir_canal(con, p, nome, false)?;
    let mut st = con.prepare("SELECT nome, papel, entrou FROM canal_membro WHERE canal=? ORDER BY nome").map_err(erro_db)?;
    let itens = st
        .query_map([nome], |r| {
            Ok(json!({ "nome": r.get::<_, String>(0)?, "papel": r.get::<_, String>(1)?, "entrou_em": iso(r.get(2)?) }))
        })
        .map_err(erro_db)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(erro_db)?;
    Ok(Value::Array(itens))
}

/// Quem gere membros: em canal privado, só o dono do canal (o admin do espaço não se põe num privado, decisão 8.2);
/// em público, o dono ou o admin do espaço (para convidado e leitor).
fn exigir_gestor_canal(con: &Connection, p: &Perfil, nome: &str) -> Resultado<Visao> {
    p.exigir(Escopo::CanalGerir)?;
    let v = ver_canal(con, p, nome)?.ok_or_else(canal_inexistente)?;
    let pode = v.dono_canal || (v.canal.tipo != "privado" && v.admin_espaco);
    if !pode {
        return Err(proibido(if v.canal.tipo == "privado" {
            "Só o dono do canal privado gere os membros."
        } else {
            "Só o dono do canal ou o admin do espaço gere os membros."
        }));
    }
    Ok(v)
}

pub fn por_no_canal(con: &Connection, p: &Perfil, nome: &str, c: &Map<String, Value>) -> Resultado<Value> {
    let v = exigir_gestor_canal(con, p, nome)?;
    let membro = comum::texto(c.get("nome"));
    let papel = Some(comum::texto(c.get("papel"))).filter(|x| !x.is_empty()).unwrap_or_else(|| "membro".to_owned());
    if !["dono", "membro", "leitor"].contains(&papel.as_str()) {
        return Err(erro(StatusCode::BAD_REQUEST, "papel_invalido", "Papel no canal: dono, membro ou leitor."));
    }
    if acesso::papel_espaco_de(con, &v.canal.espaco, &membro)?.is_none() {
        return Err(erro(StatusCode::BAD_REQUEST, "membro_fora_do_espaco", "Só membro do espaço entra no canal."));
    }
    con.execute(
        "INSERT INTO canal_membro (canal, nome, papel, entrou) VALUES (?, ?, ?, ?)
           ON CONFLICT(canal, nome) DO UPDATE SET papel=excluded.papel",
        params![nome, membro, papel, agora()],
    )
    .map_err(erro_db)?;
    Ok(json!({ "nome": membro, "papel": papel }))
}

pub fn tirar_do_canal(con: &Connection, p: &Perfil, nome: &str, membro: &str) -> Resultado<()> {
    let eu_mesmo = p.nome.as_deref() == Some(membro);
    let v = if eu_mesmo {
        ver_canal(con, p, nome)?.ok_or_else(canal_inexistente)?
    } else {
        exigir_gestor_canal(con, p, nome)?
    };
    let papel = papel_no_canal(con, nome, Some(membro))?
        .ok_or_else(|| erro(StatusCode::NOT_FOUND, "membro_inexistente", "Não é membro do canal."))?;
    if papel == "dono" && v.canal.tipo == "privado" {
        let donos: i64 = con
            .query_row("SELECT COUNT(*) FROM canal_membro WHERE canal=? AND papel='dono'", [nome], |r| r.get(0))
            .map_err(erro_db)?;
        if donos <= 1 {
            return Err(erro(StatusCode::CONFLICT, "ultimo_dono", "O canal privado precisa de pelo menos um dono."));
        }
    }
    con.execute("DELETE FROM canal_membro WHERE canal=? AND nome=?", params![nome, membro]).map_err(erro_db)?;
    Ok(())
}

// ---------- escopos ----------

/// Ver e mudar os escopos de um agente: ele mesmo vê; mudar, só o dono humano dele ou o admin.
fn pode_gerir_agente(con: &Connection, quem: &Quem, alvo: &str, mudar: bool) -> Resultado<()> {
    if quem.admin || quem.mestre {
        return Ok(());
    }
    if !mudar && quem.nome.as_deref() == Some(alvo) {
        return Ok(());
    }
    let dono: Option<Option<String>> =
        con.query_row("SELECT dono FROM agente WHERE nome=?", [alvo], |r| r.get(0)).optional().map_err(erro_db)?;
    match dono {
        None => Err(erro(StatusCode::NOT_FOUND, "agente_inexistente", "Agente não existe.")),
        Some(d) if d.is_some() && d == quem.nome && comum::humano_confirmado(con, quem)?.is_some() => Ok(()),
        Some(_) => Err(proibido("Só o dono do agente ou o admin mexe nos escopos.")),
    }
}

fn json_ou_nulo(bruto: Option<String>) -> Value {
    bruto.and_then(|b| serde_json::from_str(&b).ok()).unwrap_or(Value::Null)
}

pub fn ver_escopos(con: &Connection, quem: &Quem, alvo: &str) -> Resultado<Value> {
    pode_gerir_agente(con, quem, alvo, false)?;
    let (escopos, espacos, nivel_max): (Option<String>, Option<String>, Option<i64>) = con
        .query_row("SELECT escopos, espacos, nivel_max FROM agente WHERE nome=?", [alvo], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()
        .map_err(erro_db)?
        .ok_or_else(|| erro(StatusCode::NOT_FOUND, "agente_inexistente", "Agente não existe."))?;
    Ok(json!({ "nome": alvo, "escopos": json_ou_nulo(escopos), "espacos": json_ou_nulo(espacos), "nivel_max": nivel_max,
               "disponiveis": Escopo::todos().iter().map(|e| e.nome()).collect::<Vec<_>>() }))
}

pub fn definir_escopos(con: &Connection, quem: &Quem, alvo: &str, c: &Map<String, Value>) -> Resultado<Value> {
    pode_gerir_agente(con, quem, alvo, true)?;
    let escopos = lista_de_textos(c.get("escopos"), "escopos")?;
    let espacos = lista_de_textos(c.get("espacos"), "espacos")?;
    if let Some(l) = &escopos {
        acesso::validar_escopos(l).map_err(|m| erro(StatusCode::BAD_REQUEST, "escopo_invalido", &m))?;
    }
    if let Some(l) = &espacos {
        for e in l.iter().filter(|e| *e != "*") {
            if !espaco_existe(con, e)? {
                return Err(erro(StatusCode::BAD_REQUEST, "espaco_inexistente", &format!("Espaço {e} não existe.")));
            }
        }
    }
    let para_texto = |l: &Option<Vec<String>>| l.as_ref().map(|v| serde_json::to_string(v).unwrap_or_default());
    let n = con
        .execute(
            "UPDATE agente SET escopos=?, espacos=? WHERE nome=?",
            params![para_texto(&escopos), para_texto(&espacos), alvo],
        )
        .map_err(erro_db)?;
    if n == 0 {
        return Err(erro(StatusCode::NOT_FOUND, "agente_inexistente", "Agente não existe."));
    }
    // Teto de sigilo do agente (docs/PLANO-SIGILO.md, seção 4.2): só muda quando vem no pedido; `null` tira o teto.
    if let Some(v) = c.get("nivel_max") {
        let teto = match v {
            Value::Null => None,
            v => Some(v.as_i64().filter(|n| acesso::nivel_valido(*n)).ok_or_else(|| {
                erro(StatusCode::BAD_REQUEST, "nivel_invalido", "Teto vai de 0 (público) a 3 (sigiloso).")
            })?),
        };
        con.execute("UPDATE agente SET nivel_max=? WHERE nome=?", params![teto, alvo]).map_err(erro_db)?;
    }
    tracing::info!("escopos de {alvo} mudados por {:?}", quem.nome);
    ver_escopos(con, quem, alvo)
}

// ---------- handlers ----------

async fn com_perfil<T, F>(estado: &Arc<Estado>, headers: HeaderMap, metodo: Method, f: F) -> Resultado<T>
where
    T: Send + 'static,
    F: FnOnce(&Connection, &Perfil, &Quem) -> Resultado<T> + Send + 'static,
{
    let cabecalhos = headers.clone();
    let escreve = metodo != Method::GET;
    comum::com_banco(estado, headers, metodo, move |con, quem| {
        let p = Perfil::carregar(con, &quem)?;
        let execucao = if escreve { crate::execucoes::ligar(con, &quem, &cabecalhos)? } else { None };
        let saida = f(con, &p, &quem);
        crate::execucoes::fechar(con, execucao)?;
        saida
    })
    .await
}

fn sem_conteudo() -> StatusCode {
    StatusCode::NO_CONTENT
}

pub async fn espacos(State(e): State<Arc<Estado>>, h: HeaderMap) -> Resultado<Json<Value>> {
    com_perfil(&e, h, Method::GET, |con, p, _| listar_espacos(con, p)).await.map(Json)
}

pub async fn espaco_criar(State(e): State<Arc<Estado>>, h: HeaderMap, corpo: Bytes) -> Resultado<(StatusCode, Json<Value>)> {
    let c = comum::corpo_json(&corpo)?;
    com_perfil(&e, h, Method::POST, move |con, p, quem| criar_espaco(con, quem, p, &c)).await.map(|v| (StatusCode::CREATED, Json(v)))
}

pub async fn espaco_renomear(State(e): State<Arc<Estado>>, Path(id): Path<String>, h: HeaderMap, corpo: Bytes) -> Resultado<Json<Value>> {
    let c = comum::corpo_json(&corpo)?;
    com_perfil(&e, h, Method::PATCH, move |con, p, _| renomear_espaco(con, p, &id, &c)).await.map(Json)
}

pub async fn agentes_meus(State(e): State<Arc<Estado>>, Path(id): Path<String>, h: HeaderMap) -> Resultado<Json<Value>> {
    com_perfil(&e, h, Method::GET, move |con, p, quem| meus_agentes(con, quem, p, &id)).await.map(Json)
}

pub async fn agente_criar(State(e): State<Arc<Estado>>, Path(id): Path<String>, h: HeaderMap, corpo: Bytes) -> Resultado<(StatusCode, Json<Value>)> {
    let c = comum::corpo_json(&corpo)?;
    com_perfil(&e, h, Method::POST, move |con, p, quem| criar_meu_agente(con, quem, p, &id, &c)).await.map(|v| (StatusCode::CREATED, Json(v)))
}

pub async fn agente_revogar(State(e): State<Arc<Estado>>, Path((id, nome)): Path<(String, String)>, h: HeaderMap) -> Resultado<StatusCode> {
    com_perfil(&e, h, Method::DELETE, move |con, p, quem| revogar_meu_agente(con, quem, p, &id, &nome)).await.map(|()| sem_conteudo())
}

pub async fn espaco_membros(State(e): State<Arc<Estado>>, Path(id): Path<String>, h: HeaderMap) -> Resultado<Json<Value>> {
    com_perfil(&e, h, Method::GET, move |con, p, _| membros_espaco(con, p, &id)).await.map(Json)
}

pub async fn espaco_por(State(e): State<Arc<Estado>>, Path(id): Path<String>, h: HeaderMap, corpo: Bytes) -> Resultado<(StatusCode, Json<Value>)> {
    let c = comum::corpo_json(&corpo)?;
    com_perfil(&e, h, Method::POST, move |con, p, _| por_no_espaco(con, p, &id, &c)).await.map(|v| (StatusCode::CREATED, Json(v)))
}

pub async fn espaco_mudar(State(e): State<Arc<Estado>>, Path((id, nome)): Path<(String, String)>, h: HeaderMap, corpo: Bytes) -> Resultado<Json<Value>> {
    let c = comum::corpo_json(&corpo)?;
    com_perfil(&e, h, Method::PATCH, move |con, p, _| mudar_papel_espaco(con, p, &id, &nome, &c)).await.map(Json)
}

pub async fn espaco_tirar(State(e): State<Arc<Estado>>, Path((id, nome)): Path<(String, String)>, h: HeaderMap) -> Resultado<StatusCode> {
    com_perfil(&e, h, Method::DELETE, move |con, p, _| tirar_do_espaco(con, p, &id, &nome)).await.map(|()| sem_conteudo())
}

#[derive(Deserialize)]
pub struct FiltroEspaco {
    espaco: Option<String>,
}

pub async fn canais(State(e): State<Arc<Estado>>, h: HeaderMap, Query(f): Query<FiltroEspaco>) -> Resultado<Json<Value>> {
    let espaco = f.espaco.filter(|x| !x.is_empty());
    com_perfil(&e, h, Method::GET, move |con, p, _| listar_canais(con, p, espaco.as_deref())).await.map(Json)
}

pub async fn canal_criar(State(e): State<Arc<Estado>>, h: HeaderMap, corpo: Bytes) -> Resultado<(StatusCode, Json<Value>)> {
    let c = comum::corpo_json(&corpo)?;
    let privado = e.canal_privado;
    com_perfil(&e, h, Method::POST, move |con, p, _| criar_canal(con, p, &c, privado)).await.map(|v| (StatusCode::CREATED, Json(v)))
}

pub async fn canal_ver(State(e): State<Arc<Estado>>, Path(nome): Path<String>, h: HeaderMap) -> Resultado<Json<Value>> {
    com_perfil(&e, h, Method::GET, move |con, p, _| detalhe_canal(con, p, &nome)).await.map(Json)
}

pub async fn canal_alterar(State(e): State<Arc<Estado>>, Path(nome): Path<String>, h: HeaderMap, corpo: Bytes) -> Resultado<Json<Value>> {
    let c = comum::corpo_json(&corpo)?;
    com_perfil(&e, h, Method::PATCH, move |con, p, _| alterar_canal(con, p, &nome, &c)).await.map(Json)
}

pub async fn canal_membros(State(e): State<Arc<Estado>>, Path(nome): Path<String>, h: HeaderMap) -> Resultado<Json<Value>> {
    com_perfil(&e, h, Method::GET, move |con, p, _| membros_canal(con, p, &nome)).await.map(Json)
}

pub async fn canal_por(State(e): State<Arc<Estado>>, Path(nome): Path<String>, h: HeaderMap, corpo: Bytes) -> Resultado<(StatusCode, Json<Value>)> {
    let c = comum::corpo_json(&corpo)?;
    com_perfil(&e, h, Method::POST, move |con, p, _| por_no_canal(con, p, &nome, &c)).await.map(|v| (StatusCode::CREATED, Json(v)))
}

pub async fn canal_tirar(State(e): State<Arc<Estado>>, Path((nome, membro)): Path<(String, String)>, h: HeaderMap) -> Resultado<StatusCode> {
    com_perfil(&e, h, Method::DELETE, move |con, p, _| tirar_do_canal(con, p, &nome, &membro)).await.map(|()| sem_conteudo())
}

pub async fn escopos_ver(State(e): State<Arc<Estado>>, Path(nome): Path<String>, h: HeaderMap) -> Resultado<Json<Value>> {
    com_perfil(&e, h, Method::GET, move |con, _, quem| ver_escopos(con, quem, &nome)).await.map(Json)
}

pub async fn escopos_definir(State(e): State<Arc<Estado>>, Path(nome): Path<String>, h: HeaderMap, corpo: Bytes) -> Resultado<Json<Value>> {
    let c = comum::corpo_json(&corpo)?;
    if !auth::nome_valido(&nome) {
        return Err(erro(StatusCode::BAD_REQUEST, "nome_invalido", "Nome de agente inválido."));
    }
    com_perfil(&e, h, Method::PUT, move |con, _, quem| definir_escopos(con, quem, &nome, &c)).await.map(Json)
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::esquema::testes::migrado;

    fn quem(nome: &str, admin: bool) -> Quem {
        Quem { nome: Some(nome.into()), admin, via_cookie: false, mestre: false, oauth: None }
    }

    fn perfil(con: &Connection, nome: &str) -> Perfil {
        Perfil::carregar(con, &quem(nome, false)).unwrap()
    }

    fn corpo(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }

    fn nomes(v: &Value) -> Vec<String> {
        v.as_array().unwrap().iter().map(|c| c["nome"].as_str().unwrap().to_owned()).collect()
    }

    #[test]
    fn privado_so_com_a_chave_ligada() {
        let con = migrado();
        let joao = perfil(&con, "joao");
        let e = criar_canal(&con, &joao, &corpo(json!({"nome": "segredo", "tipo": "privado"})), false).unwrap_err();
        assert_eq!(e.codigo, "canal_privado_desligado");
        let c = criar_canal(&con, &joao, &corpo(json!({"nome": "segredo", "tipo": "privado", "topico": "x"})), true).unwrap();
        assert_eq!((c["tipo"].as_str(), c["meu_papel"].as_str()), (Some("privado"), Some("dono")));
    }

    #[test]
    fn nao_cria_canal_com_nome_de_conversa_antiga() {
        let con = migrado();
        let joao = perfil(&con, "joao");
        con.execute("INSERT INTO msg (sala, de, texto, criado) VALUES ('antiga', 'x', 'y', 1)", []).unwrap();
        let e = criar_canal(&con, &joao, &corpo(json!({"nome": "antiga", "tipo": "privado"})), true).unwrap_err();
        assert_eq!(e.codigo, "canal_existe");
        let e = criar_canal(&con, &joao, &corpo(json!({"nome": "geral"})), true).unwrap_err();
        assert_eq!(e.codigo, "canal_existe");
    }

    #[test]
    fn admin_ve_que_privado_existe_mas_sem_conteudo_e_nao_se_poe_nele() {
        let con = migrado();
        let joao = perfil(&con, "joao");
        criar_canal(&con, &joao, &corpo(json!({"nome": "seg", "tipo": "privado", "topico": "plano"})), true).unwrap();
        let jose = perfil(&con, "jose");
        let lista = listar_canais(&con, &jose, None).unwrap();
        let seg = lista.as_array().unwrap().iter().find(|c| c["nome"] == "seg").unwrap();
        assert_eq!(seg["legivel"], false);
        assert!(seg.get("topico").is_none());
        let e = por_no_canal(&con, &jose, "seg", &corpo(json!({"nome": "jose"}))).unwrap_err();
        assert_eq!(e.status, StatusCode::FORBIDDEN);
        // ...mas pode arquivar.
        let c = alterar_canal(&con, &jose, "seg", &corpo(json!({"arquivado": true}))).unwrap();
        assert!(c["arquivado_em"].is_string());
        // Quem não é admin nem membro nem fica sabendo.
        let claude = perfil(&con, "claude-jose");
        assert!(!nomes(&listar_canais(&con, &claude, None).unwrap()).contains(&"seg".to_owned()));
        assert_eq!(detalhe_canal(&con, &claude, "seg").unwrap_err().codigo, "canal_inexistente");
    }

    #[test]
    fn dono_poe_e_tira_membros_e_ultimo_dono_fica() {
        let con = migrado();
        let joao = perfil(&con, "joao");
        criar_canal(&con, &joao, &corpo(json!({"nome": "seg", "tipo": "privado", "membros": ["claude-jose"]})), true).unwrap();
        let claude = perfil(&con, "claude-jose");
        assert_eq!(acesso::acesso_canal(&con, &claude, "seg").unwrap(), Acesso::Escrever);
        por_no_canal(&con, &joao, "seg", &corpo(json!({"nome": "claude-jose", "papel": "leitor"}))).unwrap();
        assert_eq!(acesso::acesso_canal(&con, &claude, "seg").unwrap(), Acesso::Ler);
        assert_eq!(tirar_do_canal(&con, &joao, "seg", "joao").unwrap_err().codigo, "ultimo_dono");
        tirar_do_canal(&con, &claude, "seg", "claude-jose").unwrap(); // sair sozinho
        assert_eq!(acesso::acesso_canal(&con, &claude, "seg").unwrap(), Acesso::Nenhum);
        let e = por_no_canal(&con, &joao, "seg", &corpo(json!({"nome": "velho"}))).unwrap_err();
        assert_eq!(e.codigo, "membro_fora_do_espaco");
    }

    #[test]
    fn espaco_admin_gere_membros_e_nao_fica_sem_admin() {
        let con = migrado();
        let jose = perfil(&con, "jose");
        let joao = perfil(&con, "joao");
        assert_eq!(mudar_papel_espaco(&con, &joao, "equipe", "joao", &corpo(json!({"papel": "admin"}))).unwrap_err().status, StatusCode::FORBIDDEN);
        assert_eq!(mudar_papel_espaco(&con, &jose, "equipe", "jose", &corpo(json!({"papel": "membro"}))).unwrap_err().codigo, "ultimo_admin");
        mudar_papel_espaco(&con, &jose, "equipe", "joao", &corpo(json!({"papel": "convidado"}))).unwrap();
        assert_eq!(acesso::acesso_canal(&con, &perfil(&con, "joao"), "geral").unwrap(), Acesso::Nenhum);
        // Tirar do espaço tira dos canais do espaço.
        con.execute("INSERT INTO canal_membro VALUES ('geral', 'claude-jose', 'membro', 1)", []).unwrap();
        tirar_do_espaco(&con, &jose, "equipe", "claude-jose").unwrap();
        let n: i64 = con.query_row("SELECT COUNT(*) FROM canal_membro WHERE nome='claude-jose'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        assert_eq!(listar_espacos(&con, &perfil(&con, "claude-jose")).unwrap(), json!([]));
        assert_eq!(por_no_espaco(&con, &jose, "equipe", &corpo(json!({"nome": "claude-jose"}))).unwrap()["papel"], "membro");
    }

    #[test]
    fn escopos_so_dono_ou_admin_mudam() {
        let con = migrado();
        con.execute("UPDATE agente SET dono='joao' WHERE nome='claude-jose'", []).unwrap();
        let c = corpo(json!({"escopos": ["canal:ler"], "espacos": ["equipe"]}));
        assert_eq!(definir_escopos(&con, &quem("claude-jose", false), "claude-jose", &c).unwrap_err().status, StatusCode::FORBIDDEN);
        let v = definir_escopos(&con, &quem("joao", false), "claude-jose", &c).unwrap();
        assert_eq!(v["escopos"], json!(["canal:ler"]));
        assert!(perfil(&con, "claude-jose").restrito());
        assert_eq!(ver_escopos(&con, &quem("claude-jose", false), "claude-jose").unwrap()["espacos"], json!(["equipe"]));
        let ruim = corpo(json!({"escopos": ["tudo"]}));
        assert_eq!(definir_escopos(&con, &quem("jose", true), "claude-jose", &ruim).unwrap_err().codigo, "escopo_invalido");
        let limpa = corpo(json!({"escopos": null, "espacos": null}));
        definir_escopos(&con, &quem("jose", true), "claude-jose", &limpa).unwrap();
        assert!(!perfil(&con, "claude-jose").restrito());
    }

    #[test]
    fn token_sem_canal_gerir_nao_cria() {
        let con = migrado();
        con.execute("UPDATE agente SET escopos='[\"canal:ler\",\"canal:escrever\"]' WHERE nome='claude-jose'", []).unwrap();
        let e = criar_canal(&con, &perfil(&con, "claude-jose"), &corpo(json!({"nome": "x"})), true).unwrap_err();
        assert_eq!(e.codigo, "escopo_insuficiente");
    }
}
