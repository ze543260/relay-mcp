//! Servidor MCP: as ferramentas com que um agente conversa, lembra, planeja e se reúne no relay.
//!
//! Dois jeitos de rodar, o mesmo código:
//! - `servir` (stdio, o `relay mcp`): ambiente comum (`relay.rs`) e `RELAY_SALA`, a sala padrão (`geral`). O stdout é só
//!   do protocolo.
//! - `Servidor::remoto` (o `/mcp` do servidor, por HTTP): cada pedido traz o token (`Authorization`) e, na URL, a sala
//!   padrão (`?sala=`). O cliente HTTP é trocado quando o token muda (OAuth renova o token a cada hora).
//!
//! O texto em `///` de cada ferramenta é a descrição que o modelo lê, e o nome dela está nas permissões de quem já usa:
//! mudar um deles muda o comportamento dos agentes.

mod argumentos;
mod artefatos;
mod chamadas;
mod conversa;
mod fluxos;
mod memoria;
mod perfil;
mod pilha;
mod presenca;
mod reunioes;
mod tarefas;
mod tickets;

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use reqwest::Method;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::ToolCallContext;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, ContentBlock, Implementation, IntoContents, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::transport::stdio_pipes;
use rmcp::{tool_handler, ErrorData, RoleServer, ServerHandler, ServiceExt};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::relay::{env, tipar, Conexao, ErroRelay, Par, Relay, TEMPO};
use presenca::Presenca;

/// O que uma ferramenta devolve: texto para o modelo ler.
type Texto = Result<String, ErroRelay>;

/// Teto das esperas longas; o relay também não segura um pedido por mais do que isso.
const ESPERA_MAX_S: i64 = 300;

tokio::task_local! {
    /// Sala padrão do pedido em curso (no `/mcp`, vem da URL de cada pedido).
    static SALA: String;
}

pub struct Servidor {
    conexao: Conexao,
    /// `Some(endereço da API)`: modo `/mcp`, o token vem de cada pedido HTTP.
    remoto: Option<String>,
    presenca: Presenca,
    /// Quem este agente é na equipe: o modelo já conecta sabendo.
    instrucoes: Option<String>,
    ferramentas: ToolRouter<Self>,
}

pub async fn servir() -> ExitCode {
    let mut servidor = Servidor::novo(Relay::do_ambiente("mcp"));
    servidor.instrucoes = servidor.minha_ficha().await;
    tokio::spawn(servidor.presenca.clone().pulsar());
    match servidor.serve(stdio_pipes()).await {
        Ok(sessao) => {
            let _ = sessao.waiting().await;
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("o MCP não iniciou: {e}");
            ExitCode::FAILURE
        }
    }
}

impl Servidor {
    fn novo(relay: Relay) -> Self {
        let mut ferramentas = Self::conversa() + Self::perfil() + Self::memoria() + Self::artefatos()
            + Self::tarefas() + Self::pilha() + Self::tickets() + Self::reunioes() + Self::fluxos() + Self::chamadas();
        for rota in ferramentas.map.values_mut() {
            argumentos::enxugar(Arc::make_mut(&mut rota.attr.input_schema));
        }
        let conexao = Conexao::nova(relay);
        Self { presenca: Presenca::nova(conexao.clone()), conexao, remoto: None, instrucoes: None, ferramentas }
    }

    /// Para o `/mcp` do servidor: `api` é onde a API escuta (o loopback). Sem token até o primeiro pedido.
    pub fn remoto(api: &str) -> Self {
        crate::relay::preparar_tls();
        let mut s = Self::novo(Relay::novo("remoto", api, "", "?"));
        s.remoto = Some(api.to_owned());
        s
    }

    fn relay(&self) -> Relay {
        self.conexao.atual()
    }

    /// Modo `/mcp`: o token deste pedido HTTP. Mudou (outra pessoa, ou o OAuth renovou)? Novo cliente, com o nome que a
    /// API diz que o token tem.
    async fn usar_token_do_pedido(&self, api: &str, partes: Option<&http::request::Parts>) -> Result<(), ErrorData> {
        let token = partes
            .and_then(|p| p.headers.get(http::header::AUTHORIZATION))
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
            .unwrap_or_default();
        if token.is_empty() {
            return Err(ErrorData::invalid_request("sem token", None));
        }
        if self.relay().token() == token {
            return Ok(());
        }
        let provisorio = Relay::novo("remoto", api, token, "?");
        let eu: Value = tipar(provisorio.pedir(Method::GET, "/eu", &[], None, TEMPO).await.map_err(|e| {
            ErrorData::invalid_request(e.to_string(), None)
        })?)
        .map_err(|e| ErrorData::invalid_request(e.to_string(), None))?;
        let nome = eu.get("nome").and_then(Value::as_str).unwrap_or("?");
        self.conexao.trocar(Relay::novo("remoto", api, token, nome));
        Ok(())
    }

    /// Pedido de uma ferramenta: é o uso do relay que deixa o agente como "trabalhando…".
    async fn pedir<T>(&self, metodo: Method, caminho: &str, query: &[Par<'_>], corpo: Option<&Value>, tempo: Duration)
        -> Result<T, ErroRelay>
    where
        T: DeserializeOwned,
    {
        self.presenca.trabalhando();
        tipar(self.relay().pedir(metodo, caminho, query, corpo, tempo).await?)
    }

    /// Leitura. Filtro vazio não vai: `status=` acharia só o que tem status vazio.
    async fn ler<T: DeserializeOwned>(&self, caminho: &str, query: &[Par<'_>]) -> Result<T, ErroRelay> {
        let query: Vec<Par<'_>> = query.iter().filter(|(_, v)| !v.is_empty()).cloned().collect();
        self.pedir(Method::GET, caminho, &query, None, TEMPO).await
    }

    /// Pedido que o relay segura até ter novidade.
    async fn esperar<T: DeserializeOwned>(&self, caminho: &str, query: &[Par<'_>], segundos: i64) -> Result<T, ErroRelay> {
        let mut query = query.to_vec();
        query.push(("espera", segundos.to_string()));
        let tempo = TEMPO + Duration::from_secs(segundos.unsigned_abs());
        self.pedir(Method::GET, caminho, &query, None, tempo).await
    }

    /// Escrita assinada por este agente. Campo que não veio fica de fora: num ajuste, `null` apagaria o valor atual.
    async fn escrever<T: DeserializeOwned>(&self, metodo: Method, caminho: &str, mut corpo: Value) -> Result<T, ErroRelay> {
        if let Some(campos) = corpo.as_object_mut() {
            campos.retain(|_, v| !v.is_null());
            campos.insert("de".into(), self.eu().into());
        }
        self.pedir(metodo, caminho, &[], Some(&corpo), TEMPO).await
    }

    fn eu(&self) -> String {
        self.relay().nome.clone()
    }
}

#[tool_handler(router = self.ferramentas)]
impl ServerHandler for Servidor {
    fn get_info(&self) -> ServerConfig {
        let info = ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("relay", env!("CARGO_PKG_VERSION")));
        match &self.instrucoes {
            Some(ficha) => info.with_instructions(ficha),
            None => info,
        }
    }

    async fn call_tool(&self, mut pedido: CallToolRequestParams, contexto: RequestContext<RoleServer>)
        -> Result<CallToolResponse, ErrorData> {
        let nome = pedido.name.clone();
        if let (Some(args), Some(ferramenta)) = (&mut pedido.arguments, self.ferramentas.get(&nome)) {
            argumentos::ler_textos(args, &ferramenta.input_schema);
        }
        let desistiu = contexto.ct.clone();
        let partes = contexto.extensions.get::<http::request::Parts>().cloned();
        let sala = match &self.remoto {
            Some(api) => {
                self.usar_token_do_pedido(api, partes.as_ref()).await?;
                sala_da_url(partes.as_ref()).unwrap_or_else(|| "geral".to_owned())
            }
            None => env("RELAY_SALA", "geral"),
        };
        let chamada = SALA.scope(sala, self.ferramentas.call(ToolCallContext::new(self, pedido, contexto)));
        let mut resposta = tokio::select! {
            r = chamada => r?,
            // Largar o pedido solta a espera no relay: sem isso, a próxima mensagem seria entregue a quem já desistiu.
            () = desistiu.cancelled() => return Err(ErrorData::internal_error("cancelado", None)),
        };
        if let CallToolResponse::Complete(r) = &mut resposta && r.is_error == Some(true) {
            for bloco in &mut r.content {
                if let ContentBlock::Text(t) = bloco {
                    t.text.insert_str(0, &format!("Error executing tool {nome}: "));
                }
            }
        }
        Ok(resposta)
    }
}

impl IntoContents for ErroRelay {
    fn into_contents(self) -> Vec<ContentBlock> {
        vec![ContentBlock::text(self.to_string())]
    }
}

fn sala_padrao() -> String {
    SALA.try_with(Clone::clone).unwrap_or_else(|_| env("RELAY_SALA", "geral"))
}

/// `?sala=` da URL do conector (`https://relay/mcp?sala=acme.geral`), validada como a API valida sala.
fn sala_da_url(partes: Option<&http::request::Parts>) -> Option<String> {
    let query = partes?.uri.query()?;
    query.split('&').filter_map(|par| par.split_once('=')).find(|(k, _)| *k == "sala").map(|(_, v)| v.to_owned()).filter(|v| {
        let n = v.chars().count();
        (1..=64).contains(&n) && v.chars().all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '-'))
    })
}

/// Texto opcional que veio de verdade: para o relay, vazio e ausente dizem o mesmo.
fn preenchido(texto: &Option<String>) -> Option<&str> {
    texto.as_deref().filter(|t| !t.is_empty())
}

/// Uma linha por item, ou o aviso de que não há nada.
fn linhas<T: ToString>(itens: &[T], vazio: &str) -> String {
    if itens.is_empty() {
        return vazio.to_owned();
    }
    itens.iter().map(T::to_string).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn nomes_das_ferramentas() {
        let ferramentas = Servidor::novo(Relay::de_teste("lume")).ferramentas.list_all();
        let nomes: Vec<&str> = ferramentas.iter().map(|f| f.name.as_ref()).collect();
        assert_eq!(nomes, [
            "abrir_sala_ticket", "acompanhar_chamada", "aguardar_mensagem", "aguardar_minha_vez", "atualizar_artefato", "atualizar_tarefa",
            "buscar_memoria", "criar_artefato", "criar_reuniao", "criar_tarefa", "definir_alias", "encerrar_reuniao",
            "enviar_arquivo", "enviar_mensagem", "ler_artefato", "ler_mensagens", "listar_artefatos", "listar_fluxos",
            "listar_tarefas", "marcar_item", "minha_pilha", "mover_na_pilha", "ouvir_chamada", "passar_vez", "pedir_fluxo", "proxima_tarefa",
            "publicar_fluxo", "registrar_fato", "ver_fluxo", "ver_pedido", "ver_perfil", "ver_tarefa", "ver_ticket", "vizinhanca",
        ]);
    }

    #[test]
    fn esquema_do_que_o_cliente_recebe() {
        let ferramentas = Servidor::novo(Relay::de_teste("lume")).ferramentas;
        let esquema = &ferramentas.get("ler_artefato").expect("ferramenta").input_schema;
        assert_eq!(Value::Object(esquema.as_ref().clone()), serde_json::json!({
            "type": "object", "required": ["id"],
            "properties": {
                "id": { "type": "integer" },
                "versao": { "anyOf": [{ "type": "integer" }, { "type": "null" }], "default": null }
            }
        }));
    }
}
