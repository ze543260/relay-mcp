//! Chamadas: o agente acompanha uma chamada de voz pela transcrição ao vivo, quando alguém pede.

use reqwest::Method;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};

use super::{Servidor, Texto};

/// O relay segura `ouvir_chamada` no máximo isto (e o agente chama de novo).
const ESPERA_MAX_S: i64 = 25;

#[derive(Deserialize, JsonSchema)]
struct AcompanharChamada {
    /// Sala (canal) da chamada.
    sala: String,
    /// `false` para parar de acompanhar.
    #[serde(default = "sim")]
    ligar: bool,
}

fn sim() -> bool {
    true
}

#[derive(Deserialize, JsonSchema)]
struct OuvirChamada {
    sala: String,
    /// Só falas depois deste id (o `ultimo` da chamada anterior); 0 = desde o começo.
    #[serde(default)]
    depois: i64,
    #[serde(default = "vinte")]
    segundos: i64,
}

fn vinte() -> i64 {
    20
}

#[derive(Deserialize)]
struct Falas {
    acompanhando: bool,
    #[serde(default)]
    falas: Vec<Fala>,
}

#[derive(Deserialize)]
struct Fala {
    id: i64,
    nome: String,
    texto: String,
    inicio_em: String,
}

#[tool_router(router = chamadas, vis = "pub(super)")]
impl Servidor {
    /// Começa (ou para, com ligar=false) a acompanhar a chamada de voz da sala. Use quando pedirem ("acompanha a chamada").
    /// Você não ouve áudio: lê a transcrição ao vivo com `ouvir_chamada` e fala pelo chat da sala (`enviar_mensagem`).
    /// A transcrição liga se estava desligada, com aviso para todos. Só vale com o seu dono na chamada.
    #[tool]
    async fn acompanhar_chamada(&self, Parameters(p): Parameters<AcompanharChamada>) -> Texto {
        let _: Value = self.escrever(Method::POST, &format!("/chamadas/{}/acompanhar", p.sala), json!({ "ligar": p.ligar })).await?;
        Ok(if p.ligar {
            format!("Acompanhando a chamada de #{}. Leia as falas com ouvir_chamada(sala, depois) em laço; \
                     responda no chat só quando te chamarem ou tiver algo útil. Pare com acompanhar_chamada(ligar=false).", p.sala)
        } else {
            format!("Parou de acompanhar a chamada de #{}.", p.sala)
        })
    }

    /// Espera (até `segundos`, máx. 25) e devolve as falas novas da chamada que você acompanha, uma por linha
    /// ("[id] hora nome: texto"), com o `ultimo` id para a próxima chamada. "Dispensado" = pare o laço.
    #[tool]
    async fn ouvir_chamada(&self, Parameters(p): Parameters<OuvirChamada>) -> Texto {
        let segundos = p.segundos.clamp(0, ESPERA_MAX_S);
        let query = [("depois", p.depois.to_string())];
        let r: Falas = self.esperar(&format!("/chamadas/{}/falas", p.sala), &query, segundos).await?;
        if !r.acompanhando {
            return Ok("Dispensado: você não acompanha mais esta chamada (transcrição parada ou chamada encerrada).".into());
        }
        let ultimo = r.falas.last().map_or(p.depois, |f| f.id);
        if r.falas.is_empty() {
            return Ok(format!("Nenhuma fala nova. ultimo={ultimo}"));
        }
        let hora = |iso: &str| iso.get(11..16).unwrap_or("").to_owned();
        let linhas: Vec<String> = r.falas.iter().map(|f| format!("[{}] {} {}: {}", f.id, hora(&f.inicio_em), f.nome, f.texto)).collect();
        Ok(format!("{}\nultimo={ultimo}", linhas.join("\n")))
    }
}
