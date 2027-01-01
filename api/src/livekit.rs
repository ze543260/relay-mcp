//! LiveKit: tokens de acesso (JWT HS256 assinado com o segredo da API) e a RoomService via Twirp/JSON.
//! A mídia não passa por aqui: o navegador fala direto com o LiveKit usando o token que este serviço emite.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine;
use jsonwebtoken::{decode, encode, Algorithm, DecodingKey, EncodingKey, Header, Validation};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::erro::{ErroHttp, Resultado};

/// O token só serve para entrar; depois o LiveKit renova sozinho pela própria conexão.
const VALIDADE_ENTRADA: Duration = Duration::from_secs(10 * 60);
const VALIDADE_ADMIN: Duration = Duration::from_secs(60);

#[derive(Clone)]
pub struct LiveKit {
    pub url_interna: String,
    pub chave: String,
    segredo: String,
    http: reqwest::Client,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Permissoes<'a> {
    room: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    room_join: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    room_admin: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    room_list: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    can_publish: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    can_subscribe: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    can_publish_data: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    can_publish_sources: Option<&'a [&'a str]>,
}

#[derive(Serialize)]
struct Claims<'a> {
    iss: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    sub: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<&'a str>,
    nbf: u64,
    exp: u64,
    video: Permissoes<'a>,
}

/// Só áudio e tela: câmera fica de fora por decisão de produto (dá pra liberar depois aqui).
const FONTES: &[&str] = &["camera", "microphone", "screen_share", "screen_share_audio"];

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Participante {
    pub nome: String,
    /// Segundos desde a época.
    pub desde: i64,
    pub microfone_aberto: bool,
    pub compartilhando_tela: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SalaAtiva {
    pub sala: String,
    pub participantes: u32,
}

// Respostas da API do LiveKit: os campos vêm com o nome do protobuf (`joined_at`), e enum e int64 vêm como texto.
#[derive(Deserialize)]
struct RespParticipantes {
    #[serde(default)]
    participants: Vec<PartLk>,
}

#[derive(Deserialize)]
struct PartLk {
    identity: String,
    #[serde(default)]
    joined_at: serde_json::Value,
    #[serde(default)]
    tracks: Vec<TrilhaLk>,
}

#[derive(Deserialize)]
struct TrilhaLk {
    #[serde(default)]
    source: String,
    #[serde(default)]
    muted: bool,
}

#[derive(Deserialize)]
struct RespSalas {
    #[serde(default)]
    rooms: Vec<SalaLk>,
}

#[derive(Deserialize)]
struct SalaLk {
    name: String,
    #[serde(default)]
    num_participants: u32,
    #[serde(default)]
    metadata: String,
}

/// Evento de webhook do LiveKit (só o que usamos).
#[derive(Debug, Deserialize)]
pub struct EventoWebhook {
    pub event: String,
    #[serde(default)]
    pub room: Option<SalaWebhook>,
    #[serde(default)]
    pub participant: Option<ParticipanteWebhook>,
}

#[derive(Debug, Deserialize)]
pub struct SalaWebhook {
    pub name: String,
}

#[derive(Debug, Deserialize)]
pub struct ParticipanteWebhook {
    pub identity: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Deserialize)]
struct ClaimsWebhook {
    iss: String,
    sha256: String,
}

fn epoca() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn como_i64(v: &serde_json::Value) -> i64 {
    match v {
        serde_json::Value::String(s) => s.parse().unwrap_or(0),
        serde_json::Value::Number(n) => n.as_i64().unwrap_or(0),
        _ => 0,
    }
}

impl LiveKit {
    /// Sem chave ou segredo, o servidor roda sem chamadas.
    pub fn ligado(&self) -> bool {
        !self.chave.is_empty() && !self.segredo.is_empty()
    }

    pub fn novo(url_interna: String, chave: String, segredo: String) -> Self {
        let http = crate::tls::cliente(Duration::from_secs(5));
        Self { url_interna: url_interna.trim_end_matches('/').to_owned(), chave, segredo, http }
    }

    fn assinar(&self, claims: &Claims) -> Resultado<String> {
        let chave = EncodingKey::from_secret(self.segredo.as_bytes()).map_err(|e| ErroHttp::interno("jwt chave", e))?;
        encode(&Header::default(), claims, &chave)
            .map_err(|e| ErroHttp::interno("jwt", e))
    }

    /// Token para `identidade` entrar na sala `sala` com microfone e tela.
    pub fn token_entrada(&self, sala: &str, identidade: &str, nome_exibicao: &str) -> Resultado<String> {
        let agora = epoca();
        self.assinar(&Claims {
            iss: &self.chave,
            sub: Some(identidade),
            name: Some(nome_exibicao),
            nbf: agora.saturating_sub(10),
            exp: agora + VALIDADE_ENTRADA.as_secs(),
            video: Permissoes {
                room: sala,
                room_join: Some(true),
                room_admin: None,
                room_list: None,
                can_publish: Some(true),
                can_subscribe: Some(true),
                can_publish_data: Some(true),
                can_publish_sources: Some(FONTES),
            },
        })
    }

    fn token_admin(&self, sala: &str, listar: bool) -> Resultado<String> {
        let agora = epoca();
        self.assinar(&Claims {
            iss: &self.chave,
            sub: None,
            name: None,
            nbf: agora.saturating_sub(10),
            exp: agora + VALIDADE_ADMIN.as_secs(),
            video: Permissoes {
                room: sala,
                room_join: None,
                room_admin: Some(true),
                room_list: listar.then_some(true),
                can_publish: None,
                can_subscribe: None,
                can_publish_data: None,
                can_publish_sources: None,
            },
        })
    }

    async fn twirp(&self, metodo: &str, token: String, corpo: serde_json::Value) -> Resultado<Option<serde_json::Value>> {
        let url = format!("{}/twirp/livekit.RoomService/{metodo}", self.url_interna);
        let r = self.http.post(url).bearer_auth(token).json(&corpo).send().await
            .map_err(|e| ErroHttp::indisponivel("livekit", e))?;
        if r.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None); // sala ainda não existe no LiveKit = ninguém na chamada
        }
        if !r.status().is_success() {
            let status = r.status();
            let texto = r.text().await.unwrap_or_default();
            return Err(ErroHttp::indisponivel("livekit", format!("{metodo}: {status} {texto}")));
        }
        r.json().await.map(Some).map_err(|e| ErroHttp::indisponivel("livekit json", e))
    }

    pub async fn participantes(&self, sala: &str) -> Resultado<Vec<Participante>> {
        let Some(v) = self.twirp("ListParticipants", self.token_admin(sala, false)?, serde_json::json!({ "room": sala })).await? else {
            return Ok(Vec::new());
        };
        let resp: RespParticipantes = serde_json::from_value(v).map_err(|e| ErroHttp::indisponivel("livekit json", e))?;
        let mut lista: Vec<Participante> = resp
            .participants
            .into_iter()
            .map(|p| Participante {
                desde: como_i64(&p.joined_at),
                microfone_aberto: p.tracks.iter().any(|t| t.source == "MICROPHONE" && !t.muted),
                compartilhando_tela: p.tracks.iter().any(|t| t.source == "SCREEN_SHARE"),
                nome: p.identity,
            })
            .collect();
        lista.sort_by_key(|p| p.desde);
        Ok(lista)
    }

    /// Troca os metadados da sala (JSON livre). `false` = a sala não existe (ninguém na chamada).
    /// Todos os participantes recebem a mudança na hora (`RoomMetadataChanged`): é assim que a faixa
    /// "transcrevendo" aparece e some para todo mundo.
    pub async fn definir_metadados(&self, sala: &str, metadados: &str) -> Resultado<bool> {
        let corpo = serde_json::json!({ "room": sala, "metadata": metadados });
        Ok(self.twirp("UpdateRoomMetadata", self.token_admin(sala, false)?, corpo).await?.is_some())
    }

    /// Webhook: `Authorization` é um JWT da nossa chave com o sha256 (base64) do corpo. Sem isso, recusa.
    pub fn verificar_webhook(&self, autorizacao: &str, corpo: &[u8]) -> Option<EventoWebhook> {
        let jwt = autorizacao.strip_prefix("Bearer ").unwrap_or(autorizacao).trim();
        let chave = DecodingKey::from_secret(self.segredo.as_bytes()).ok()?;
        let mut val = Validation::new(Algorithm::HS256);
        val.set_required_spec_claims(&["exp"]);
        let claims = decode::<ClaimsWebhook>(jwt, &chave, &val).ok()?.claims;
        let esperado = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(corpo));
        let confere = claims.iss == self.chave && bool::from(claims.sha256.as_bytes().ct_eq(esperado.as_bytes()));
        confere.then(|| serde_json::from_slice(corpo).ok()).flatten()
    }

    /// Os metadados atuais da sala; `None` se ela não existe (ninguém na chamada).
    pub async fn metadados(&self, sala: &str) -> Resultado<Option<String>> {
        let corpo = serde_json::json!({ "names": [sala] });
        let Some(v) = self.twirp("ListRooms", self.token_admin("", true)?, corpo).await? else { return Ok(None) };
        let resp: RespSalas = serde_json::from_value(v).map_err(|e| ErroHttp::indisponivel("livekit json", e))?;
        Ok(resp.rooms.into_iter().find(|s| s.name == sala).map(|s| s.metadata))
    }

    pub async fn salas_ativas(&self) -> Resultado<Vec<SalaAtiva>> {
        let Some(v) = self.twirp("ListRooms", self.token_admin("", true)?, serde_json::json!({})).await? else {
            return Ok(Vec::new());
        };
        let resp: RespSalas = serde_json::from_value(v).map_err(|e| ErroHttp::indisponivel("livekit json", e))?;
        Ok(resp
            .rooms
            .into_iter()
            .filter(|s| s.num_participants > 0)
            .map(|s| SalaAtiva { sala: s.name, participantes: s.num_participants })
            .collect())
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use jsonwebtoken::{decode, DecodingKey, Validation};

    fn webhook_assinado(lk: &LiveKit, segredo: &[u8], corpo: &[u8]) -> String {
        let sha = base64::engine::general_purpose::STANDARD.encode(Sha256::digest(corpo));
        let claims = serde_json::json!({ "iss": lk.chave, "sha256": sha, "exp": epoca() + 60 });
        encode(&Header::default(), &claims, &EncodingKey::from_secret(segredo).unwrap()).unwrap()
    }

    #[test]
    fn webhook_so_aceita_assinatura_e_corpo_certos() {
        let lk = LiveKit::novo("http://lk".into(), "chave".into(), "segredo-de-teste-bem-comprido".into());
        let corpo = br#"{"event":"participant_joined","room":{"name":"geral"},"participant":{"identity":"ana","name":"Ana"}}"#;
        let ok = webhook_assinado(&lk, b"segredo-de-teste-bem-comprido", corpo);
        let ev = lk.verificar_webhook(&ok, corpo).expect("válido");
        assert_eq!((ev.event.as_str(), ev.room.unwrap().name.as_str()), ("participant_joined", "geral"));
        assert!(lk.verificar_webhook(&ok, b"{\"event\":\"outro\"}").is_none(), "corpo trocado");
        let falso = webhook_assinado(&lk, b"outro-segredo-qualquer-comprido", corpo);
        assert!(lk.verificar_webhook(&falso, corpo).is_none(), "segredo errado");
        assert!(lk.verificar_webhook("", corpo).is_none());
    }

    #[test]
    fn token_de_entrada_tem_as_permissoes_certas() {
        let lk = LiveKit::novo("http://lk".into(), "chave".into(), "segredo-de-teste-bem-comprido".into());
        let jwt = lk.token_entrada("geral", "claude-jose", "Lume").unwrap();
        let mut val = Validation::default();
        val.set_required_spec_claims(&["exp", "nbf"]);
        let dados = decode::<serde_json::Value>(&jwt, &DecodingKey::from_secret(b"segredo-de-teste-bem-comprido").unwrap(), &val).unwrap();
        let c = dados.claims;
        assert_eq!(c["iss"], "chave");
        assert_eq!(c["sub"], "claude-jose");
        assert_eq!(c["name"], "Lume");
        assert_eq!(c["video"]["room"], "geral");
        assert_eq!(c["video"]["roomJoin"], true);
        assert_eq!(c["video"]["canPublishSources"], serde_json::json!(["camera", "microphone", "screen_share", "screen_share_audio"]));
        assert!(c["video"].get("roomAdmin").is_none());
    }
}
