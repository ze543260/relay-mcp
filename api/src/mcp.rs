//! `/mcp`: as mesmas ferramentas do `relay mcp`, por HTTP (streamable HTTP do MCP), para clientes remotos.
//!
//! Sem token, ou com token que não vale, responde 401 com `WWW-Authenticate` apontando o OAuth (oauth.rs). Com token
//! (OAuth `rlo_…` ou o `rly_…` de um agente), cada ferramenta chama esta mesma API em loopback com esse token: a
//! permissão (escopos, espaços, nível, execuções) é decidida só lá. A sala padrão vem da URL: `/mcp?sala=acme.geral`.

use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Router;
use relay_ferramentas::mcp::Servidor;
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};

use crate::{comum, oauth, Estado};

pub fn rota(estado: Arc<Estado>) -> Router<Arc<Estado>> {
    let api = estado.api_interna.clone();
    let mut hosts = vec!["localhost".to_owned(), "127.0.0.1".to_owned(), "::1".to_owned()];
    if let Some(host) = estado.url_publica.split('/').nth(2) {
        hosts.push(host.to_owned());
        hosts.push(host.split(':').next().unwrap_or(host).to_owned());
    }
    let config = StreamableHttpServerConfig::default().with_allowed_hosts(hosts);
    let servico = StreamableHttpService::new(move || Ok(Servidor::remoto(&api)), Arc::new(LocalSessionManager::default()), config);
    Router::new()
        .nest_service("/mcp", servico)
        .layer(axum::middleware::from_fn_with_state(estado, exigir_token))
}

/// 401 com o caminho do OAuth para quem chega sem token que valha. Cookie não serve aqui: só `Authorization`.
async fn exigir_token(State(e): State<Arc<Estado>>, pedido: Request, seguir: Next) -> Response {
    let tem_bearer = pedido.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).is_some_and(|v| v.starts_with("Bearer "));
    if tem_bearer {
        let mut h = pedido.headers().clone();
        h.remove(header::COOKIE);
        let valeu = comum::com_quem(&e, h, Method::GET, |_, quem, _| Ok(quem.nome.is_some() || quem.mestre)).await;
        if matches!(valeu, Ok(true)) {
            return seguir.run(pedido).await;
        }
    }
    let mut r = (StatusCode::UNAUTHORIZED, "Conecte pelo OAuth do relay ou envie Authorization: Bearer <token>.").into_response();
    if let Ok(v) = HeaderValue::from_str(&oauth::desafio(&e)) {
        r.headers_mut().insert(header::WWW_AUTHENTICATE, v);
    }
    r
}
