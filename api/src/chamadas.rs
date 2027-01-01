//! Rotas de chamada de áudio e compartilhamento de tela.
//!
//! - `GET  /chamadas`                → salas com gente em chamada agora
//! - `GET  /chamadas/{sala}`         → quem está na chamada da sala
//! - `POST /chamadas/{sala}/entrar`  → token do LiveKit para entrar
//! - `POST /chamadas/{sala}/transcricao` → liga/desliga a transcrição (`{"ligar": bool}`), só quem está na chamada
//! - `POST /chamadas/{sala}/acompanhar` → agente passa a acompanhar (ou deixa) pela transcrição ao vivo (acompanhar.rs)
//! - `GET|POST /chamadas/{sala}/falas` → falas ao vivo: o agente lê, o escriba manda
//! - `POST /chamadas/webhook`        → eventos do LiveKit (assinados): avisa a sala quando a chamada começa e acaba

use std::sync::Arc;
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::Json;
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use crate::acesso::{self, Perfil};
use crate::auth::{self, Quem};
use crate::comum;
use crate::erro::{ErroHttp, Resultado};
use crate::livekit::{Participante, SalaAtiva};
use crate::Estado;

#[derive(Serialize)]
pub struct Chamada {
    sala: String,
    ativa: bool,
    participantes: Vec<Participante>,
    /// Para onde o áudio vai se alguém ligar a transcrição; ausente se ele não sai do servidor.
    #[serde(skip_serializing_if = "Option::is_none")]
    transcricao_externa: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct PedidoEntrar {
    /// Só para o token mestre direto (clientes antigos/scripts): em nome de quem entra.
    de: Option<String>,
}

#[derive(Serialize)]
pub struct Entrada {
    /// URL do LiveKit. Relativa (ex.: `/lk`) = mesmo host do relay, por WebSocket.
    url: String,
    token: String,
    sala: String,
    identidade: String,
    nome_exibicao: String,
}

pub fn validar_sala(sala: &str) -> Resultado<()> {
    if auth::sala_valida(sala) {
        Ok(())
    } else {
        Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "sala_invalida", "Sala deve ter 1–64 caracteres: letras, números, . - _"))
    }
}

/// Autentica e, se `declarado` vier, resolve o nome e o apelido (para exibir na chamada). Tudo num só acesso ao banco.
/// `canal`: a sala do pedido e se ele escreve nela; sem acesso ao canal, 404 como nas mensagens.
async fn quem_e_apelido(estado: &Estado, headers: HeaderMap, metodo: Method, declarado: Option<String>, canal: (String, bool))
    -> Resultado<(Quem, Option<(String, Option<String>)>)> {
    let db = estado.db.clone();
    let mestre = estado.token_mestre.clone();
    tokio::task::spawn_blocking(move || {
        let con = auth::abrir(&db).map_err(|e| ErroHttp::interno("sqlite abrir", e))?;
        let quem = auth::identificar(&con, &headers, &metodo, &mestre)?;
        acesso::conferir_sala(&con, &Perfil::carregar(&con, &quem)?, &canal.0, canal.1)?;
        let Some(declarado) = declarado else { return Ok((quem, None)) };
        let nome = quem.nome_efetivo(Some(&declarado).filter(|s| !s.is_empty()).map(String::as_str))?;
        let apelido: Option<String> = con
            .query_row("SELECT apelido FROM apelido WHERE nome=?", [&nome], |r| r.get(0))
            .optional()
            .map_err(|e| ErroHttp::interno("sqlite apelido", e))?;
        Ok((quem, Some((nome, apelido))))
    })
    .await
    .map_err(|e| ErroHttp::interno("spawn_blocking", e))?
}

pub async fn listar(State(estado): State<Arc<Estado>>, headers: HeaderMap) -> Resultado<Json<Vec<SalaAtiva>>> {
    let perfil = comum::com_banco(&estado, headers.clone(), Method::GET, |con, quem| Perfil::carregar(con, &quem)).await?;
    let mut ativas = estado.livekit.salas_ativas().await?;
    comum::com_banco(&estado, headers, Method::GET, move |con, _| {
        ativas.retain(|s| acesso::conferir_sala(con, &perfil, &s.sala, false).is_ok());
        Ok(Json(ativas))
    })
    .await
}

pub async fn ver(State(estado): State<Arc<Estado>>, Path(sala): Path<String>, headers: HeaderMap) -> Resultado<Json<Chamada>> {
    validar_sala(&sala)?;
    quem_e_apelido(&estado, headers, Method::GET, None, (sala.clone(), false)).await?;
    let participantes = estado.livekit.participantes(&sala).await?;
    let transcricao_externa = estado.transcricao_externa.clone();
    Ok(Json(Chamada { ativa: !participantes.is_empty(), participantes, transcricao_externa, sala }))
}

pub async fn entrar(State(estado): State<Arc<Estado>>, Path(sala): Path<String>, headers: HeaderMap,
                    corpo: Option<Json<PedidoEntrar>>) -> Resultado<Json<Entrada>> {
    validar_sala(&sala)?;
    let pedido = corpo.map(|Json(p)| p).unwrap_or_default();
    let (_, nomes) = quem_e_apelido(&estado, headers, Method::POST, Some(pedido.de.unwrap_or_default()), (sala.clone(), true)).await?;
    let (nome, apelido) = nomes.expect("pedido com nome");
    let exibicao = apelido.unwrap_or_else(|| nome.clone());
    let token = estado.livekit.token_entrada(&sala, &nome, &exibicao)?;

    Ok(Json(Entrada { url: estado.livekit_publica.clone(), token, sala, identidade: nome, nome_exibicao: exibicao }))
}

#[derive(Deserialize)]
pub struct PedidoTranscricao {
    ligar: bool,
    /// Só para o token mestre direto, como em `entrar`.
    de: Option<String>,
}

fn epoca() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Quem ligou a transcrição, pelos metadados; `None` com ela desligada.
pub fn quem_ligou(metadados: &str) -> Option<String> {
    let dados: serde_json::Value = serde_json::from_str(metadados).ok()?;
    let t = dados.get("transcricao")?.as_object().filter(|t| !t.is_empty())?;
    Some(t.get("por").and_then(serde_json::Value::as_str).unwrap_or_default().to_owned())
}

/// Liga a transcrição em nome de `por` (metadados, escriba e aviso), já com quem acompanha. Usado por `acompanhar`.
pub async fn ligar_transcricao(estado: &Arc<Estado>, sala: &str, por: &str, acompanham: &[String]) -> Resultado<()> {
    let externa = estado.transcricao_externa.as_deref();
    let mut metadados: serde_json::Value = serde_json::from_str(&metadados_transcricao(por, externa)).unwrap_or_default();
    metadados["transcricao"]["acompanham"] = serde_json::json!(acompanham);
    if !estado.livekit.definir_metadados(sala, &metadados.to_string()).await? {
        return Err(ErroHttp::novo(StatusCode::NOT_FOUND, "sem_chamada", "Não há chamada nesta sala."));
    }
    if let Err(e) = estado.chamar_escriba(sala).await {
        tracing::warn!("transcrição em {sala}: {e}");
        let _ = estado.livekit.definir_metadados(sala, "{}").await;
        return Err(ErroHttp::novo(StatusCode::SERVICE_UNAVAILABLE, "transcricao_indisponivel",
                                  "O serviço de transcrição não respondeu. Nada foi gravado."));
    }
    estado.avisar_sala(sala, &aviso_de_transcricao(por, externa)).await;
    Ok(())
}

/// Metadados da sala com a transcrição ligada: o web mostra a faixa "transcrevendo" para todos e o escriba
/// só grava enquanto isto estiver lá.
fn metadados_transcricao(por: &str, externa: Option<&str>) -> String {
    let mut transcricao = serde_json::json!({ "por": por, "desde": epoca() });
    if let Some(onde) = externa {
        transcricao["externa"] = onde.into();
    }
    serde_json::json!({ "transcricao": transcricao }).to_string()
}

fn aviso_de_transcricao(por: &str, externa: Option<&str>) -> String {
    let onde = externa.map(|onde| format!(" O áudio é processado no {onde} e apagado depois.")).unwrap_or_default();
    format!("🔴 **{por}** ligou a transcrição da chamada. Todos na chamada veem o aviso e qualquer um pode parar; a ata sai aqui no fim.{onde}")
}

/// Liga ou desliga a transcrição. Só quem está na chamada pode (qualquer um deles pode parar).
/// Ligar: metadados primeiro (a faixa aparece antes de qualquer gravação), depois o escriba entra.
/// Se o escriba não responder, os metadados voltam e ninguém fica achando que está sendo transcrito.
pub async fn transcricao(State(estado): State<Arc<Estado>>, Path(sala): Path<String>, headers: HeaderMap,
                         Json(pedido): Json<PedidoTranscricao>) -> Resultado<StatusCode> {
    validar_sala(&sala)?;
    let (_, nomes) = quem_e_apelido(&estado, headers, Method::POST, Some(pedido.de.unwrap_or_default()), (sala.clone(), true)).await?;
    let (nome, apelido) = nomes.expect("pedido com nome");
    let exibicao = apelido.unwrap_or_else(|| nome.clone());
    let participantes = estado.livekit.participantes(&sala).await?;
    if !participantes.iter().any(|p| p.nome == nome) {
        return Err(ErroHttp::novo(StatusCode::FORBIDDEN, "fora_da_chamada", "Só quem está na chamada liga ou para a transcrição."));
    }
    let externa = estado.transcricao_externa.as_deref();
    let metadados = if pedido.ligar { metadados_transcricao(&exibicao, externa) } else { "{}".to_owned() };
    if !estado.livekit.definir_metadados(&sala, &metadados).await? {
        return Err(ErroHttp::novo(StatusCode::NOT_FOUND, "sem_chamada", "Não há chamada nesta sala."));
    }
    if pedido.ligar && let Err(e) = estado.chamar_escriba(&sala).await {
        tracing::warn!("transcrição em {sala}: {e}");
        let _ = estado.livekit.definir_metadados(&sala, "{}").await;
        return Err(ErroHttp::novo(StatusCode::SERVICE_UNAVAILABLE, "transcricao_indisponivel",
                                  "O serviço de transcrição não respondeu. Nada foi gravado."));
    }
    if !pedido.ligar {
        let s = sala.clone();
        comum::no_banco(&estado, move |con| crate::acompanhar::encerrar(con, &s)).await?;
    }
    let texto = if pedido.ligar {
        aviso_de_transcricao(&exibicao, externa)
    } else {
        format!("⏹️ **{exibicao}** parou a transcrição. A ata sai aqui quando terminar de processar.")
    };
    estado.avisar_sala(&sala, &texto).await;
    Ok(StatusCode::NO_CONTENT)
}

/// Chamada em andamento, do ponto de vista dos avisos na sala.
pub struct EmCurso {
    inicio: Instant,
    anunciada: bool,
}

fn duracao(inicio: Instant) -> String {
    let min = inicio.elapsed().as_secs() / 60;
    match min {
        0 => "menos de 1 min".to_owned(),
        m if m < 60 => format!("{m} min"),
        m => format!("{}h{:02}", m / 60, m % 60),
    }
}

/// O LiveKit avisa quando alguém entra de fato (pedir token não é entrar) e quando a sala esvazia.
pub async fn webhook(State(estado): State<Arc<Estado>>, headers: HeaderMap, corpo: Bytes) -> Resultado<StatusCode> {
    let auth = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).unwrap_or("");
    let Some(ev) = estado.livekit.verificar_webhook(auth, &corpo) else {
        return Err(ErroHttp::novo(StatusCode::UNAUTHORIZED, "webhook_invalido", "Assinatura do webhook inválida."));
    };
    let Some(sala) = ev.room.as_ref().map(|r| r.name.clone()).filter(|s| auth::sala_valida(s)) else {
        return Ok(StatusCode::NO_CONTENT);
    };
    let aviso = {
        let mut em_curso = estado.chamadas.lock().unwrap_or_else(|e| e.into_inner());
        match ev.event.as_str() {
            "room_started" => {
                em_curso.insert(sala.clone(), EmCurso { inicio: Instant::now(), anunciada: false });
                None
            }
            "participant_joined" => {
                let c = em_curso.entry(sala.clone()).or_insert_with(|| EmCurso { inicio: Instant::now(), anunciada: false });
                let p = ev.participant.as_ref();
                let nome = p.map(|p| if p.name.is_empty() { &p.identity } else { &p.name }).cloned().unwrap_or_default();
                (!std::mem::replace(&mut c.anunciada, true))
                    .then(|| format!("📞 **{nome}** começou uma chamada. Entre pelo 📞 no topo da sala."))
            }
            "room_finished" => {
                let (s, e2) = (sala.clone(), estado.clone());
                tokio::spawn(async move {
                    let _ = comum::no_banco(&e2, move |con| crate::acompanhar::encerrar(con, &s)).await;
                });
                em_curso
                .remove(&sala)
                .filter(|c| c.anunciada)
                .map(|c| format!("📞 Chamada encerrada ({}).", duracao(c.inicio)))
            }
            _ => None,
        }
    };
    if let Some(texto) = aviso {
        tracing::info!("chamada em {sala}: {}", ev.event);
        estado.avisar_sala(&sala, &texto).await;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn avisa_quando_o_audio_sai_do_servidor() {
        let transcricao = |externa| serde_json::from_str::<serde_json::Value>(&metadados_transcricao("José", externa)).unwrap()["transcricao"].clone();
        assert_eq!((&transcricao(None)["por"], transcricao(None).get("externa")), (&"José".into(), None));
        assert_eq!(transcricao(Some("Google Colab"))["externa"], "Google Colab");
        assert!(aviso_de_transcricao("José", None).ends_with("a ata sai aqui no fim."));
        assert!(aviso_de_transcricao("José", Some("Google Colab")).ends_with("O áudio é processado no Google Colab e apagado depois."));
    }
}
