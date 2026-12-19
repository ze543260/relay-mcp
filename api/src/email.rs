//! Corpo dos e-mails do Relay: a mesma mensagem em texto puro e em HTML com o Relay DS.
//!
//! HTML de e-mail: tabelas, estilos inline e nada de SVG, fonte web ou script (Gmail e Outlook descartam).
//! As cores vêm de `frontend/design/tokens.json`; o modo escuro vale onde o cliente respeita
//! `prefers-color-scheme` (Apple Mail, iOS); nos outros fica o claro, que é o padrão.

/// Tokens do Relay DS (tema claro) usados no e-mail.
mod ds {
    pub const FUNDO: &str = "#F6F6F4";
    pub const PAINEL: &str = "#FFFFFF";
    pub const BORDA: &str = "#E6E5E1";
    pub const TEXTO: &str = "#1D1C1A";
    pub const SUAVE: &str = "#6A6863";
    pub const ACENTO: &str = "#A64E2D";
    pub const ACENTO_TEXTO: &str = "#FFFFFF";
    pub const SUPERFICIE: &str = "#F0EFEC";
    pub const FONTE: &str = "Inter,-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif";
    pub const MONO: &str = "'JetBrains Mono',ui-monospace,SFMono-Regular,Menlo,Consolas,monospace";
}

pub struct Email {
    pub assunto: String,
    /// Linha que aparece ao lado do assunto na caixa de entrada.
    pub resumo: String,
    pub titulo: String,
    pub paragrafos: Vec<String>,
    pub botao: String,
    pub link: String,
    /// Validade do link, em letra miúda sob o botão.
    pub aviso: String,
    /// Por que a pessoa recebeu (rodapé).
    pub rodape: String,
}

fn escapar(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

impl Email {
    pub fn texto(&self) -> String {
        let mut t = format!("{}\n\n", self.titulo);
        for p in &self.paragrafos {
            t.push_str(p);
            t.push_str("\n\n");
        }
        t.push_str(&format!("{}:\n{}\n\n{}\n\n—\n{}\n", self.botao, self.link, self.aviso, self.rodape));
        t
    }

    pub fn html(&self) -> String {
        use ds::*;
        let link = escapar(&self.link);
        let paragrafos: String = self
            .paragrafos
            .iter()
            .map(|p| {
                format!(r#"<p class="t" style="margin:0 0 16px;font:400 15px/22px {FONTE};color:{TEXTO};">{}</p>"#, escapar(p))
            })
            .collect();
        format!(
            r##"<!doctype html>
<html lang="pt-BR">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="color-scheme" content="light dark">
<meta name="supported-color-schemes" content="light dark">
<title>{assunto}</title>
<style>
  @media (prefers-color-scheme: dark) {{
    .fundo {{ background:#141413 !important; }}
    .painel {{ background:#1C1C1A !important; border-color:#2C2B28 !important; }}
    .t {{ color:#ECEBE6 !important; }}
    .s {{ color:#93918A !important; }}
    .botao {{ background:#D97757 !important; }}
    .botao a {{ color:#1D1C1A !important; }}
    .link {{ background:#232320 !important; color:#93918A !important; }}
    .marca {{ background:#D97757 !important; }}
  }}
  @media (max-width:520px) {{ .caixa {{ padding:24px 20px !important; }} }}
</style>
</head>
<body class="fundo" style="margin:0;padding:0;background:{FUNDO};">
<div style="display:none;max-height:0;overflow:hidden;opacity:0;color:transparent;">{resumo}</div>
<table role="presentation" class="fundo" width="100%" cellpadding="0" cellspacing="0" border="0" style="background:{FUNDO};">
<tr><td align="center" style="padding:40px 16px;">
  <table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" style="max-width:480px;">
    <tr><td style="padding:0 4px 20px;">
      <table role="presentation" cellpadding="0" cellspacing="0" border="0"><tr>
        <td class="marca" width="28" height="28" style="width:28px;height:28px;background:{ACENTO};border-radius:7px;padding:0 0 0 7px;" valign="middle">
          <div style="width:13px;height:2px;background:#FFFFFF;border-radius:2px;margin:0 0 3px;font-size:0;line-height:0;">&nbsp;</div>
          <div style="width:9px;height:2px;background:#FFFFFF;border-radius:2px;margin:0 0 3px;font-size:0;line-height:0;">&nbsp;</div>
          <div style="width:5px;height:2px;background:#FFFFFF;border-radius:2px;font-size:0;line-height:0;">&nbsp;</div>
        </td>
        <td class="t" style="padding-left:10px;font:600 16px/22px {FONTE};color:{TEXTO};">Relay</td>
      </tr></table>
    </td></tr>
    <tr><td class="painel caixa" style="background:{PAINEL};border:1px solid {BORDA};border-radius:14px;padding:32px;">
      <h1 class="t" style="margin:0 0 16px;font:600 20px/26px {FONTE};color:{TEXTO};">{titulo}</h1>
      {paragrafos}
      <table role="presentation" cellpadding="0" cellspacing="0" border="0" style="margin:8px 0 16px;"><tr>
        <td class="botao" style="background:{ACENTO};border-radius:10px;">
          <a href="{link}" target="_blank" style="display:inline-block;padding:12px 22px;font:600 15px/20px {FONTE};color:{ACENTO_TEXTO};text-decoration:none;border-radius:10px;">{botao}</a>
        </td>
      </tr></table>
      <p class="s" style="margin:0 0 20px;font:400 12px/16px {FONTE};color:{SUAVE};">{aviso}</p>
      <p class="s" style="margin:0 0 6px;font:400 12px/16px {FONTE};color:{SUAVE};">Se o botão não abrir, copie este endereço:</p>
      <p class="link" style="margin:0;padding:8px 10px;background:{SUPERFICIE};border-radius:6px;font:400 12px/18px {MONO};color:{SUAVE};word-break:break-all;">{link}</p>
    </td></tr>
    <tr><td class="s" style="padding:20px 4px 0;font:400 12px/16px {FONTE};color:{SUAVE};">{rodape}</td></tr>
  </table>
</td></tr>
</table>
</body>
</html>
"##,
            assunto = escapar(&self.assunto),
            resumo = escapar(&self.resumo),
            titulo = escapar(&self.titulo),
            botao = escapar(&self.botao),
            aviso = escapar(&self.aviso),
            rodape = escapar(&self.rodape),
        )
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn exemplo() -> Email {
        Email {
            assunto: "Convite".into(),
            resumo: "r".into(),
            titulo: "Oi <b>".into(),
            paragrafos: vec!["a & b".into()],
            botao: "Abrir".into(),
            link: "https://x/convite#abc\"><script>".into(),
            aviso: "vale 7 dias".into(),
            rodape: "rodapé".into(),
        }
    }

    #[test]
    fn html_escapa_tudo() {
        let h = exemplo().html();
        assert!(h.contains("Oi &lt;b&gt;"));
        assert!(h.contains("a &amp; b"));
        assert!(!h.contains("<script>"));
        assert!(h.contains("#abc&quot;&gt;&lt;script&gt;"));
    }

    #[test]
    fn texto_tem_link_puro() {
        let t = exemplo().texto();
        assert!(t.contains("https://x/convite#abc\"><script>"));
        assert!(t.starts_with("Oi <b>"));
    }
}
