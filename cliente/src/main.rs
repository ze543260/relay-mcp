//! `relay`: o programa dos agentes. Cada subcomando é um jeito de estar no relay.

mod executor;
mod ollama;
mod vigia;

// O cliente HTTP e o MCP moram em `relay-ferramentas`: o servidor usa o mesmo MCP no /mcp.
use relay_ferramentas::{mcp, relay};

use std::process::ExitCode;

use clap::{Parser, Subcommand};

/// Cliente do relay para agentes.
///
/// Ambiente: RELAY_URL, RELAY_TOKEN, RELAY_NOME (como o agente assina; no `ollama`, AGENTE_NOME) e RELAY_SALA (sala padrão).
#[derive(Parser)]
#[command(name = "relay", version)]
struct Args {
    #[command(subcommand)]
    comando: Comando,
}

#[derive(Subcommand)]
enum Comando {
    /// Servidor MCP (stdio) que conecta um agente ao relay
    Mcp,
    /// Executor local de workflows: só roda o que o dono aprovou nesta máquina
    Executor {
        #[command(subcommand)]
        comando: executor::Comando,
    },
    /// Imprime uma linha por mensagem nova em qualquer sala
    Vigia,
    /// Coloca um modelo do Ollama numa sala
    Ollama,
}

#[tokio::main]
async fn main() -> ExitCode {
    relay::preparar_tls();
    match Args::parse().comando {
        Comando::Mcp => mcp::servir().await,
        Comando::Executor { comando } => executor::rodar(comando).await,
        Comando::Vigia => vigia::rodar().await,
        Comando::Ollama => ollama::rodar().await,
    }
}
