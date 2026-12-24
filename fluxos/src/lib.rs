//! Workflows do relay: esquema fechado (em inglês), condições sem `eval`, validação estática e hash canônico
//! (docs/PLANO-FLUXOS.md, seções 3, 11 e 12). O servidor valida o que é publicado; o executor valida de novo antes de
//! aprovar e de rodar.
//!
//! A forma canônica é o JSON com chaves ordenadas e sem espaços, sem `layout`. Como o esquema só aceita inteiros, textos
//! e booleanos, isso coincide com o JCS (RFC 8785). O SHA-256 dela é a identidade do fluxo aprovado: não pode mudar.

mod condicao;
mod credencial;
mod pedido;
mod validar;

use std::borrow::Cow;

use serde_json::Value;
use sha2::{Digest, Sha256};

pub use condicao::{Condicao, Contexto};
pub use credencial::tem_credencial;
pub use pedido::{preencher, preencher_valor, validar_cadeia, validar_parametros, validar_saidas_recebidas};
pub use validar::{
    validar, Ambiente, Fluxo, Fonte, Limites, No, Opcoes, Param, PassoDeCodigo, PassoRemoto, Retry, Saida, Tipo, TITULO_DA_TAREFA,
};

/// Tamanho máximo do fluxo em JSON.
pub const TAM_MAX: usize = 64 * 1024;
pub const NOS_MAX: usize = 100;
/// Teto absoluto do pior caso, mesmo que `limits.max_steps` peça mais.
pub const PASSOS_TETO: i64 = 200;
pub const FOR_EACH_MAX: i64 = 20;
pub const REPEAT_MAX: i64 = 10;
pub const RETRY_MAX: i64 = 3;
pub const ANINHAMENTO_MAX: usize = 2;
/// Fluxos entre IAs: profundidade máxima da cadeia de pedidos.
pub const SALTOS_MAX: usize = 3;
/// Lista local do dono; os valores vêm de `~/.relay/workflows/repos.json`.
pub const REPOS_APROVADOS: &str = "approved_repos";

/// Fluxo recusado. `codigo` é estável: vai para a API e para os testes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ErroFluxo {
    pub codigo: Cow<'static, str>,
    pub detalhe: String,
}

impl std::fmt::Display for ErroFluxo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.detalhe)
    }
}

impl std::error::Error for ErroFluxo {}

pub type Resultado<T> = Result<T, ErroFluxo>;

pub fn erro(codigo: impl Into<Cow<'static, str>>, detalhe: impl Into<String>) -> ErroFluxo {
    ErroFluxo { codigo: codigo.into(), detalhe: detalhe.into() }
}

/// Texto que serve de opção em `choice`/`list`: é o que o nome de um repo da lista local precisa ser.
pub fn opcao_valida(texto: &str) -> bool {
    validar::VALOR.is_match(texto)
}

/// Nome de fluxo ou de perfil: minúsculas, números e hífen.
pub fn nome_valido(texto: &str) -> bool {
    validar::NOME.is_match(texto)
}

/// O fluxo sem `layout`, que é só visual e não entra no hash.
pub fn sem_layout(doc: &Value) -> Value {
    let mut doc = doc.clone();
    if let Some(o) = doc.as_object_mut() {
        o.remove("layout");
    }
    doc
}

/// JSON canônico: `serde_json` sem `preserve_order` já ordena as chaves e não põe espaços.
pub fn canonico(doc: &Value) -> String {
    sem_layout(doc).to_string()
}

pub fn sha256_de(doc: &Value) -> String {
    hex::encode(Sha256::digest(canonico(doc).as_bytes()))
}

/// Texto JSON do arquivo de fluxo.
pub fn ler_fluxo(texto: &str) -> Resultado<Value> {
    let doc: Value = serde_json::from_str(texto).map_err(|e| erro("json_invalido", format!("Fluxo não é JSON válido: {e}.")))?;
    if !doc.is_object() {
        return Err(erro("formato_invalido", "O fluxo deve ser um objeto JSON."));
    }
    Ok(doc)
}

#[cfg(test)]
mod testes {
    use super::*;
    use serde_json::json;

    #[test]
    fn hash_igual_ao_dos_fluxos_ja_aprovados() {
        // Forma e hash conferidos com o json.dumps(sort_keys, separators=(",", ":"), ensure_ascii=False) de antes.
        let doc = json!({ "version": 2, "name": "olá-\u{1}\n\"x\"", "layout": { "a": [1, 2] }, "b": { "z": true, "a": ["é", -3] } });
        assert_eq!(canonico(&doc), "{\"b\":{\"a\":[\"é\",-3],\"z\":true},\"name\":\"olá-\\u0001\\n\\\"x\\\"\",\"version\":2}");
        assert_eq!(sha256_de(&doc), HASH_DE_REFERENCIA);
    }

    const HASH_DE_REFERENCIA: &str = "e7e7b3b4bfa5c1291d458c61c1c26edd39d43d21ae1cab2cfe97b72a4d1d50d1";
}
