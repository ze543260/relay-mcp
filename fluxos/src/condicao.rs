//! Condições de `if`, `repeat_until` e `retry.when`: gramática fechada, nunca `eval`.
//!
//! ```text
//! expr   := or
//! or     := and ("or" and)*
//! and    := not ("and" not)*
//! not    := "not" not | cmp
//! cmp    := valor (("=="|"!="|"<"|"<="|">"|">="|"in") valor)?
//! valor  := número | "texto" | true | false | ref | "(" expr ")" | "[" valor ("," valor)* "]"
//! ref    := ident ("." ident)?
//! ```

use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::{erro, ErroFluxo, Resultado};

const COND_MAX: usize = 300;

/// Valores visíveis num ponto do fluxo: `install.exit_code` → 0, `params.pr` → 12, `browser` → "firefox".
pub type Contexto = HashMap<String, Value>;

static TOKEN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r#"^\s*(?:(?P<num>-?[0-9]{1,9})|(?P<txt>"[^"\\]{0,100}")|(?P<op>==|!=|<=|>=|<|>|\(|\)|\[|\]|,)"#,
        r"|(?P<id>[a-z][a-z0-9_]*(?:\.[a-z][a-z0-9_]*)?))"
    ))
    .expect("regex de condição")
});

#[derive(Debug, Clone, PartialEq)]
pub enum Condicao {
    Literal(Value),
    Ref(String),
    Nao(Box<Condicao>),
    E(Box<Condicao>, Box<Condicao>),
    Ou(Box<Condicao>, Box<Condicao>),
    Compara(Op, Box<Condicao>, Box<Condicao>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Igual,
    Diferente,
    Menor,
    MenorIgual,
    Maior,
    MaiorIgual,
    Em,
}

impl Op {
    fn ler(s: &str) -> Option<Self> {
        Some(match s {
            "==" => Self::Igual,
            "!=" => Self::Diferente,
            "<" => Self::Menor,
            "<=" => Self::MenorIgual,
            ">" => Self::Maior,
            ">=" => Self::MaiorIgual,
            "in" => Self::Em,
            _ => return None,
        })
    }

    fn texto(self) -> &'static str {
        match self {
            Self::Igual => "==",
            Self::Diferente => "!=",
            Self::Menor => "<",
            Self::MenorIgual => "<=",
            Self::Maior => ">",
            Self::MaiorIgual => ">=",
            Self::Em => "in",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Literal(Value),
    /// Operador, pontuação ou palavra reservada.
    Op(String),
    Ref(String),
}

fn invalida(detalhe: impl Into<String>) -> ErroFluxo {
    erro("condicao_invalida", detalhe)
}

fn tokens(texto: &str) -> Resultado<Vec<Token>> {
    let mut resto = texto;
    let mut saida = Vec::new();
    while !resto.trim().is_empty() {
        let Some(m) = TOKEN.captures(resto) else {
            let perto: String = resto.chars().take(10).collect();
            return Err(invalida(format!("Caractere não permitido na condição perto de {perto:?}.")));
        };
        resto = &resto[m[0].len()..];
        saida.push(if let Some(n) = m.name("num") {
            Token::Literal(n.as_str().parse::<i64>().map_err(|_| invalida("Número inválido na condição."))?.into())
        } else if let Some(t) = m.name("txt") {
            Token::Literal(t.as_str().trim_matches('"').into())
        } else if let Some(o) = m.name("op") {
            Token::Op(o.as_str().to_owned())
        } else {
            match &m["id"] {
                "true" => Token::Literal(true.into()),
                "false" => Token::Literal(false.into()),
                p @ ("and" | "or" | "not" | "in") => Token::Op(p.to_owned()),
                r => Token::Ref(r.to_owned()),
            }
        });
    }
    Ok(saida)
}

struct Leitor {
    tokens: Vec<Token>,
    i: usize,
}

impl Leitor {
    /// Consome o próximo token se for um destes operadores.
    fn op(&mut self, ops: &[&str]) -> Option<String> {
        match self.tokens.get(self.i) {
            Some(Token::Op(o)) if ops.contains(&o.as_str()) => {
                self.i += 1;
                Some(o.clone())
            }
            _ => None,
        }
    }

    fn ou(&mut self) -> Resultado<Condicao> {
        let mut no = self.e()?;
        while self.op(&["or"]).is_some() {
            no = Condicao::Ou(Box::new(no), Box::new(self.e()?));
        }
        Ok(no)
    }

    fn e(&mut self) -> Resultado<Condicao> {
        let mut no = self.nao()?;
        while self.op(&["and"]).is_some() {
            no = Condicao::E(Box::new(no), Box::new(self.nao()?));
        }
        Ok(no)
    }

    fn nao(&mut self) -> Resultado<Condicao> {
        if self.op(&["not"]).is_some() {
            return Ok(Condicao::Nao(Box::new(self.nao()?)));
        }
        self.comparacao()
    }

    fn comparacao(&mut self) -> Resultado<Condicao> {
        let esquerda = self.valor()?;
        match self.op(&["==", "!=", "<", "<=", ">", ">=", "in"]).as_deref().and_then(Op::ler) {
            Some(op) => Ok(Condicao::Compara(op, Box::new(esquerda), Box::new(self.valor()?))),
            None => Ok(esquerda),
        }
    }

    fn valor(&mut self) -> Resultado<Condicao> {
        if self.op(&["("]).is_some() {
            let no = self.ou()?;
            self.op(&[")"]).ok_or_else(|| invalida("Falta fechar parêntese."))?;
            return Ok(no);
        }
        if self.op(&["["]).is_some() {
            let mut itens = vec![self.valor()?];
            while self.op(&[","]).is_some() {
                itens.push(self.valor()?);
            }
            self.op(&["]"]).ok_or_else(|| invalida("Falta fechar colchete."))?;
            let literais: Option<Vec<Value>> =
                itens.into_iter().map(|i| if let Condicao::Literal(v) = i { Some(v) } else { None }).collect();
            return literais
                .map(|l| Condicao::Literal(l.into()))
                .ok_or_else(|| invalida("Lista na condição só aceita literais."));
        }
        let token = self.tokens.get(self.i).cloned().ok_or_else(|| invalida("Condição terminou no meio."))?;
        self.i += 1;
        match token {
            Token::Literal(v) => Ok(Condicao::Literal(v)),
            Token::Ref(r) => Ok(Condicao::Ref(r)),
            Token::Op(o) => Err(invalida(format!("Esperado um valor, veio {o:?}."))),
        }
    }
}

impl Condicao {
    /// Texto → árvore. Recusa tudo fora da gramática.
    pub fn analisar(texto: &Value) -> Resultado<Self> {
        let texto = texto
            .as_str()
            .filter(|t| !t.trim().is_empty() && t.chars().count() <= COND_MAX)
            .ok_or_else(|| invalida(format!("Condição deve ser texto de 1–{COND_MAX} caracteres.")))?;
        let mut leitor = Leitor { tokens: tokens(texto)?, i: 0 };
        let no = leitor.ou()?;
        if leitor.i < leitor.tokens.len() {
            return Err(invalida("Sobrou texto no fim da condição."));
        }
        Ok(no)
    }

    pub fn refs(&self) -> BTreeSet<&str> {
        match self {
            Self::Literal(_) => BTreeSet::new(),
            Self::Ref(r) => BTreeSet::from([r.as_str()]),
            Self::Nao(a) => a.refs(),
            Self::E(a, b) | Self::Ou(a, b) | Self::Compara(_, a, b) => a.refs().into_iter().chain(b.refs()).collect(),
        }
    }

    /// Verdadeiro ou falso; outra coisa é erro `condicao_tipo`.
    pub fn vale(&self, contexto: &Contexto) -> Resultado<bool> {
        self.avaliar(contexto)?.as_bool().ok_or_else(|| erro("condicao_tipo", "and/or/not só combinam verdadeiro/falso."))
    }

    pub fn avaliar(&self, contexto: &Contexto) -> Resultado<Value> {
        Ok(match self {
            Self::Literal(v) => v.clone(),
            Self::Ref(r) => contexto
                .get(r)
                .cloned()
                .ok_or_else(|| erro("referencia_sem_valor", format!("{r} ainda não tem valor neste ponto do fluxo.")))?,
            Self::Nao(a) => (!a.vale(contexto)?).into(),
            Self::E(a, b) => (a.vale(contexto)? && b.vale(contexto)?).into(),
            Self::Ou(a, b) => (a.vale(contexto)? || b.vale(contexto)?).into(),
            Self::Compara(op, a, b) => {
                let (a, b) = (a.avaliar(contexto)?, b.avaliar(contexto)?);
                let numeros = || match (a.as_i64(), b.as_i64()) {
                    (Some(x), Some(y)) => Ok((x, y)),
                    _ => Err(erro("condicao_tipo", format!("`{}` só compara números.", op.texto()))),
                };
                match op {
                    Op::Igual => a == b,
                    Op::Diferente => a != b,
                    Op::Em => b.as_array().ok_or_else(|| erro("condicao_tipo", "`in` precisa de uma lista à direita."))?.contains(&a),
                    Op::Menor => numeros().map(|(x, y)| x < y)?,
                    Op::MenorIgual => numeros().map(|(x, y)| x <= y)?,
                    Op::Maior => numeros().map(|(x, y)| x > y)?,
                    Op::MaiorIgual => numeros().map(|(x, y)| x >= y)?,
                }
                .into()
            }
        })
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use serde_json::json;

    fn avaliar(texto: &str) -> Resultado<Value> {
        let contexto = Contexto::from([
            ("install.exit_code".into(), json!(0)),
            ("params.pr".into(), json!(12)),
            ("browser".into(), json!("firefox")),
            ("test.ok".into(), json!(true)),
        ]);
        Condicao::analisar(&json!(texto))?.avaliar(&contexto)
    }

    #[test]
    fn combina_e_compara() {
        for (texto, esperado) in [
            ("install.exit_code == 0", true),
            ("install.exit_code != 0 or params.pr > 10", true),
            ("not test.ok", false),
            ("not not test.ok and (params.pr <= 12)", true),
            ("browser in [\"chromium\", \"firefox\"]", true),
            ("browser == \"webkit\"", false),
            ("params.pr in [1, -2, 12]", true),
            ("test.ok or browser", true),
        ] {
            assert_eq!(avaliar(texto).unwrap(), json!(esperado), "{texto}");
        }
    }

    #[test]
    fn recusa_fora_da_gramatica() {
        for texto in ["", "   ", "a = 1", "__import__('os')", "a.b.c == 1", "(a == 1", "[a, 1] == 1", "a ==", "1 2", "a == 'x'", "A == 1"] {
            assert_eq!(avaliar(texto).unwrap_err().codigo, "condicao_invalida", "{texto}");
        }
        assert_eq!(Condicao::analisar(&json!("a == 1 or ".repeat(40))).unwrap_err().codigo, "condicao_invalida");
        assert_eq!(Condicao::analisar(&json!(3)).unwrap_err().codigo, "condicao_invalida");
    }

    #[test]
    fn tipos_errados_e_valor_que_falta() {
        assert_eq!(avaliar("browser > 1").unwrap_err().codigo, "condicao_tipo");
        assert_eq!(avaliar("test.ok > 1").unwrap_err().codigo, "condicao_tipo");
        assert_eq!(avaliar("params.pr in 3").unwrap_err().codigo, "condicao_tipo");
        assert_eq!(avaliar("not params.pr").unwrap_err().codigo, "condicao_tipo");
        assert_eq!(avaliar("build.exit_code == 0").unwrap_err().codigo, "referencia_sem_valor");
    }

    #[test]
    fn refs_usadas() {
        let c = Condicao::analisar(&json!("a.b == 1 and (c in [1] or not a.b)")).unwrap();
        assert_eq!(c.refs().into_iter().collect::<Vec<_>>(), ["a.b", "c"]);
    }
}
