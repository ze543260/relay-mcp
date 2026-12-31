//! O formato dos argumentos, do lado dos clientes MCP: o esquema que eles recebem e o que eles mandam.

use rmcp::model::JsonObject;
use serde_json::{json, Value};

/// Tira do esquema o que só gasta contexto do modelo e descreve o opcional com `anyOf`: há cliente que recusa `type` em lista.
pub fn enxugar(esquema: &mut JsonObject) {
    esquema.remove("$schema");
    esquema.remove("title");
    let Some(Value::Object(campos)) = esquema.get_mut("properties") else { return };
    for campo in campos.values_mut().filter_map(Value::as_object_mut) {
        campo.remove("format");
        let tipo = campo.get("type").and_then(Value::as_array).and_then(|tipos| tipos.iter().find(|t| *t != "null")).cloned();
        if let Some(tipo) = tipo {
            let padrao = campo.remove("default");
            campo.insert("type".into(), tipo);
            let preenchido = std::mem::take(campo);
            campo.insert("anyOf".into(), json!([preenchido, { "type": "null" }]));
            campo.extend(padrao.map(|p| ("default".to_owned(), p)));
        }
    }
}

/// Há cliente que manda tudo como texto (`"id": "12"`, `"topo": "True"`, `"para": "null"`): lê o valor que o esquema pede.
pub fn ler_textos(args: &mut JsonObject, esquema: &JsonObject) {
    let Some(campos) = esquema.get("properties").and_then(Value::as_object) else { return };
    for (nome, valor) in args.iter_mut() {
        let (Some(texto), Some(campo)) = (valor.as_str(), campos.get(nome)) else { continue };
        let opcional = campo.get("anyOf").is_some();
        let tipo = if opcional { &campo["anyOf"][0]["type"] } else { &campo["type"] };
        let texto = if tipo == "boolean" { texto.to_lowercase() } else { texto.to_owned() };
        match serde_json::from_str::<Value>(&texto) {
            Ok(lido) if tipo != "string" || (opcional && lido.is_null()) => *valor = lido,
            _ => {}
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn objeto(v: Value) -> JsonObject {
        v.as_object().cloned().expect("objeto")
    }

    fn esquema() -> JsonObject {
        let mut e = objeto(json!({
            "$schema": "https://json-schema.org/draft/2020-12/schema", "title": "Struct", "type": "object",
            "required": ["id", "texto"],
            "properties": {
                "id": { "type": "integer", "format": "int64" },
                "texto": { "type": "string" },
                "topo": { "type": "boolean", "default": false },
                "para": { "type": ["string", "null"], "default": null },
                "etiquetas": { "type": ["array", "null"], "items": { "type": "string" }, "default": null }
            }
        }));
        enxugar(&mut e);
        e
    }

    #[test]
    fn esquema_enxuto() {
        assert_eq!(Value::Object(esquema()), json!({
            "type": "object", "required": ["id", "texto"],
            "properties": {
                "id": { "type": "integer" },
                "texto": { "type": "string" },
                "topo": { "type": "boolean", "default": false },
                "para": { "anyOf": [{ "type": "string" }, { "type": "null" }], "default": null },
                "etiquetas": { "anyOf": [{ "type": "array", "items": { "type": "string" } }, { "type": "null" }],
                               "default": null }
            }
        }));
    }

    #[test]
    fn texto_vira_o_tipo_do_esquema() {
        let mut args = objeto(json!({ "id": "12", "texto": "12", "topo": "True", "para": "null", "etiquetas": "[\"bug\"]" }));
        ler_textos(&mut args, &esquema());
        assert_eq!(Value::Object(args), json!({ "id": 12, "texto": "12", "topo": true, "para": null, "etiquetas": ["bug"] }));
    }

    #[test]
    fn texto_continua_texto() {
        let original = json!({ "id": "doze", "texto": "null", "para": "[1]", "etiquetas": ["1"], "desconhecido": "1" });
        let mut args = objeto(original.clone());
        ler_textos(&mut args, &esquema());
        assert_eq!(Value::Object(args), original);
    }
}
