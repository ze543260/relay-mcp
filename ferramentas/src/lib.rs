//! Ferramentas MCP do relay e o cliente HTTP que elas usam.
//!
//! O mesmo código atende o `relay mcp` (stdio, na máquina do agente) e o `/mcp` do servidor (HTTP, para Claude.ai,
//! ChatGPT, Cursor e outros clientes MCP conectados por OAuth): a permissão mora só na API, que cada ferramenta chama
//! com o token de quem pediu.

pub mod mcp;
pub mod relay;
