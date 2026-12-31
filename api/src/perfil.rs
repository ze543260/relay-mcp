//! Perfil de um participante: o que ele faz, a ficha (persona) que vira instrução do agente, a foto e, para o dono, os
//! aparelhos onde o nome entrou.
//!
//! - `GET /agentes/{nome}`
//! - `PUT /agentes/{nome}/persona` `{equipe, papel, foco, tom, limites}` (dono ou admin)
//! - `GET|PUT|DELETE /agentes/{nome}/foto` (`{dados}` em base64)

use std::sync::Arc;

use axum::extract::State;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, put};
use axum::{Json, Router};
use base64::prelude::{Engine, BASE64_STANDARD};
use rusqlite::{params, params_from_iter, Connection};
use serde_json::{json, Map, Value};

use crate::acesso::{self, Escopo};
use crate::agentes::{tipo_pelo_nome, SALA_GERAL};
use crate::auth::{self, Quem};
use crate::comum::{
    self, agora, coluna, erro, erro_db, executar, humano_confirmado, invalido, iso, iso_ou_nulo, linhas, nao_encontrado, ou_nada, registrar_evento,
    uma, Area, Corpo, Rota,
};
use crate::erro::Resultado;
use crate::presenca::ONLINE_S;
use crate::Estado;

/// Campos da ficha, com o tamanho máximo de cada um.
const PERSONA: [(&str, usize); 5] = [("equipe", 60), ("papel", 160), ("foco", 160), ("tom", 80), ("limites", 240)];
const FOTO_MAX: usize = 300_000;
const CORPO_FOTO: usize = FOTO_MAX * 4 / 3 + 1024;

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new()
        .route("/agentes/{nome}", get(ver))
        .route("/agentes/{nome}/persona", put(editar_persona))
        .route("/agentes/{nome}/foto", get(foto).put(trocar_foto).delete(apagar_foto))
}

/// `dono` do agente, se ele tem cadastro e dono.
fn dono_de(con: &Connection, nome: &str) -> Resultado<Option<String>> {
    Ok(uma(con, "SELECT dono FROM agente WHERE nome=?", [nome], |r| r.get(0))?.flatten())
}

/// Quem pede, se é um humano com identidade forte e é a própria pessoa ou o dono do agente.
fn responsavel(con: &Connection, quem: &Quem, nome: &str) -> Resultado<Option<String>> {
    let Some(eu) = humano_confirmado(con, quem)? else { return Ok(None) };
    let e_dele = eu == nome || dono_de(con, nome)?.as_deref() == Some(&eu);
    Ok(e_dele.then_some(eu))
}

fn pode_editar(con: &Connection, quem: &Quem, nome: &str) -> Resultado<bool> {
    Ok(quem.admin || responsavel(con, quem, nome)?.is_some())
}

fn requer_dono(detalhe: &str) -> crate::erro::ErroHttp {
    erro(StatusCode::FORBIDDEN, "requer_dono", detalhe)
}

struct Cadastro {
    tipo: String,
    dono: Option<String>,
    criado: f64,
    revogado: Option<f64>,
    tem_token: bool,
    admin: bool,
}

async fn ver(State(e): State<Arc<Estado>>, Rota(nome): Rota<String>, h: HeaderMap) -> Resultado<Json<Value>> {
    if !auth::nome_valido(&nome) {
        return Err(invalido("nome_invalido", "Nome inválido."));
    }
    Area::ler(h).escopo(Escopo::Perfil)
        .rodar(&e, move |con, quem, p| {
            let ninguem = || nao_encontrado("participante_inexistente", "Ninguém com esse nome por aqui.");
            if !acesso::conhece(con, quem, p, &nome)? {
                return Err(ninguem());
            }
            let sql = "SELECT tipo, dono, criado, revogado, token_hash IS NOT NULL, admin FROM agente WHERE nome=?";
            let cadastro = uma(con, sql, [&nome], |r| {
                Ok(Cadastro {
                    tipo: r.get(0)?,
                    dono: r.get(1)?,
                    criado: r.get(2)?,
                    revogado: r.get(3)?,
                    tem_token: r.get(4)?,
                    admin: r.get::<_, Option<bool>>(5)?.unwrap_or(false),
                })
            })?;
            let visto: Option<f64> = uma(con, "SELECT visto FROM presenca WHERE nome=?", [&nome], |r| r.get(0))?;
            let escreveu: Option<f64> =
                con.query_row("SELECT MAX(criado) FROM msg WHERE de=?", [&nome], |r| r.get(0)).map_err(erro_db)?;
            if cadastro.is_none() && visto.is_none() && escreveu.is_none() {
                return Err(ninguem());
            }

            // Tarefas e salas de canal que quem pede não lê ficam de fora.
            let (legiveis, args) = acesso::filtro_legiveis(p, "sala");
            let com_nome = || params_from_iter(std::iter::once(&nome).chain(&args));
            let (nivel, args_nivel) = acesso::filtro_nivel_item(p, "sala", "nivel");
            let sql = format!(
                "SELECT id, sala, titulo, status, prioridade FROM tarefa WHERE responsavel=? AND status!='feito' AND {legiveis} \
                 AND {nivel} ORDER BY atualizado DESC LIMIT 20"
            );
            let tarefas = linhas(con, &sql, params_from_iter(std::iter::once(&nome).chain(&args).chain(&args_nivel)), |r| {
                Ok(json!({ "id": coluna(r, 0)?, "sala": coluna(r, 1)?, "titulo": coluna(r, 2)?, "status": coluna(r, 3)?, "prioridade": coluna(r, 4)? }))
            })?;
            let sql = format!("SELECT sala FROM msg WHERE de=? AND {legiveis} GROUP BY sala ORDER BY MAX(id) DESC LIMIT 10");
            let salas = linhas(con, &sql, com_nome(), |r| coluna(r, 0))?;
            let sql = "SELECT COUNT(*) FROM fato WHERE autor=? AND estado='vigente'";
            let fatos: i64 = con.query_row(sql, [&nome], |r| r.get(0)).map_err(erro_db)?;
            let apelido: Option<String> = uma(con, "SELECT apelido FROM apelido WHERE nome=?", [&nome], |r| r.get(0))?;
            let versao_foto: Option<i64> = uma(con, "SELECT versao FROM foto WHERE nome=?", [&nome], |r| r.get(0))?;
            let sql = "SELECT equipe, papel, foco, tom, limites, editado_por, quando FROM persona WHERE nome=?";
            let persona = uma(con, sql, [&nome], |r| {
                Ok(json!({ "equipe": coluna(r, 0)?, "papel": coluna(r, 1)?, "foco": coluna(r, 2)?, "tom": coluna(r, 3)?, "limites": coluna(r, 4)?,
                           "editado_por": coluna(r, 5)?, "editado_em": iso(r.get(6)?) }))
            })?;

            let pode = pode_editar(con, quem, &nome)?;
            let c = cadastro.as_ref();
            let mut perfil = json!({
                "nome": nome, "apelido": apelido, "tipo": c.map_or(tipo_pelo_nome(&nome), |c| &c.tipo), "dono": c.and_then(|c| c.dono.as_ref()),
                "online": visto.is_some_and(|v| agora() - v < ONLINE_S), "visto_em": iso_ou_nulo(visto),
                "ultima_mensagem_em": iso_ou_nulo(escreveu), "salas": salas, "persona": persona, "tarefas": tarefas, "fatos_registrados": fatos,
                "pode_editar": pode, "admin": c.is_some_and(|c| c.admin && c.revogado.is_none()), "foto": versao_foto,
                "pode_trocar_foto": responsavel(con, quem, &nome)?.is_some(),
            });
            if pode {
                // Auditoria, só para dono e admin: aparelhos onde esse nome entrou, do mais recente.
                let aparelhos = aparelhos(con, &nome)?;
                if let Some(c) = c {
                    perfil["acesso"] = json!({ "token_ativo": c.tem_token && c.revogado.is_none(), "criado_em": iso(c.criado),
                                               "revogado_em": iso_ou_nulo(c.revogado), "dispositivos": aparelhos });
                } else if !aparelhos.is_empty() {
                    // Sem token próprio: entra com o de admin.
                    perfil["acesso"] = json!({ "token_ativo": false, "criado_em": null, "revogado_em": null, "so_admin": true,
                                               "dispositivos": aparelhos });
                }
            }
            Ok(Json(perfil))
        })
        .await
}

fn aparelhos(con: &Connection, nome: &str) -> Resultado<Vec<Value>> {
    let sql = "SELECT rotulo, via, ip, primeiro, ultimo FROM dispositivo WHERE nome=? ORDER BY ultimo DESC LIMIT 30";
    linhas(con, sql, [nome], |r| {
        Ok(json!({ "rotulo": coluna(r, 0)?, "via": coluna(r, 1)?, "ip": coluna(r, 2)?, "primeiro_em": iso(r.get(3)?), "ultimo_em": iso(r.get(4)?) }))
    })
}

/// Os campos da ficha, na ordem de `PERSONA`; vazio vira nulo.
fn campos_da_persona(c: &Map<String, Value>) -> Resultado<Vec<Option<String>>> {
    PERSONA
        .into_iter()
        .map(|(campo, maximo)| {
            let v = comum::texto_limpo(c.get(campo));
            if v.chars().count() > maximo {
                return Err(invalido(format!("{campo}_invalido"), format!("{campo}: até {maximo} caracteres.")));
            }
            comum::sem_credencial(&v, "A ficha parece conter uma credencial. Não foi salva.")?;
            Ok(Some(v).filter(|v| !v.is_empty()))
        })
        .collect()
}

async fn editar_persona(State(e): State<Arc<Estado>>, Rota(nome): Rota<String>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<StatusCode> {
    let campos = campos_da_persona(&c)?;
    Area::escrever(Method::PUT, h).escopo(Escopo::Perfil)
        .rodar(&e, move |con, quem, _| {
            if !pode_editar(con, quem, &nome)? {
                return Err(requer_dono("Só o dono (com token humano próprio) ou o admin editam a ficha."));
            }
            let autor = quem.nome.as_deref().unwrap_or("admin");
            executar(
                con,
                "INSERT INTO persona (nome, equipe, papel, foco, tom, limites, editado_por, quando) VALUES (?,?,?,?,?,?,?,?) \
                 ON CONFLICT(nome) DO UPDATE SET equipe=excluded.equipe, papel=excluded.papel, foco=excluded.foco, tom=excluded.tom, \
                   limites=excluded.limites, editado_por=excluded.editado_por, quando=excluded.quando",
                params![nome, campos[0], campos[1], campos[2], campos[3], campos[4], autor, agora()],
            )?;
            registrar_evento(con, "perfil", SALA_GERAL, 0)?;
            Ok(StatusCode::NO_CONTENT)
        })
        .await
}

// ---------- foto ----------

/// Só bitmap: SVG aberto direto no navegador roda script. Vale a assinatura do arquivo, não o que o cliente diz.
fn tipo_da_foto(dados: &[u8]) -> Option<&'static str> {
    if dados.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if dados.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if dados.starts_with(b"RIFF") && dados.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

async fn foto(State(e): State<Arc<Estado>>, Rota(nome): Rota<String>, h: HeaderMap) -> Resultado<Response> {
    let (tipo, dados) = Area::ler(h).escopo(Escopo::Perfil)
        .rodar(&e, move |con, quem, p| {
            let achada: Option<(String, Vec<u8>)> = if acesso::conhece(con, quem, p, &nome)? {
                uma(con, "SELECT tipo, dados FROM foto WHERE nome=?", [&nome], |r| Ok((r.get(0)?, r.get(1)?)))?
            } else {
                None
            };
            achada.ok_or_else(|| nao_encontrado("sem_foto", "Sem foto de perfil."))
        })
        .await?;
    // A URL leva a versão, então a foto de uma URL nunca muda.
    let cabecalhos = [
        (header::CONTENT_TYPE, tipo.as_str()),
        (header::CACHE_CONTROL, "private, max-age=31536000, immutable"),
        (header::CONTENT_SECURITY_POLICY, "sandbox; default-src 'none'"),
    ];
    Ok((cabecalhos, dados).into_response())
}

async fn trocar_foto(State(e): State<Arc<Estado>>, Rota(nome): Rota<String>, h: HeaderMap, Corpo(c): Corpo<CORPO_FOTO>) -> Resultado<Json<Value>> {
    let dados = BASE64_STANDARD
        .decode(comum::texto(ou_nada(c.get("dados"))))
        .map_err(|_| invalido("foto_invalida", "Mande a imagem em base64 no campo dados."))?;
    let tipo = tipo_da_foto(&dados)
        .ok_or_else(|| erro(StatusCode::UNSUPPORTED_MEDIA_TYPE, "foto_formato", "Foto: PNG, JPEG ou WebP."))?;
    if dados.len() > FOTO_MAX {
        return Err(erro(StatusCode::PAYLOAD_TOO_LARGE, "foto_grande", format!("Foto: até {} KB.", FOTO_MAX / 1000)));
    }
    Area::escrever(Method::PUT, h).escopo(Escopo::Perfil)
        .rodar(&e, move |con, quem, _| {
            // Foto é identidade: nem o admin troca a dos outros (ele só remove).
            let autor = responsavel(con, quem, &nome)?.ok_or_else(|| {
                requer_dono("Só a própria pessoa (ou o dono do agente) troca a foto, com o token humano dela.")
            })?;
            let sql = "INSERT INTO foto (nome, tipo, dados, versao, editado_por, quando) VALUES (?,?,?,1,?,?) ON CONFLICT(nome) DO UPDATE SET \
                         tipo=excluded.tipo, dados=excluded.dados, versao=versao+1, editado_por=excluded.editado_por, quando=excluded.quando \
                       RETURNING versao";
            let versao: i64 = con.query_row(sql, params![nome, tipo, dados, autor, agora()], |r| r.get(0)).map_err(erro_db)?;
            registrar_evento(con, "perfil", SALA_GERAL, 0)?;
            Ok(Json(json!({ "foto": versao })))
        })
        .await
}

async fn apagar_foto(State(e): State<Arc<Estado>>, Rota(nome): Rota<String>, h: HeaderMap) -> Resultado<StatusCode> {
    Area::escrever(Method::DELETE, h).escopo(Escopo::Perfil)
        .rodar(&e, move |con, quem, _| {
            if !pode_editar(con, quem, &nome)? {
                return Err(requer_dono("Só a própria pessoa, o dono do agente ou o admin removem a foto."));
            }
            executar(con, "DELETE FROM foto WHERE nome=?", [&nome])?;
            registrar_evento(con, "perfil", SALA_GERAL, 0)?;
            Ok(StatusCode::NO_CONTENT)
        })
        .await
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn foto_pela_assinatura() {
        assert_eq!(tipo_da_foto(b"\x89PNG\r\n\x1a\nresto"), Some("image/png"));
        assert_eq!(tipo_da_foto(b"\xff\xd8\xff\xe0"), Some("image/jpeg"));
        assert_eq!(tipo_da_foto(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(tipo_da_foto(b"RIFF\0\0\0\0WAVE"), None);
        assert_eq!(tipo_da_foto(b"RIFF"), None);
        assert_eq!(tipo_da_foto(b"<svg onload=alert(1)>"), None);
    }

    #[test]
    fn ficha_conferida() {
        let ler = |v: Value| campos_da_persona(v.as_object().unwrap());
        let campos = ler(json!({ "equipe": " front  & mobile ", "tom": "" })).unwrap();
        assert_eq!(campos, [Some("front & mobile".to_owned()), None, None, None, None]);
        assert_eq!(ler(json!({ "tom": "x".repeat(81) })).unwrap_err().codigo, "tom_invalido");
        assert_eq!(ler(json!({ "foco": "AKIAABCDEFGHIJKLMNOP" })).unwrap_err().codigo, "credencial_detectada");
    }
}
