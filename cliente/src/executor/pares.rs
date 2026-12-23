//! Passo `agent_step`: pede o fluxo ao executor de outro agente, pelo relay, e espera o resultado (docs/PLANO-FLUXOS.md,
//! 12). Pedir é tudo o que dá para fazer: do outro lado só roda o que o dono de lá aprovou.

use std::time::{Duration, Instant};

use relay_fluxos::PassoRemoto;
use reqwest::Method;
use serde_json::{json, Map, Value};
use uuid::Uuid;

use super::{recusa, Recusa, PAUSA};
use crate::relay::Relay;

pub trait Pares {
    /// As saídas do outro lado, ou `None` se ele não respondeu no prazo.
    async fn pedir(&self, sala: &str, passo: &PassoRemoto, params: Map<String, Value>, cadeia: &[String], prazo: Duration)
        -> Result<Option<Map<String, Value>>, Recusa>;
}

pub struct PeloRelay(pub Relay);

impl Pares for PeloRelay {
    async fn pedir(&self, sala: &str, passo: &PassoRemoto, params: Map<String, Value>, cadeia: &[String], prazo: Duration)
        -> Result<Option<Map<String, Value>>, Recusa> {
        let fim = Instant::now() + prazo;
        let corpo = json!({
            "sala": sala, "agente": passo.agent, "nome": passo.workflow, "versao": passo.version,
            "expect_sha256": passo.expect_sha256, "params": params, "chain": cadeia,
            "correlation_id": Uuid::new_v4().simple().to_string(), "prazo_s": prazo.as_secs().clamp(60, 7200),
        });
        let criado = self.0.enviar(Method::POST, "/fluxos/pedidos", &corpo).await?;
        let caminho = format!("/fluxos/pedidos/{}", criado["id"]);
        while Instant::now() < fim {
            let mut p = self.0.get(&caminho, &[]).await?;
            match p["estado"].as_str().unwrap_or_default() {
                "concluido" if p["resultado"]["sha256"] != passo.expect_sha256 => {
                    return Err(recusa("o par rodou um fluxo com outro hash"));
                }
                "concluido" => {
                    let saidas = p["resultado"]["outputs"].take();
                    return Ok(Some(if let Value::Object(s) = saidas { s } else { Map::new() }));
                }
                estado @ ("recusado" | "falhou" | "expirado" | "cancelado") => {
                    return Err(recusa(format!("pedido {estado}: {}", p["motivo"].as_str().unwrap_or("sem motivo"))));
                }
                _ => tokio::time::sleep(PAUSA).await,
            }
        }
        let desisti = json!({ "estado": "cancelado", "motivo": "tempo esgotado" });
        // Se o cancelamento não chegar, o pedido expira sozinho no relay.
        let _ = self.0.enviar(Method::POST, &format!("{caminho}/estado"), &desisti).await;
        Ok(None)
    }
}
