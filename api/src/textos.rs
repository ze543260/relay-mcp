//! Tratamento de texto que várias áreas usam: credenciais, busca, nomes normalizados e JSON legível.

use std::io;
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;

/// Padrões de credencial (estilo gitleaks). Barrar na entrada evita vazamento por engano.
static CREDENCIAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{40,}|sk-(?:ant-|proj-)?[A-Za-z0-9_-]{24,}",
        r"|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{35}|xox[abprs]-[A-Za-z0-9-]{10,}",
        r"|eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}",
        r"|-----BEGIN [A-Z ]*PRIVATE KEY-----)"
    ))
    .expect("regex de credencial")
});
static PALAVRA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\w+").expect("regex de palavra"));
static ACENTO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{Mn}+").expect("regex de acento"));
static MARKDOWN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"([\\`*_~\[\]<>|#])").expect("regex de markdown"));

pub fn tem_credencial(texto: &str) -> bool {
    CREDENCIAL.is_match(texto)
}

/// Espaços repetidos (e quebras de linha) viram um só; sem espaço nas pontas.
pub fn colapsar(texto: &str) -> String {
    texto.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Os primeiros `n` caracteres (não bytes).
pub fn cortar(texto: &str, n: usize) -> String {
    texto.chars().take(n).collect()
}

/// Termo livre → expressão FTS5 segura: cada palavra entre aspas, com prefixo (`reun` acha `reunião`). Palavras de 1
/// caractere ficam de fora: como prefixo, casariam quase tudo.
pub fn consulta_fts(termo: &str) -> String {
    PALAVRA
        .find_iter(termo)
        .map(|m| m.as_str())
        .filter(|p| p.chars().count() >= 2)
        .take(8)
        .map(|p| format!("\"{p}\"*"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Chave de comparação de nomes na memória: minúsculas, sem acento, espaços colapsados. Artigo não sai ("A Fazer"
/// perderia o sentido); variantes com artigo viram só sugestão de alias.
pub fn normalizar(nome: &str) -> String {
    let decomposto: String = nome.nfd().collect();
    colapsar(&ACENTO.replace_all(&decomposto, "").to_lowercase())
}

/// Título dentro da mensagem do relay: sem marcador de cartão, sem menção e sem Markdown.
pub fn titulo_seguro(titulo: &str) -> String {
    let t = titulo.replace("[[", "").replace("]]", "").replace('@', "@\u{200b}");
    MARKDOWN.replace_all(&t, r"\$1").into_owned()
}

/// JSON com espaço depois de `,` e `:` (o formato dos textos já gravados no banco e mostrados na sala).
pub fn json_legivel(v: &Value) -> String {
    let mut saida = Vec::new();
    let mut s = serde_json::Serializer::with_formatter(&mut saida, ComEspacos);
    // Só falha se o escritor falhar, e aqui é memória.
    v.serialize(&mut s).expect("JSON em memória");
    String::from_utf8(saida).expect("serde_json escreve UTF-8")
}

struct ComEspacos;

impl serde_json::ser::Formatter for ComEspacos {
    fn begin_array_value<W: ?Sized + io::Write>(&mut self, w: &mut W, primeiro: bool) -> io::Result<()> {
        if primeiro { Ok(()) } else { w.write_all(b", ") }
    }

    fn begin_object_key<W: ?Sized + io::Write>(&mut self, w: &mut W, primeiro: bool) -> io::Result<()> {
        if primeiro { Ok(()) } else { w.write_all(b", ") }
    }

    fn begin_object_value<W: ?Sized + io::Write>(&mut self, w: &mut W) -> io::Result<()> {
        w.write_all(b": ")
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use serde_json::json;

    #[test]
    fn busca_por_prefixo() {
        assert_eq!(consulta_fts("reun x  sobre SSE!"), "\"reun\"* \"sobre\"* \"SSE\"*");
        assert_eq!(consulta_fts("a b"), "");
        assert_eq!(consulta_fts("ação já"), "\"ação\"* \"já\"*");
    }

    #[test]
    fn credenciais_barradas() {
        assert!(tem_credencial("meu token ghp_0123456789abcdefghijABCDEFGHIJ0123"));
        assert!(tem_credencial("AKIAABCDEFGHIJKLMNOP"));
        assert!(tem_credencial("-----BEGIN RSA PRIVATE KEY-----"));
        assert!(!tem_credencial("texto normal sk-curto"));
    }

    #[test]
    fn nomes_normalizados() {
        assert_eq!(normalizar("  Relé   da\nMÁQUINA "), "rele da maquina");
        assert_eq!(normalizar("A Fazer"), "a fazer");
    }

    #[test]
    fn json_e_titulo() {
        assert_eq!(json_legivel(&json!({"b": [1, 2.5, "é"], "a": null})), r#"{"a": null, "b": [1, 2.5, "é"]}"#);
        assert_eq!(json_legivel(&json!([])), "[]");
        assert_eq!(titulo_seguro("[[x]] @ana *a*"), "x @\u{200b}ana \\*a\\*");
    }
}
