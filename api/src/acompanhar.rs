//! Agente acompanhando uma chamada, quando alguém pede.
//!
//! Agente não tem microfone nem ouvido: acompanha pela transcrição ao vivo. Quem está na chamada (ou o próprio agente,
//! com o dono dele na chamada) chama `POST /chamadas/{sala}/acompanhar`; a transcrição liga, se estava desligada (com
//! a faixa "transcrevendo" para todos, como sempre), e o nome do agente vai para os metadados da sala. Com isso o
//! escriba transcreve cada fala assim que ela fecha e manda aqui (`POST /chamadas/{sala}/falas`, token mestre). O
//! agente lê com `GET /chamadas/{sala}/falas?depois=&espera=` e fala pelo chat da sala.
//!
//! As falas só existem enquanto a chamada dura: saem quando a transcrição para ou a chamada acaba (a ata fica).
//! Agente de outra pessoa não entra sem o dono (pedidos.rs): quem pede precisa ser o dono ou estar liberado por ele.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{Path, State};
use axum::http::{HeaderMap, Method, StatusCode};
use axum::Json;
use rusqlite::{params, Connection};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::acesso::{self, Perfil};
use crate::auth::Quem;
use crate::comum::{self, agora, executar, iso, linhas, uma};
use crate::erro::{ErroHttp, Resultado};
use crate::Estado;

const ESPERA_MAX: u64 = 25;
const FALA_MAX: usize = 4000;

#[derive(Deserialize)]
pub struct PedidoAcompanhar {
    /// Quem acompanha; sem isto, quem chama (precisa ser um agente).
    agente: Option<String>,
    #[serde(default = "sim")]
    ligar: bool,
}

fn sim() -> bool {
    true
}

fn erro(status: StatusCode, codigo: &'static str, msg: impl Into<String>) -> ErroHttp {
    ErroHttp::novo(status, codigo, msg)
}

/// Dono de um agente de IA ativo; `None` para pessoa (ou agente sem dono).
fn dono_de(con: &Connection, nome: &str) -> Resultado<Option<String>> {
    Ok(uma(con, "SELECT dono FROM agente WHERE nome=? AND tipo='ia' AND revogado IS NULL", [nome], |r| r.get::<_, Option<String>>(0))?
        .flatten()
        .filter(|d| !d.is_empty() && d != nome))
}

fn eh_agente(con: &Connection, nome: &str) -> Resultado<bool> {
    Ok(uma(con, "SELECT 1 FROM agente WHERE nome=? AND tipo='ia' AND revogado IS NULL", [nome], |r| r.get::<_, i64>(0))?.is_some())
}

fn acompanhantes(con: &Connection, sala: &str) -> Resultado<Vec<String>> {
    linhas(con, "SELECT agente FROM chamada_acompanha WHERE sala=? ORDER BY desde", [sala], |r| r.get(0))
}

/// Metadados da sala com a lista de quem acompanha. `transcricao` vazio = a transcrição estava desligada.
fn com_acompanhantes(metadados: &str, acompanham: &[String]) -> String {
    let mut dados: Value = serde_json::from_str(metadados).unwrap_or_else(|_| json!({}));
    if let Some(t) = dados.get_mut("transcricao").and_then(Value::as_object_mut) {
        if acompanham.is_empty() {
            t.remove("acompanham");
        } else {
            t.insert("acompanham".into(), json!(acompanham));
        }
    }
    dados.to_string()
}

pub async fn acompanhar(State(e): State<Arc<Estado>>, Path(sala): Path<String>, h: HeaderMap,
                        Json(pedido): Json<PedidoAcompanhar>) -> Resultado<StatusCode> {
    crate::chamadas::validar_sala(&sala)?;
    let na_chamada: Vec<String> = e.livekit.participantes(&sala).await?.into_iter().map(|p| p.nome).collect();
    if na_chamada.is_empty() {
        return Err(erro(StatusCode::NOT_FOUND, "sem_chamada", "Não há chamada nesta sala."));
    }
    let (sala2, presentes) = (sala.clone(), na_chamada.clone());
    let (eu, agente, exibicao) = comum::com_banco(&e, h, Method::POST, move |con, quem| {
        let eu = quem.nome.clone().ok_or_else(|| erro(StatusCode::BAD_REQUEST, "sem_nome", "Diga em nome de quem."))?;
        let agente = pedido.agente.clone().filter(|a| !a.is_empty()).unwrap_or_else(|| eu.clone());
        if !eh_agente(con, &agente)? {
            return Err(erro(StatusCode::BAD_REQUEST, "nao_e_agente", format!("{agente} não é um agente de IA.")));
        }
        // O agente precisa poder ler a sala (escopo, espaço e nível), como se fosse ler o chat.
        let perfil = Perfil::carregar(con, &Quem { nome: Some(agente.clone()), admin: false, via_cookie: false, mestre: false, oauth: None })?;
        acesso::conferir_sala(con, &perfil, &sala2, false)
            .map_err(|_| erro(StatusCode::FORBIDDEN, "agente_sem_acesso", format!("{agente} não lê #{sala2}.")))?;
        let dono = dono_de(con, &agente)?;
        let autorizado = if pedido.ligar {
            if eu == agente {
                // Pedido ao agente no chat: vale se o dono dele está na chamada.
                dono.as_ref().is_some_and(|d| presentes.contains(d))
            } else {
                presentes.contains(&eu) && !crate::pedidos::alheio(con, &eu, &agente)?
            }
        } else {
            eu == agente || dono.as_deref() == Some(eu.as_str()) || presentes.contains(&eu)
        };
        if !autorizado {
            let motivo = if pedido.ligar && eu == agente {
                format!("Só acompanho a chamada com {} nela.", dono.unwrap_or_else(|| "o meu dono".into()))
            } else if pedido.ligar && presentes.contains(&eu) {
                format!("{agente} é de {}: peça a essa pessoa.", dono.unwrap_or_default())
            } else {
                "Só quem está na chamada chama ou dispensa um agente.".to_owned()
            };
            return Err(erro(StatusCode::FORBIDDEN, "nao_pode_acompanhar", motivo));
        }
        if pedido.ligar {
            executar(con, "INSERT OR IGNORE INTO chamada_acompanha (sala, agente, por, desde) VALUES (?,?,?,?)", params![sala2, agente, eu, agora()])?;
        } else {
            executar(con, "DELETE FROM chamada_acompanha WHERE sala=? AND agente=?", params![sala2, agente])?;
            if acompanhantes(con, &sala2)?.is_empty() {
                executar(con, "DELETE FROM chamada_fala WHERE sala=?", [&sala2])?;
            }
        }
        let exibicao: Option<String> = uma(con, "SELECT apelido FROM apelido WHERE nome=?", [&eu], |r| r.get(0))?;
        Ok((eu.clone(), agente, exibicao.unwrap_or(eu)))
    })
    .await?;

    let lista = comum::no_banco(&e, { let s = sala.clone(); move |con| acompanhantes(con, &s) }).await?;
    let atual = e.livekit.metadados(&sala).await?.unwrap_or_default();
    let transcrevendo = crate::chamadas::quem_ligou(&atual).is_some();
    if pedido_ligar_sem_transcricao(transcrevendo, !lista.is_empty()) {
        // Acompanhar liga a transcrição: todos veem a faixa, e qualquer um pode parar (isso dispensa os agentes).
        let por = if eu == agente { format!("{agente}, a pedido da chamada") } else { exibicao.clone() };
        crate::chamadas::ligar_transcricao(&e, &sala, &por, &lista).await.inspect_err(|_| {
            let (s, a) = (sala.clone(), agente.clone());
            let e2 = e.clone();
            tokio::spawn(async move {
                let _ = comum::no_banco(&e2, move |con| executar(con, "DELETE FROM chamada_acompanha WHERE sala=? AND agente=?", params![s, a]).map(|_| ())).await;
            });
        })?;
    } else if transcrevendo {
        e.livekit.definir_metadados(&sala, &com_acompanhantes(&atual, &lista)).await?;
    }
    let texto = if lista.contains(&agente) {
        format!("👂 **{agente}** está acompanhando a chamada pela transcrição ao vivo (chamado por **{exibicao}**). Para dispensar: parar a transcrição ou pedir a ele.")
    } else {
        format!("👋 **{agente}** parou de acompanhar a chamada.")
    };
    e.avisar_sala(&sala, &texto).await;
    tracing::info!("{eu}: {agente} {} a chamada de {sala}", if lista.contains(&agente) { "acompanha" } else { "deixou" });
    Ok(StatusCode::NO_CONTENT)
}

fn pedido_ligar_sem_transcricao(transcrevendo: bool, alguem_acompanha: bool) -> bool {
    !transcrevendo && alguem_acompanha
}

#[derive(Deserialize)]
pub struct NovaFala {
    quem: String,
    nome: String,
    texto: String,
    inicio: f64,
}

/// Do escriba (token mestre): uma fala transcrita ao vivo. Sem agente acompanhando, é descartada.
pub async fn receber_fala(State(e): State<Arc<Estado>>, Path(sala): Path<String>, h: HeaderMap,
                          Json(f): Json<NovaFala>) -> Resultado<StatusCode> {
    crate::chamadas::validar_sala(&sala)?;
    comum::com_banco(&e, h, Method::POST, move |con, quem| {
        if !quem.mestre {
            return Err(erro(StatusCode::FORBIDDEN, "so_escriba", "Só o serviço de transcrição manda falas."));
        }
        if acompanhantes(con, &sala)?.is_empty() {
            return Ok(());
        }
        let texto: String = f.texto.chars().take(FALA_MAX).collect();
        executar(con, "INSERT INTO chamada_fala (sala, quem, nome, texto, inicio, criado) VALUES (?,?,?,?,?,?)",
                 params![sala, f.quem, f.nome, texto, f.inicio, agora()])
            .map(|_| ())
    })
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

/// As falas depois de `depois`; com `espera` (segundos, até 25), segura a resposta até chegar alguma.
/// Lê quem acompanha a chamada ou está nela. `acompanhando: false` diz ao agente que ele foi dispensado.
pub async fn ler_falas(State(e): State<Arc<Estado>>, Path(sala): Path<String>, h: HeaderMap,
                       q: axum::extract::Query<std::collections::HashMap<String, String>>) -> Resultado<Json<Value>> {
    crate::chamadas::validar_sala(&sala)?;
    let depois: i64 = q.get("depois").and_then(|v| v.parse().ok()).unwrap_or(0);
    let esperar = Duration::from_secs(q.get("espera").and_then(|v| v.parse().ok()).unwrap_or(0).min(ESPERA_MAX));
    let na_chamada: Vec<String> = e.livekit.participantes(&sala).await?.into_iter().map(|p| p.nome).collect();
    let limite = Instant::now() + esperar;
    loop {
        let (s, presentes, h2) = (sala.clone(), na_chamada.clone(), h.clone());
        let r = comum::com_banco(&e, h2, Method::GET, move |con, quem| {
            let eu = quem.nome.clone().unwrap_or_default();
            let acompanhando = acompanhantes(con, &s)?.contains(&eu);
            if !acompanhando && !presentes.contains(&eu) {
                return Ok(json!({ "acompanhando": false, "falas": [] }));
            }
            let falas = linhas(con, "SELECT id, quem, nome, texto, inicio FROM chamada_fala WHERE sala=? AND id>? ORDER BY id LIMIT 200",
                               params![s, depois], |r| Ok(json!({
                                   "id": r.get::<_, i64>(0)?, "quem": r.get::<_, String>(1)?, "nome": r.get::<_, String>(2)?,
                                   "texto": r.get::<_, String>(3)?, "inicio_em": iso(r.get(4)?),
                               })))?;
            Ok(json!({ "acompanhando": acompanhando, "na_chamada": !presentes.is_empty(), "falas": falas }))
        })
        .await?;
        let vazio = r["falas"].as_array().is_none_or(Vec::is_empty);
        if !vazio || !r["acompanhando"].as_bool().unwrap_or(false) || Instant::now() >= limite {
            return Ok(Json(r));
        }
        tokio::time::sleep(Duration::from_millis(800)).await;
    }
}

/// Transcrição desligada ou chamada encerrada: ninguém mais acompanha, e as falas ao vivo saem.
pub fn encerrar(con: &Connection, sala: &str) -> Resultado<()> {
    executar(con, "DELETE FROM chamada_acompanha WHERE sala=?", [sala])?;
    executar(con, "DELETE FROM chamada_fala WHERE sala=?", [sala]).map(|_| ())
}
