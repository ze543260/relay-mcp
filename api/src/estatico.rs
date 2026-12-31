//! O web (build do Vite em `RELAY_WEB`), servido no mesmo endereço da API: cai aqui o GET que não é rota da API.
//! Sem build, `/` mostra o painel simples de `frontend/dashboard.html`, que vai dentro do binário.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{Html, IntoResponse, Response};
use tokio_util::io::ReaderStream;

use crate::comum::rota_inexistente;
use crate::Estado;

/// Rotas do app (TanStack Router), que recebem o index.html; `/s/...` também.
const ROTAS_DO_APP: [&str; 11] = ["/", "/entrar", "/convite", "/redefinir", "/config", "/gerir", "/ds", "/atividade", "/paginas", "/procurar", "/conectar"];
const PAINEL_SIMPLES: &str = include_str!("../../frontend/dashboard.html");
/// `wasm-unsafe-eval` só libera compilar WebAssembly (o tratamento da voz nas chamadas), não o `eval` de JavaScript.
/// `ipc:` é por onde o web fala com o app de computador (`frontend/desktop`); num navegador não leva a lugar nenhum.
const CSP: &str = "default-src 'self'; script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'; \
                   style-src 'self' 'unsafe-inline' https://fonts.googleapis.com https://cdn.jsdelivr.net https://cdnjs.cloudflare.com; \
                   font-src 'self' data: https://fonts.gstatic.com https://cdn.jsdelivr.net; \
                   script-src-elem 'self' 'unsafe-inline' https://cdn.jsdelivr.net https://cdnjs.cloudflare.com; \
                   img-src 'self' data: https:; connect-src 'self' ipc: http://ipc.localhost; frame-ancestors 'none'; base-uri 'self'";

/// O arquivo do build para este caminho. Nada fora da pasta, nem por link simbólico.
fn achar(web: &Path, caminho: &str) -> Option<PathBuf> {
    let raiz = web.canonicalize().ok()?;
    if ROTAS_DO_APP.contains(&caminho) || caminho.starts_with("/s/") {
        return Some(raiz.join("index.html"));
    }
    let real = raiz.join(caminho.trim_start_matches('/')).canonicalize().ok()?;
    (real.starts_with(&raiz) && real.is_file()).then_some(real)
}

/// Cabeçalhos de página HTML.
fn da_pagina() -> HeaderMap {
    HeaderMap::from_iter([
        (header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CSP)),
        (header::REFERRER_POLICY, HeaderValue::from_static("no-referrer")),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
    ])
}

pub async fn servir(State(e): State<Arc<Estado>>, metodo: Method, uri: Uri) -> Response {
    let inexistente = || rota_inexistente(&metodo, uri.path()).into_response();
    if metodo != Method::GET && metodo != Method::HEAD {
        return inexistente();
    }
    if uri.path() == "/" && !e.pasta_web.is_dir() {
        return (da_pagina(), Html(PAINEL_SIMPLES)).into_response();
    }
    let Some(caminho) = achar(&e.pasta_web, uri.path()) else { return inexistente() };
    let Ok(arquivo) = tokio::fs::File::open(&caminho).await else { return inexistente() };
    let Ok(tamanho) = arquivo.metadata().await.map(|m| m.len()) else { return inexistente() };

    let tipo = mime_guess::from_path(&caminho).first_or_octet_stream();
    let tipo = if tipo.type_() == mime_guess::mime::TEXT { format!("{}; charset=utf-8", tipo.essence_str()) } else { tipo.to_string() };
    let mut h = HeaderMap::new();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_str(&tipo).unwrap_or(HeaderValue::from_static("application/octet-stream")));
    h.insert(header::CONTENT_LENGTH, tamanho.into());
    // Em `assets/` o nome leva o hash do conteúdo; o resto é conferido a cada visita.
    let cache = if uri.path().starts_with("/assets/") { "public, max-age=31536000, immutable" } else { "no-cache" };
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static(cache));
    if caminho.extension().is_some_and(|x| x == "html") {
        h.extend(da_pagina());
    }
    let corpo = if metodo == Method::HEAD { Body::empty() } else { Body::from_stream(ReaderStream::with_capacity(arquivo, 64 * 1024)) };
    (StatusCode::OK, h, corpo).into_response()
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn so_o_que_esta_no_build() {
        let base = std::env::temp_dir().join(format!("relay-web-{}", std::process::id()));
        let web = base.join("dist");
        std::fs::create_dir_all(web.join("assets")).unwrap();
        for (arquivo, texto) in [("dist/index.html", "app"), ("dist/assets/a-1.js", "js"), ("segredo.env", "x")] {
            std::fs::write(base.join(arquivo), texto).unwrap();
        }
        let raiz = web.canonicalize().unwrap();
        for rota in ["/", "/entrar", "/s/geral", "/s/geral/t/3"] {
            assert_eq!(achar(&web, rota), Some(raiz.join("index.html")), "{rota}");
        }
        assert_eq!(achar(&web, "/assets/a-1.js"), Some(raiz.join("assets/a-1.js")));
        for fora in ["/../segredo.env", "//etc/passwd", "/assets", "/nada.js", "/mensagens"] {
            assert_eq!(achar(&web, fora), None, "{fora}");
        }
        assert_eq!(achar(&base.join("sem-build"), "/"), None);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
