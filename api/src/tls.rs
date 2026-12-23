//! TLS do servidor (HTTPS nativo) e dos pedidos que ele faz para fora. As raízes vão embutidas: a imagem não traz
//! certificados.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use rustls::crypto::{ring, CryptoProvider};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::{ClientConfig, RootCertStore, ServerConfig};

#[allow(deprecated)] // só por não ter troca de chaves pós-quântica; em troca, compila sem o AWS-LC inteiro
fn provedor() -> Arc<CryptoProvider> {
    Arc::new(ring::default_provider())
}

/// Cliente HTTP com teto de tempo por pedido.
pub fn cliente(tempo: Duration) -> reqwest::Client {
    let raizes: RootCertStore = webpki_roots::TLS_SERVER_ROOTS.iter().cloned().collect();
    let tls = ClientConfig::builder_with_provider(provedor())
        .with_safe_default_protocol_versions()
        .expect("versões do TLS")
        .with_root_certificates(raizes)
        .with_no_client_auth();
    reqwest::Client::builder().timeout(tempo).tls_backend_preconfigured(tls).build().expect("cliente HTTP")
}

/// HTTPS do próprio servidor (TLS 1.2 ou mais novo), com certificado e chave em PEM.
pub fn servidor(certificado: &Path, chave: &Path) -> Result<Arc<ServerConfig>, String> {
    let cadeia = CertificateDer::pem_file_iter(certificado)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map_err(|e| format!("certificado {}: {e}", certificado.display()))?;
    let chave = PrivateKeyDer::from_pem_file(chave).map_err(|e| format!("chave {}: {e}", chave.display()))?;
    let mut tls = ServerConfig::builder_with_provider(provedor())
        .with_safe_default_protocol_versions()
        .and_then(|b| b.with_no_client_auth().with_single_cert(cadeia, chave))
        .map_err(|e| format!("certificado do HTTPS: {e}"))?;
    tls.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(Arc::new(tls))
}
