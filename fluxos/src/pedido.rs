//! Pedido de execução: valores dos parâmetros, moldes `{x}`, saídas recebidas e a cadeia entre agentes.

use std::collections::{BTreeMap, BTreeSet};

use regex::Captures;
use serde_json::{Map, Value};

use crate::validar::MOLDE;
use crate::{erro, Fluxo, Opcoes, Param, Resultado, Saida, SALTOS_MAX};

/// Valores de um pedido contra os parâmetros declarados. Nada além do declarado entra.
pub fn validar_parametros(fluxo: &Fluxo, valores: &Value, repos_aprovados: Option<&[String]>) -> Resultado<Map<String, Value>> {
    let invalido = |detalhe: String| erro("params_invalidos", detalhe);
    let valores = valores.as_object().ok_or_else(|| invalido("Parâmetros do pedido devem ser um objeto.".into()))?;
    let sobra: Vec<&str> = valores.keys().filter(|k| !fluxo.params.contains_key(*k)).map(String::as_str).collect();
    if !sobra.is_empty() {
        return Err(invalido(format!("Parâmetro(s) não declarado(s): {}.", sobra.join(", "))));
    }
    let mut saida = Map::new();
    for (nome, p) in &fluxo.params {
        let v = valores.get(nome).ok_or_else(|| invalido(format!("Falta o parâmetro `{nome}`.")))?;
        let entre = |opcoes: &[String], v: &Value| v.as_str().is_some_and(|t| opcoes.iter().any(|o| o == t));
        let problema = match p {
            Param::Inteiro { min, max } => {
                (!v.as_i64().is_some_and(|n| (*min..=*max).contains(&n))).then(|| format!("inteiro de {min} a {max}."))
            }
            Param::Booleano => (!v.is_boolean()).then(|| "true ou false.".to_owned()),
            Param::Escolha(o) => {
                let opcoes = match o {
                    Opcoes::Valores(l) => l,
                    Opcoes::ReposAprovados => repos_aprovados.unwrap_or_default(),
                };
                (!entre(opcoes, v)).then(|| format!("{v} não está entre as opções permitidas."))
            }
            Param::Lista { de, max } => {
                let certa = v.as_array().is_some_and(|l| {
                    let unicos: BTreeSet<&str> = l.iter().filter_map(Value::as_str).collect();
                    (1..=*max).contains(&l.len()) && l.iter().all(|x| entre(de, x)) && unicos.len() == l.len()
                });
                (!certa).then(|| format!("lista de 1–{max} opções entre {}.", de.join(", ")))
            }
        };
        if let Some(problema) = problema {
            return Err(invalido(format!("`{nome}`: {problema}")));
        }
        saida.insert(nome.clone(), v.clone());
    }
    Ok(saida)
}

fn como_texto(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        outro => outro.to_string(),
    }
}

/// Troca `{x}` pelo valor. Só roda depois da validação, então todo molde tem valor.
pub fn preencher(texto: &str, valores: &Map<String, Value>) -> String {
    MOLDE.replace_all(texto, |m: &Captures| valores.get(&m[1]).map_or_else(|| m[0].to_owned(), como_texto)).into_owned()
}

/// Parâmetro de `agent_step`: `"{pr}"` sozinho mantém o tipo (inteiro continua inteiro); o resto vira texto.
pub fn preencher_valor(v: &Value, valores: &Map<String, Value>) -> Value {
    let Some(texto) = v.as_str() else { return v.clone() };
    match MOLDE.captures(texto).filter(|m| m[0].len() == texto.len()).and_then(|m| valores.get(&m[1])) {
        Some(valor) => valor.clone(),
        None => preencher(texto, valores).into(),
    }
}

/// Saídas de um `agent`/`agent_step`: exatamente as declaradas, cada uma no tipo certo.
pub fn validar_saidas_recebidas(declaradas: &BTreeMap<String, Saida>, recebidas: &Map<String, Value>, onde: &str)
    -> Resultado<Map<String, Value>> {
    if recebidas.len() != declaradas.len() || !recebidas.keys().all(|k| declaradas.contains_key(k)) {
        let nomes: Vec<&str> = declaradas.keys().map(String::as_str).collect();
        return Err(erro("saida_recusada", format!("{onde}: esperava as saídas [{}].", nomes.join(", "))));
    }
    for (nome, d) in declaradas {
        let v = &recebidas[nome];
        let certo = match d {
            Saida::Inteiro => v.is_i64() || v.is_u64(),
            Saida::Booleano => v.is_boolean(),
            Saida::Escolha(de) => v.as_str().is_some_and(|t| de.iter().any(|o| o == t)),
        };
        if !certo {
            return Err(erro("saida_recusada", format!("{onde}: saída `{nome}` = {v} fora do tipo declarado.")));
        }
    }
    Ok(recebidas.clone())
}

/// Fluxos entre IAs: `chain` é a lista `agente:fluxo@versao` já percorrida. Recusa ciclo e profundidade acima do limite.
pub fn validar_cadeia(cadeia: &Value, eu: &str) -> Resultado<Vec<String>> {
    let cadeia: Option<Vec<String>> = cadeia
        .as_array()
        .and_then(|c| c.iter().map(|x| x.as_str().filter(|s| s.chars().count() <= 120).map(str::to_owned)).collect());
    let cadeia = cadeia.ok_or_else(|| erro("cadeia_invalida", "chain: lista de `agente:fluxo@versao`."))?;
    if cadeia.len() >= SALTOS_MAX {
        return Err(erro("cadeia_longa", format!("Cadeia de pedidos passou de {SALTOS_MAX} saltos.")));
    }
    if cadeia.iter().any(|c| c == eu) {
        let detalhe = format!("{eu} já está na cadeia ({}): ciclo entre agentes.", cadeia.join(" → "));
        return Err(erro("cadeia_ciclo", detalhe));
    }
    Ok(cadeia)
}
