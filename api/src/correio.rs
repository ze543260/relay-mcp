//! E-mail de convite e de senha esquecida, pelo SMTP do Stalwart da VPS.
//!
//! Configuração por ambiente (segredos só no env file da VM):
//! - `SMTP_HOST` (sem ele, nada é enviado: o e-mail vai para o log, para desenvolvimento);
//! - `SMTP_PORTA` (465), `SMTP_TLS` (`implicito` | `starttls` | `nenhum`), `SMTP_TLS_NOME` (nome do certificado,
//!   quando o host é um IP: na VM, 127.0.0.1 com certificado de mail.rzone.stream);
//! - `SMTP_USUARIO`, `SMTP_SENHA`, `EMAIL_DE` ("Relay <relay@rzone.stream>").

use std::time::Duration;

use lettre::message::header::ContentType;
use lettre::message::Mailbox;
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};

pub enum Correio {
    Smtp { transporte: Box<AsyncSmtpTransport<Tokio1Executor>>, de: Mailbox },
    /// Sem SMTP configurado: registra no log (só para desenvolvimento).
    Log,
}

fn env(nome: &str) -> Option<String> {
    std::env::var(nome).ok().filter(|v| !v.is_empty())
}

impl Correio {
    pub fn do_ambiente() -> Result<Self, String> {
        let Some(host) = env("SMTP_HOST") else {
            tracing::warn!("SMTP_HOST vazio: e-mails de convite e de senha vão só para o log");
            return Ok(Self::Log);
        };
        let porta: u16 = env("SMTP_PORTA").unwrap_or_else(|| "465".into()).parse().map_err(|_| "SMTP_PORTA inválida")?;
        let nome_tls = env("SMTP_TLS_NOME").unwrap_or_else(|| host.clone());
        let parametros = || TlsParameters::new(nome_tls.clone()).map_err(|e| format!("TLS: {e}"));
        let tls = match env("SMTP_TLS").as_deref().unwrap_or("implicito") {
            "implicito" => Tls::Wrapper(parametros()?),
            "starttls" => Tls::Required(parametros()?),
            "nenhum" => Tls::None,
            outro => return Err(format!("SMTP_TLS desconhecido: {outro}")),
        };
        let mut b = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host)
            .port(porta)
            .tls(tls)
            .timeout(Some(Duration::from_secs(10)));
        if let Some(usuario) = env("SMTP_USUARIO") {
            b = b.credentials(Credentials::new(usuario, env("SMTP_SENHA").unwrap_or_default()));
        }
        let de: Mailbox = env("EMAIL_DE").ok_or("defina EMAIL_DE")?.parse().map_err(|e| format!("EMAIL_DE: {e}"))?;
        Ok(Self::Smtp { transporte: Box::new(b.build()), de })
    }

    pub async fn enviar(&self, para: &str, assunto: &str, texto: String) -> Result<(), String> {
        match self {
            Self::Log => {
                tracing::warn!("e-mail (sem SMTP) para {para}: {assunto}\n{texto}");
                Ok(())
            }
            Self::Smtp { transporte, de } => {
                let para: Mailbox = para.parse().map_err(|e| format!("destinatário: {e}"))?;
                let dominio = de.email.domain().to_owned();
                let msg = Message::builder()
                    .from(de.clone())
                    .to(para)
                    .subject(assunto)
                    .message_id(Some(format!("<{}@{dominio}>", crate::sessao::novo_id().map_err(|_| "id")?)))
                    .header(ContentType::TEXT_PLAIN)
                    .body(texto)
                    .map_err(|e| format!("montar e-mail: {e}"))?;
                transporte.send(msg).await.map(|_| ()).map_err(|e| format!("SMTP: {e}"))
            }
        }
    }
}
