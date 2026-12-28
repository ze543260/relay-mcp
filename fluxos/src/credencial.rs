//! Texto com cara de token ou chave.

use std::sync::LazyLock;

use regex::Regex;

/// Padrões de credencial (estilo gitleaks). O servidor barra na entrada, e o executor antes de subir código.
static CREDENCIAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(gh[pousr]_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{40,}|sk-(?:ant-|proj-)?[A-Za-z0-9_-]{24,}",
        r"|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{35}|xox[abprs]-[A-Za-z0-9-]{10,}|rly_[A-Za-z0-9_-]{40,}",
        r"|eyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}",
        r"|-----BEGIN [A-Z ]*PRIVATE KEY-----)"
    ))
    .expect("regex de credencial")
});

pub fn tem_credencial(texto: &str) -> bool {
    CREDENCIAL.is_match(texto)
}
