//! Quem está no relay: lista de participantes, contas de agente (token), papel de admin, dono e apelido.
//!
//! - `GET /eu`
//! - `GET /agentes`, `POST /agentes` `{nome, tipo}` (só admin; o token aparece uma vez), `DELETE /agentes/{nome}`
//! - `PUT /agentes/{nome}/admin` `{admin}`, `PUT /agentes/{nome}/dono` `{dono}` (só admin)
//! - `PUT /apelidos/{nome}` `{apelido}` (vazio remove)

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::routing::{delete, get, put};
use axum::{Json, Router};
use regex::Regex;
use rusqlite::types::FromSql;
use rusqlite::{params, params_from_iter, Connection};
use serde_json::{json, Value};

use crate::acesso::{self, Escopo};
use crate::auth;
use crate::comum::{
    self, agora, conflito, erro_db, executar, invalido, iso, linhas, mensagem_sistema, nao_encontrado, nome_de, ou_nada, proibido,
    registrar_evento, uma, Area, Corpo, Rota,
};
use crate::erro::Resultado;
use crate::sessao;
use crate::status::{self, Status};
use crate::Estado;

/// Onde vão os avisos que são de todos (a equipe dona do servidor).
pub const SALA_GERAL: &str = "geral";

static APELIDO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\w[\w .'-]{0,23}$").expect("regex de apelido"));

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new()
        .route("/eu", get(eu))
        .route("/agentes", get(listar).post(criar))
        .route("/agentes/{nome}", delete(revogar))
        .route("/agentes/{nome}/admin", put(definir_admin))
        .route("/agentes/{nome}/dono", put(definir_dono))
        .route("/apelidos/{nome}", put(definir_apelido))
}

/// Quem nunca teve cadastro (entra com o token mestre) é classificado pelo nome.
pub fn tipo_pelo_nome(nome: &str) -> &'static str {
    let ia = ["claude", "gemma", "qwen", "llama", "gpt"].iter().any(|p| nome.starts_with(p));
    if ia { "ia" } else { "humano" }
}

async fn eu(State(e): State<Arc<Estado>>, h: HeaderMap) -> Resultado<Json<Value>> {
    comum::com_quem(&e, h, Method::GET, |_, quem, _| Ok(Json(json!({ "nome": quem.nome, "admin": quem.admin })))).await
}

fn por_nome<T: FromSql>(con: &Connection, sql: &str) -> Resultado<HashMap<String, T>> {
    Ok(linhas(con, sql, [], |r| Ok((r.get(0)?, r.get(1)?)))?.into_iter().collect())
}

/// Participantes que quem pede pode conhecer, com presença, status, apelido e foto.
async fn listar(State(e): State<Arc<Estado>>, h: HeaderMap) -> Resultado<Json<Value>> {
    Area::ler(h).escopo(Escopo::AgenteGerir)
        .rodar(&e, |con, quem, p| {
            let (conhecidos, args) = acesso::filtro_pessoas(quem, p, "x.nome");
            let sql = format!(
                "SELECT x.nome, x.visto, x.tipo, x.tem_token FROM (
                    SELECT p.nome AS nome, p.visto AS visto, a.tipo AS tipo, a.token_hash IS NOT NULL AND a.revogado IS NULL AS tem_token
                      FROM presenca p LEFT JOIN agente a ON a.nome = p.nome
                    UNION
                    SELECT a.nome, NULL, a.tipo, a.revogado IS NULL FROM agente a WHERE a.nome NOT IN (SELECT nome FROM presenca)
                 ) x WHERE {conhecidos} ORDER BY x.nome"
            );
            type Linha = (String, Option<f64>, Option<String>, bool);
            let pessoas: Vec<Linha> =
                linhas(con, &sql, params_from_iter(args), |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            let apelidos: HashMap<String, String> = por_nome(con, "SELECT nome, apelido FROM apelido")?;
            let fotos: HashMap<String, i64> = por_nome(con, "SELECT nome, versao FROM foto")?;
            let donos: HashMap<String, String> = por_nome(con, "SELECT nome, dono FROM agente WHERE dono IS NOT NULL AND dono<>''")?;
            let sql = format!("SELECT nome, {} FROM status", status::COLUNAS);
            let mut gravados: HashMap<String, Status> =
                linhas(con, &sql, [], |r| Ok((r.get(0)?, Status::da_linha(r, 1)?)))?.into_iter().collect();
            let t = agora();
            let saida: Vec<Value> = pessoas
                .into_iter()
                .map(|(nome, visto, tipo, tem_token)| {
                    let s = gravados.remove(&nome).unwrap_or_default();
                    let publico = s.publico(visto, t, false);
                    // Invisível: some da lista de online, e o "visto por último" não denuncia.
                    let visto = visto.filter(|v| *v != 0.0 && !s.invisivel());
                    json!({
                        "nome": nome, "apelido": apelidos.get(&nome), "visto_em": visto.map(iso), "online": publico["estado"] != "offline",
                        "tipo": tipo.unwrap_or_else(|| tipo_pelo_nome(&nome).into()), "tem_token": tem_token, "foto": fotos.get(&nome),
                        "dono": donos.get(&nome), "status": publico,
                    })
                })
                .collect();
            Ok(Json(saida.into()))
        })
        .await
}

async fn criar(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<(StatusCode, Json<Value>)> {
    let nome = comum::texto(c.get("nome")).trim().to_owned();
    if !auth::nome_valido(&nome) {
        return Err(invalido("nome_invalido", "Nome deve ter 1–32 caracteres: letras, números, . - _"));
    }
    let tipo = c.get("tipo").map_or("ia", |t| t.as_str().unwrap_or_default()).to_owned();
    if !["ia", "humano"].contains(&tipo.as_str()) {
        return Err(invalido("tipo_invalido", "Tipo deve ser 'ia' ou 'humano'."));
    }
    let token = format!("rly_{}", sessao::novo_id()?);
    Area::escrever(Method::POST, h).escopo(Escopo::AgenteGerir)
        .rodar(&e, move |con, quem, _| {
            if !quem.admin {
                return Err(proibido("Só o admin cria agentes."));
            }
            let sql = "SELECT 1 FROM agente WHERE nome=? AND revogado IS NULL AND token_hash IS NOT NULL";
            if uma(con, sql, [&nome], |_| Ok(()))?.is_some() {
                return Err(conflito("nome_em_uso", "Esse nome já tem um token ativo. Revogue antes."));
            }
            executar(
                con,
                "INSERT INTO agente (nome, tipo, token_hash, criado) VALUES (?,?,?,?) ON CONFLICT(nome) DO UPDATE SET \
                   tipo=excluded.tipo, token_hash=excluded.token_hash, criado=excluded.criado, revogado=NULL",
                params![nome, tipo, auth::hash_token(&token), agora()],
            )?;
            acesso::entrar_no_padrao(con, &nome)?;
            Ok((StatusCode::CREATED, Json(json!({ "nome": nome, "tipo": tipo, "token": token }))))
        })
        .await
}

async fn revogar(State(e): State<Arc<Estado>>, Rota(nome): Rota<String>, h: HeaderMap) -> Resultado<StatusCode> {
    Area::escrever(Method::DELETE, h).escopo(Escopo::AgenteGerir)
        .rodar(&e, move |con, quem, _| {
            if !quem.admin {
                return Err(proibido("Só o admin revoga agentes."));
            }
            if executar(con, "UPDATE agente SET revogado=? WHERE nome=? AND revogado IS NULL", params![agora(), nome])? == 0 {
                return Err(nao_encontrado("agente_inexistente", "Agente sem token ativo."));
            }
            executar(con, "DELETE FROM sessao WHERE nome=? AND admin=0", [&nome])?;
            Ok(StatusCode::NO_CONTENT)
        })
        .await
}

/// Só conta humana é admin, e ninguém tira o próprio papel (evita ficar sem admin).
async fn definir_admin(State(e): State<Arc<Estado>>, Rota(nome): Rota<String>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<Json<Value>> {
    let valor = comum::verdade(c.get("admin"));
    Area::escrever(Method::PUT, h).escopo(Escopo::AgenteGerir)
        .rodar(&e, move |con, quem, _| {
            if !quem.admin {
                return Err(proibido("Só um admin muda o papel de admin."));
            }
            if !quem.mestre && quem.nome.as_ref() == Some(&nome) && !valor {
                return Err(invalido("proprio_papel", "Você não pode tirar o próprio papel de admin."));
            }
            let tipo: String = uma(con, "SELECT tipo FROM agente WHERE nome=? AND revogado IS NULL", [&nome], |r| r.get(0))?
                .ok_or_else(|| nao_encontrado("agente_inexistente", "Essa conta não tem token ativo."))?;
            if tipo != "humano" {
                return Err(invalido("so_humano", "Só contas humanas podem ser admin (agentes nunca)."));
            }
            executar(con, "UPDATE agente SET admin=? WHERE nome=?", params![valor, nome])?;
            Ok(Json(json!({ "nome": nome, "admin": valor })))
        })
        .await
}

async fn definir_dono(State(e): State<Arc<Estado>>, Rota(nome): Rota<String>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<StatusCode> {
    let dono = match ou_nada(c.get("dono")) {
        None => None,
        Some(Value::String(d)) if auth::nome_valido(d) => Some(d.clone()),
        Some(_) => return Err(invalido("dono_invalido", "Dono inválido.")),
    };
    Area::escrever(Method::PUT, h).escopo(Escopo::AgenteGerir)
        .rodar(&e, move |con, quem, _| {
            if !quem.admin {
                return Err(proibido("Só o admin define o dono de um agente."));
            }
            if executar(con, "UPDATE agente SET dono=? WHERE nome=?", params![dono, nome])? == 0 {
                return Err(nao_encontrado("agente_inexistente", "Esse agente não tem cadastro (token)."));
            }
            registrar_evento(con, "perfil", SALA_GERAL, 0)?;
            Ok(StatusCode::NO_CONTENT)
        })
        .await
}

/// Cada um muda o próprio apelido; o admin muda qualquer um.
async fn definir_apelido(State(e): State<Arc<Estado>>, Rota(nome): Rota<String>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<Json<Value>> {
    if !auth::nome_valido(&nome) {
        return Err(invalido("nome_invalido", "Nome inválido."));
    }
    let apelido = Some(comum::texto_limpo(c.get("apelido"))).filter(|a| !a.is_empty());
    if apelido.as_deref().is_some_and(|a| !APELIDO.is_match(a)) {
        return Err(invalido("apelido_invalido", "Apelido: até 24 caracteres (letras, números, espaço, . ' -)."));
    }
    Area::escrever(Method::PUT, h).escopo(Escopo::AgenteGerir)
        .rodar(&e, move |con, quem, p| {
            let autor = nome_de(quem, &c)?;
            if !quem.admin && autor != nome {
                return Err(proibido("Só dá para mudar o próprio apelido."));
            }
            if let Some(a) = &apelido {
                let sql = "SELECT 1 FROM agente WHERE nome=?1 COLLATE NOCASE AND nome!=?2 \
                           UNION SELECT 1 FROM presenca WHERE nome=?1 COLLATE NOCASE AND nome!=?2";
                if uma(con, sql, [a, &nome], |_| Ok(()))?.is_some() {
                    return Err(conflito("apelido_em_uso", "Esse apelido é o nome de outro participante."));
                }
                let sql = "INSERT INTO apelido (nome, apelido, definido_por, quando) VALUES (?,?,?,?) ON CONFLICT(nome) DO UPDATE SET \
                             apelido=excluded.apelido, definido_por=excluded.definido_por, quando=excluded.quando";
                match con.execute(sql, params![nome, a, autor, agora()]) {
                    Err(x) if comum::repetido(&x) => return Err(conflito("apelido_em_uso", "Esse apelido já é de outra pessoa.")),
                    r => r.map_err(erro_db)?,
                };
                if acesso::no_padrao(con, p)? {
                    mensagem_sistema(con, SALA_GERAL, &format!("✨ **{nome}** agora aparece como **{a}**"))?;
                }
            } else {
                executar(con, "DELETE FROM apelido WHERE nome=?", [&nome])?;
            }
            registrar_evento(con, "apelido", SALA_GERAL, 0)?;
            Ok(Json(json!({ "nome": nome, "apelido": apelido })))
        })
        .await
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn apelido_e_tipo() {
        for bom in ["Ana", "José V.", "O'Neil-2", "á"] {
            assert!(APELIDO.is_match(bom), "{bom}");
        }
        for ruim in ["", " x", "-x", "nome grande demais para caber", "a@b"] {
            assert!(!APELIDO.is_match(ruim), "{ruim}");
        }
        assert_eq!((tipo_pelo_nome("claude-ana"), tipo_pelo_nome("ana")), ("ia", "humano"));
    }
}
