//! Erros no formato do relay: `application/problem+json` com `codigo` (e `erro`, lido por clientes antigos).

use std::borrow::Cow;

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::json;

#[derive(Debug)]
pub struct ErroHttp {
    pub status: StatusCode,
    pub codigo: Cow<'static, str>,
    pub detalhe: String,
    /// Segundos para tentar de novo (vira o header `Retry-After`).
    pub retry_after: Option<u64>,
}

impl ErroHttp {
    pub fn novo(status: StatusCode, codigo: impl Into<Cow<'static, str>>, detalhe: impl Into<String>) -> Self {
        Self { status, codigo: codigo.into(), detalhe: detalhe.into(), retry_after: None }
    }

    pub fn tentar_em(mut self, segundos: u64) -> Self {
        self.retry_after = Some(segundos);
        self
    }

    pub fn interno(contexto: &str, causa: impl std::fmt::Display) -> Self {
        tracing::error!("{contexto}: {causa}");
        Self::novo(StatusCode::INTERNAL_SERVER_ERROR, "interno", "Erro interno.")
    }

    pub fn indisponivel(contexto: &str, causa: impl std::fmt::Display) -> Self {
        tracing::warn!("{contexto}: {causa}");
        Self::novo(StatusCode::BAD_GATEWAY, "chamadas_indisponiveis", "O servidor de chamadas não respondeu.")
    }
}

fn titulo(status: StatusCode) -> &'static str {
    match status.as_u16() {
        400 => "Pedido inválido",
        401 => "Não autenticado",
        403 => "Proibido",
        404 => "Não encontrado",
        405 => "Método não permitido",
        409 => "Conflito",
        411 => "Tamanho obrigatório",
        413 => "Grande demais",
        422 => "Conteúdo recusado",
        429 => "Muitos pedidos",
        502 => "Falha no serviço externo",
        503 => "Ocupado",
        _ => "Erro",
    }
}

impl IntoResponse for ErroHttp {
    fn into_response(self) -> Response {
        let corpo = json!({
            "type": "about:blank", "title": titulo(self.status), "status": self.status.as_u16(),
            "detail": self.detalhe, "codigo": self.codigo, "erro": self.detalhe,
        });
        let mut r = (self.status, corpo.to_string()).into_response();
        r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/problem+json; charset=utf-8"));
        if let Some(s) = self.retry_after {
            r.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from(s));
        }
        r
    }
}

pub type Resultado<T> = Result<T, ErroHttp>;
