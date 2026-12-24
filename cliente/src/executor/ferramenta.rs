//! `sandbox_run`: a única coisa que um `code_agent` com `access: write` pode rodar, e sempre dentro do container do fluxo.
//!
//! É um servidor MCP (stdio) que o Claude Code abre. O container e a pasta vêm na linha de comando, escrita pelo executor:
//! a IA só escolhe os argumentos do comando.

use std::path::PathBuf;
use std::time::Duration;

use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{Implementation, ServerCapabilities, ServerConfig};
use rmcp::transport::stdio_pipes;
use rmcp::{schemars, tool, tool_handler, tool_router, ServerHandler, ServiceExt};
use tokio::sync::Mutex;

use super::escrita::{anotar_comando, enviar};
use super::sandbox::{Docker, Sandbox};
use super::{recusa, Recusa};

const PRAZO_PADRAO: u64 = 600;
pub const PRAZO_MAX: u64 = 1_800;

struct Ferramenta {
    /// Um comando por vez: dois juntos disputariam a mesma pasta.
    docker: Mutex<Docker>,
    pasta: PathBuf,
    ferramentas: ToolRouter<Self>,
}

#[derive(serde::Deserialize, schemars::JsonSchema)]
struct Comando {
    /// Programa e argumentos, um por item (sem shell). Ex.: ["npm", "test"]
    args: Vec<String>,
    /// Prazo em segundos (padrão 600, máximo 1800)
    segundos: Option<u64>,
}

#[tool_router(router = rotas)]
impl Ferramenta {
    /// Roda um comando no container do fluxo, na raiz do repositório, já com as suas edições. Devolve o código de saída e o
    /// fim da saída. O que o comando criar ou mudar fica só no container: para mudar o código, edite os arquivos.
    #[tool]
    async fn sandbox_run(&self, Parameters(c): Parameters<Comando>) -> Result<String, String> {
        if c.args.is_empty() || c.args.iter().any(|a| a.contains('\0')) {
            return Err("args: lista com o programa e os argumentos".into());
        }
        let prazo = Duration::from_secs(c.segundos.unwrap_or(PRAZO_PADRAO).clamp(1, PRAZO_MAX));
        let mut docker = self.docker.lock().await;
        enviar(&docker, &self.pasta).await.map_err(|e| e.to_string())?;
        let (codigo, saida) = docker.rodar(&c.args, prazo).await.map_err(|e| e.to_string())?;
        // Sem auditoria, sem comando: o que a IA rodou tem de aparecer para o dono.
        anotar_comando(&self.pasta, &c.args, codigo, &saida).map_err(|e| e.to_string())?;
        Ok(format!("código de saída: {codigo}\n{saida}"))
    }
}

#[tool_handler(router = self.ferramentas)]
impl ServerHandler for Ferramenta {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("relay-sandbox", env!("CARGO_PKG_VERSION")))
    }
}

pub async fn servir(container: String, pasta: PathBuf) -> Result<(), Recusa> {
    let ferramenta = Ferramenta { docker: Mutex::new(Docker::de_outro(container)), pasta, ferramentas: Ferramenta::rotas() };
    let sessao = ferramenta.serve(stdio_pipes()).await.map_err(|e| recusa(format!("sandbox_run não iniciou: {e}")))?;
    sessao.waiting().await?;
    Ok(())
}
