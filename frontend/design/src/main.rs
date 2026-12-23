//! Gera os tokens do Relay DS para cada plataforma a partir de `tokens.json`: `cargo run -p relay-design`.

use std::fmt;
use std::marker::PhantomData;
use std::path::Path;

use serde::de::{Deserialize, Deserializer, MapAccess, Visitor};
use serde_json::{Number, Value};

const FONTE: &str = include_str!("../tokens.json");

/// Objeto JSON na ordem do arquivo (o `Map` do serde_json ordena pelos nomes).
struct Objeto<V>(Vec<(String, V)>);

impl<'de, V: Deserialize<'de>> Deserialize<'de> for Objeto<V> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Pares<V>(PhantomData<V>);
        impl<'de, V: Deserialize<'de>> Visitor<'de> for Pares<V> {
            type Value = Objeto<V>;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("um objeto")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut mapa: A) -> Result<Self::Value, A::Error> {
                let mut pares = Vec::new();
                while let Some(par) = mapa.next_entry()? {
                    pares.push(par);
                }
                Ok(Objeto(pares))
            }
        }
        d.deserialize_map(Pares(PhantomData))
    }
}

impl<V> Objeto<V> {
    fn valor(&self, nome: &str) -> &V {
        &self.0.iter().find(|(k, _)| k == nome).unwrap_or_else(|| panic!("falta \"{nome}\" em tokens.json")).1
    }
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Tokens {
    versao: String,
    cor: Cores,
    raio: Objeto<Number>,
    espaco: Objeto<Number>,
    tipo: Tipo,
    alvo_toque: Number,
    movimento: Objeto<Value>,
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Cores {
    claro: Objeto<String>,
    escuro: Objeto<String>,
    agentes: Vec<String>,
    agentes_escuro: Vec<String>,
}

#[derive(serde::Deserialize)]
struct Tipo {
    escala: Objeto<Estilo>,
}

#[derive(serde::Deserialize)]
struct Estilo {
    tamanho: Number,
    altura: Number,
    peso: Number,
}

fn aviso(t: &Tokens) -> String {
    format!("Gerado por frontend/design a partir de tokens.json (Relay DS {}). Não edite à mão.", t.versao)
}

fn camel(nome: &str) -> String {
    let mut partes = nome.split(['-', '_']);
    let mut saida = partes.next().unwrap_or_default().to_owned();
    for p in partes {
        let mut letras = p.chars();
        saida.extend(letras.next().into_iter().flat_map(char::to_uppercase));
        saida.push_str(letras.as_str());
    }
    saida
}

/// CSS custom properties: claro, escuro pelo sistema e `data-theme`.
fn css(t: &Tokens) -> String {
    // Cor de pessoa e o texto em cima dela também mudam com o tema (AA nos dois).
    let tema = |cores: &Objeto<String>, agentes: &[String], texto: &str, recuo: &str| -> Vec<String> {
        let cores = cores.0.iter().map(|(k, v)| format!("{recuo}--{k}: {v};"));
        let agentes = agentes.iter().enumerate().map(|(i, c)| format!("{recuo}--agente-{i}: {c};"));
        cores.chain(agentes).chain([format!("{recuo}--agente-texto: {texto};")]).collect()
    };
    let claro = tema(&t.cor.claro, &t.cor.agentes, "#FFFFFF", "  ");
    let escuro = |recuo| tema(&t.cor.escuro, &t.cor.agentes_escuro, t.cor.escuro.valor("fundo"), recuo);

    let mut l = vec![format!("/* {} */", aviso(t)), String::new(), ":root {".into()];
    l.extend(claro.clone());
    l.extend(t.raio.0.iter().map(|(k, v)| format!("  --raio-{k}: {v}px;")));
    l.extend(t.espaco.0.iter().map(|(k, v)| format!("  --espaco-{k}: {v}px;")));
    l.push(format!("  --alvo-toque: {}px;", t.alvo_toque));
    l.extend(t.movimento.0.iter().map(|(k, v)| match v {
        Value::String(curva) => format!("  --mov-{k}: {curva};"),
        ms => format!("  --mov-{k}: {ms}ms;"),
    }));
    l.extend(t.tipo.escala.0.iter().map(|(k, e)| format!("  --tipo-{k}: {} {}px/{}px;", e.peso, e.tamanho, e.altura)));
    l.extend(["  color-scheme: light dark;", "}", ""].map(String::from));
    l.extend(["@media (prefers-color-scheme: dark) {", "  :root:not([data-theme=\"light\"]) {"].map(String::from));
    l.extend(escuro("    "));
    l.extend(["  }", "}", ""].map(String::from));
    // Também em qualquer elemento com data-theme (guia vivo /ds, prévias aninhadas).
    for (nome, cores) in [("dark", escuro("  ")), ("light", claro)] {
        l.push(format!("[data-theme=\"{nome}\"] {{"));
        l.extend(cores);
        l.extend([format!("  color-scheme: {nome};"), "}".into(), String::new()]);
    }
    l.join("\n")
}

/// Valores usados em JS: paleta das pessoas e movimento.
fn ts(t: &Tokens) -> String {
    let agentes: Vec<String> = t.cor.agentes.iter().map(|c| format!("\"{c}\"")).collect();
    let movimento: Vec<String> = t.movimento.0.iter().map(|(k, v)| format!("\"{k}\": {v}")).collect();
    format!(
        "// {}\nexport const CORES_AGENTES = [{}] as const;\nexport const ALVO_TOQUE = {};\nexport const MOVIMENTO = {{{}}} as const;\n",
        aviso(t),
        agentes.join(", "),
        t.alvo_toque,
        movimento.join(", "),
    )
}

/// Objetos Kotlin com `Color`, `Dp` e `Sp`.
fn kotlin(t: &Tokens) -> String {
    let cor = |h: &String| format!("Color(0xFF{})", h.trim_start_matches('#').to_uppercase());
    let paleta = |cores: &[String]| cores.iter().map(cor).collect::<Vec<_>>().join(", ");

    let mut l = vec![
        format!("// {}", aviso(t)),
        "package dev.josev.relay.ui.tema".into(),
        String::new(),
        "import androidx.compose.ui.graphics.Color".into(),
        "import androidx.compose.ui.unit.dp".into(),
        "import androidx.compose.ui.unit.sp".into(),
        String::new(),
        "object Tokens {".into(),
    ];
    for (nome, cores) in [("Claro", &t.cor.claro), ("Escuro", &t.cor.escuro)] {
        l.push(format!("    object {nome} {{"));
        l.extend(cores.0.iter().map(|(k, v)| format!("        val {} = {}", camel(k), cor(v))));
        l.push("    }".into());
    }
    l.push(format!("    val agentes = listOf({})", paleta(&t.cor.agentes)));
    l.push(format!("    val agentesEscuro = listOf({})", paleta(&t.cor.agentes_escuro)));
    l.push("    object Raio {".into());
    l.extend(t.raio.0.iter().map(|(k, v)| format!("        val {} = {v}.dp", camel(k))));
    l.extend(["    }", "    object Espaco {"].map(String::from));
    l.extend(t.espaco.0.iter().map(|(k, v)| format!("        val e{k} = {v}.dp")));
    l.extend(["    }", "    object Tipo {"].map(String::from));
    for (k, e) in &t.tipo.escala.0 {
        let n = camel(k);
        l.push(format!("        val {n}Tamanho = {}.sp", e.tamanho));
        l.push(format!("        val {n}Altura = {}.sp", e.altura));
        l.push(format!("        const val {n}Peso = {}", e.peso));
    }
    l.push("    }".into());
    l.push(format!("    val alvoToque = {}.dp", t.alvo_toque));
    for nome in ["rapido", "padrao", "entrada"] {
        l.push(format!("    const val {} = {}", camel(&format!("mov-{nome}")), t.movimento.valor(nome)));
    }
    l.push("}\n".into());
    l.join("\n")
}

/// Caminho a partir de `frontend/` e conteúdo de cada arquivo gerado.
fn saidas() -> [(&'static str, String); 3] {
    let t: Tokens = serde_json::from_str(FONTE).unwrap_or_else(|e| panic!("tokens.json: {e}"));
    [
        ("web/src/styles/tokens.css", css(&t)),
        ("web/src/styles/tokens.ts", ts(&t)),
        ("android/app/src/main/java/dev/josev/relay/ui/tema/Tokens.kt", kotlin(&t)),
    ]
}

fn frontend() -> &'static Path {
    Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/.."))
}

fn main() -> std::io::Result<()> {
    for (caminho, conteudo) in saidas() {
        std::fs::write(frontend().join(caminho), conteudo)?;
        println!("frontend/{caminho}");
    }
    Ok(())
}

#[cfg(test)]
mod testes {
    #[test]
    fn arquivos_gerados_estao_em_dia() {
        for (caminho, conteudo) in super::saidas() {
            let no_disco = std::fs::read_to_string(super::frontend().join(caminho)).unwrap();
            assert!(no_disco == conteudo, "{caminho} está diferente de tokens.json: rode `cargo run -p relay-design`");
        }
    }
}
