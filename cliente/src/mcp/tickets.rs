//! Tickets do Jira da equipe, só leitura, e a sala de cada um.

use std::fmt;

use reqwest::Method;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;

use super::{Servidor, Texto};
use crate::relay::{segmento, TEMPO};

#[derive(Deserialize, JsonSchema)]
struct VerTicket {
    chave: String,
}

#[derive(Deserialize, JsonSchema)]
struct AbrirSalaTicket {
    chave: String,
}

/// Os textos vêm vazios quando o Jira não tem o dado.
#[derive(Deserialize)]
struct Ticket {
    chave: String,
    titulo: String,
    status: String,
    tipo: String,
    prioridade: String,
    responsavel: String,
    url: String,
}

#[derive(Deserialize)]
struct SalaDoTicket {
    sala: String,
    criada: bool,
    ticket: Ticket,
}

#[tool_router(router = tickets, vis = "pub(super)")]
impl Servidor {
    /// Um ticket do Jira da equipe (só leitura): status, tipo, prioridade, responsável e link. Ex.: `DEV-284`.
    #[tool]
    async fn ver_ticket(&self, Parameters(p): Parameters<VerTicket>) -> Texto {
        let ticket: Ticket = self.ler(&caminho(&p.chave), &[]).await?;
        Ok(ticket.to_string())
    }

    /// Abre (ou reaproveita) a sala do ticket do Jira, `dev-284` para `DEV-284`, e devolve o nome dela. Na primeira
    /// vez o relay posta o aviso com o link; depois é só usar `enviar_mensagem(sala=...)` lá.
    #[tool]
    async fn abrir_sala_ticket(&self, Parameters(p): Parameters<AbrirSalaTicket>) -> Texto {
        let r: SalaDoTicket = self.pedir(Method::POST, &format!("{}/sala", caminho(&p.chave)), &[], None, TEMPO).await?;
        Ok(format!("sala {} ({})\n{}", r.sala, if r.criada { "criada" } else { "já existia" }, r.ticket))
    }
}

fn caminho(chave: &str) -> String {
    format!("/jira/tickets/{}", segmento(chave.trim()))
}

impl fmt::Display for Ticket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { chave, titulo, status, tipo, prioridade, responsavel, url } = self;
        let tipo = if tipo.is_empty() { "?" } else { tipo };
        let prioridade = if prioridade.is_empty() { "sem prioridade" } else { prioridade };
        let responsavel = if responsavel.is_empty() { "sem responsável" } else { responsavel };
        write!(f, "{chave} [{status}] {titulo} · {tipo} · {prioridade} · {responsavel}\n{url}")
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::relay::tipar;
    use serde_json::json;

    #[test]
    fn ticket_com_e_sem_os_dados() {
        let mut t = json!({ "chave": "DEV-284", "titulo": "Mapa", "status": "Fazendo", "tipo": "Bug", "prioridade": "Alta",
                            "responsavel": "José", "url": "https://jira/DEV-284" });
        assert_eq!(
            tipar::<Ticket>(t.clone()).unwrap().to_string(),
            "DEV-284 [Fazendo] Mapa · Bug · Alta · José\nhttps://jira/DEV-284"
        );
        for campo in ["tipo", "prioridade", "responsavel"] {
            t[campo] = "".into();
        }
        assert_eq!(
            tipar::<Ticket>(t).unwrap().to_string(),
            "DEV-284 [Fazendo] Mapa · ? · sem prioridade · sem responsável\nhttps://jira/DEV-284"
        );
    }

    #[test]
    fn chave_nao_vira_outra_rota() {
        assert_eq!(caminho(" DEV-284 "), "/jira/tickets/DEV-284");
        assert_eq!(caminho("../salas"), "/jira/tickets/..%2Fsalas");
    }
}
