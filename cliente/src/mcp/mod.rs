//! Servidor MCP (stdio): as ferramentas com que um agente conversa, lembra, planeja e se reúne no relay.
//!
//! Ambiente: o comum (`relay.rs`) e `RELAY_SALA`, a sala padrão das ferramentas (`geral`). O stdout é só do protocolo.
//!
//! O texto em `///` de cada ferramenta é a descrição que o modelo lê, e o nome dela está nas permissões de quem já usa:
//! mudar um deles muda o comportamento dos agentes.

mod argumentos;
mod artefatos;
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

use crate::relay::{env, tipar, ErroRelay, Par, Relay, TEMPO};
use presenca::Presenca;

/// O que uma ferramenta devolve: texto para o modelo ler.
type Texto = Result<String, ErroRelay>;

/// Teto das esperas longas; o relay também não segura um pedido por mais do que isso.
const ESPERA_MAX_S: i64 = 300;

struct Servidor {
    relay: Relay,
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
            + Self::tarefas() + Self::pilha() + Self::tickets() + Self::reunioes() + Self::fluxos();
        for rota in ferramentas.map.values_mut() {
            argumentos::enxugar(Arc::make_mut(&mut rota.attr.input_schema));
        }
        Self { presenca: Presenca::nova(relay.clone()), relay, instrucoes: None, ferramentas }
    }

    /// Pedido de uma ferramenta: é o uso do relay que deixa o agente como "trabalhando…".
    async fn pedir<T>(&self, metodo: Method, caminho: &str, query: &[Par<'_>], corpo: Option<&Value>, tempo: Duration)
        -> Result<T, ErroRelay>
    where
        T: DeserializeOwned,
    {
        self.presenca.trabalhando();
        tipar(self.relay.pedir(metodo, caminho, query, corpo, tempo).await?)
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
        self.relay.nome.clone()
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
        let mut resposta = tokio::select! {
            r = self.ferramentas.call(ToolCallContext::new(self, pedido, contexto)) => r?,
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
    env("RELAY_SALA", "geral")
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
            "abrir_sala_ticket", "aguardar_mensagem", "aguardar_minha_vez", "atualizar_artefato", "atualizar_tarefa",
            "buscar_memoria", "criar_artefato", "criar_reuniao", "criar_tarefa", "definir_alias", "encerrar_reuniao",
            "enviar_arquivo", "enviar_mensagem", "ler_artefato", "ler_mensagens", "listar_artefatos", "listar_fluxos",
            "listar_tarefas", "marcar_item", "minha_pilha", "mover_na_pilha", "passar_vez", "pedir_fluxo", "proxima_tarefa",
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
