//! Ata da chamada: junta as falas de todas as faixas por horário e monta o Markdown.

use std::fs;
use std::path::Path;

use jiff::tz::TimeZone;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};

use crate::Resultado;

/// O relay aceita 200 KB por artefato; folga para o cabeçalho.
const ARTEFATO_MAX: usize = 180 * 1024;
/// Falas seguidas da mesma pessoa com até esta pausa (segundos) viram um parágrafo.
const JUNTAR: f64 = 2.0;
/// Uma pasta de sessão é a que tem este arquivo.
pub const REGISTRO: &str = "sessao.json";

/// Um trecho de fala gravado, ao lado do `sessao.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Faixa {
    pub arquivo: String,
    pub identidade: String,
    pub nome: String,
    /// Segundos desde a época, na primeira amostra.
    pub inicio: f64,
}

/// O que fica em disco: se o escriba cair, a ata sai no próximo início.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Registro {
    pub sala: String,
    pub inicio: f64,
    #[serde(default)]
    pub fim: Option<f64>,
    #[serde(default)]
    pub ligada_por: String,
    #[serde(default)]
    pub faixas: Vec<Faixa>,
}

impl Registro {
    pub fn ler(pasta: &Path) -> Resultado<Self> {
        Ok(serde_json::from_slice(&fs::read(pasta.join(REGISTRO))?)?)
    }

    /// Troca o arquivo de uma vez: uma queda no meio não deixa JSON pela metade.
    pub fn gravar(&self, pasta: &Path) -> Resultado<()> {
        let provisorio = pasta.join("sessao.json.tmp");
        fs::write(&provisorio, serde_json::to_vec(self)?)?;
        Ok(fs::rename(provisorio, pasta.join(REGISTRO))?)
    }
}

/// Uma fala reconhecida, com horários em segundos desde a época.
#[derive(Debug, Clone, PartialEq)]
pub struct Fala {
    pub nome: String,
    pub inicio: f64,
    pub fim: f64,
    pub texto: String,
}

/// O resumo da reunião, em Markdown.
pub struct Resumo {
    pub texto: String,
    pub modelo: String,
}

/// Horário local no formato do `strftime`.
pub fn hora(epoca: f64, formato: &str, fuso: &TimeZone) -> String {
    Timestamp::from_second(epoca as i64).unwrap_or_default().to_zoned_datetime(fuso.clone()).strftime(formato).to_string()
}

/// Markdown da ata; em partes quando passa do tamanho de um artefato (cada parte vira um).
pub fn montar(reg: &Registro, mut falas: Vec<Fala>, motor: &str, resumo: Option<&Resumo>, fuso: &TimeZone) -> Vec<String> {
    falas.sort_by(|a, b| a.inicio.total_cmp(&b.inicio));
    let fim = reg.fim.or(falas.last().map(|f| f.fim)).unwrap_or(reg.inicio);
    let mut pessoas: Vec<&str> = Vec::new();
    for f in &falas {
        if !pessoas.contains(&f.nome.as_str()) {
            pessoas.push(&f.nome);
        }
    }
    let cabecalho = format!(
        "# Ata da chamada em #{}\n\n{}–{} · Participantes que falaram: {}\n\n\
         > Transcrição automática ({motor}), ligada por {}. Pode ter erros; confira o que for importante.\n\n",
        reg.sala,
        hora(reg.inicio, "%d/%m/%Y, %H:%M", fuso),
        hora(fim, "%H:%M", fuso),
        if pessoas.is_empty() { "ninguém falou".to_owned() } else { pessoas.join(", ") },
        if reg.ligada_por.is_empty() { "alguém" } else { &reg.ligada_por },
    );

    let mut juntas: Vec<Fala> = Vec::new();
    for f in falas {
        match juntas.last_mut() {
            Some(ant) if ant.nome == f.nome && f.inicio - ant.fim <= JUNTAR => {
                ant.fim = f.fim;
                ant.texto = format!("{} {}", ant.texto, f.texto);
            }
            _ => juntas.push(f),
        }
    }
    let mut linhas = juntas
        .iter()
        .filter(|f| !f.texto.trim().is_empty())
        .map(|f| format!("\n**{} · {}:** {}\n", hora(f.inicio, "%H:%M:%S", fuso), f.nome, f.texto.trim()))
        .peekable();
    if linhas.peek().is_none() {
        return vec![format!("{cabecalho}_Nenhuma fala reconhecida._\n")];
    }
    let mut partes = Vec::new();
    let mut atual = cabecalho.clone();
    if let Some(Resumo { texto, modelo }) = resumo {
        atual.push_str(&format!("## Resumo\n\n{texto}\n\n_Resumo automático ({modelo}). Confira na transcrição antes de usar._\n\n## Transcrição\n"));
    }
    for linha in linhas {
        if atual.len() + linha.len() > ARTEFATO_MAX {
            let proxima = cabecalho.replacen("# Ata", &format!("# Ata (parte {})", partes.len() + 2), 1);
            partes.push(std::mem::replace(&mut atual, proxima));
        }
        atual.push_str(&linha);
    }
    partes.push(atual);
    partes
}

#[cfg(test)]
mod testes {
    use super::*;

    /// 19/12/2026, 10:00 em São Paulo.
    const T0: f64 = 1_797_685_200.0;

    fn fuso() -> TimeZone {
        TimeZone::fixed(jiff::tz::offset(-3))
    }

    fn reg() -> Registro {
        Registro { sala: "geral".into(), inicio: T0, fim: Some(T0 + 600.0), ligada_por: "José".into(), faixas: Vec::new() }
    }

    fn fala(nome: &str, inicio: f64, fim: f64, texto: &str) -> Fala {
        Fala { nome: nome.into(), inicio: T0 + inicio, fim: T0 + fim, texto: texto.into() }
    }

    #[test]
    fn ordena_por_horario_e_junta_falas_seguidas() {
        let falas = vec![
            fala("João", 10.0, 12.0, "Bom dia."),
            fala("José", 5.0, 8.0, "Começando."),
            fala("João", 13.0, 15.0, "Tudo certo?"),
            fala("João", 40.0, 42.0, "Outra coisa."),
        ];
        let partes = montar(&reg(), falas, "whisper.cpp small-q5_1, na VPS", None, &fuso());
        assert_eq!(partes, [concat!(
            "# Ata da chamada em #geral\n\n",
            "19/12/2026, 10:00–10:10 · Participantes que falaram: José, João\n\n",
            "> Transcrição automática (whisper.cpp small-q5_1, na VPS), ligada por José. ",
            "Pode ter erros; confira o que for importante.\n\n",
            "\n**10:00:05 · José:** Começando.\n",
            "\n**10:00:10 · João:** Bom dia. Tudo certo?\n",
            "\n**10:00:40 · João:** Outra coisa.\n",
        )]);
    }

    #[test]
    fn sem_falas() {
        let registro = Registro { fim: None, ligada_por: String::new(), ..reg() };
        let [md] = &montar(&registro, Vec::new(), "m", None, &fuso())[..] else { panic!("uma parte só") };
        assert!(md.contains("10:00–10:00 · Participantes que falaram: ninguém falou"), "{md}");
        assert!(md.contains("ligada por alguém"), "{md}");
        assert!(md.ends_with("\n\n_Nenhuma fala reconhecida._\n"), "{md}");
    }

    #[test]
    fn divide_em_partes_quando_passa_do_limite() {
        let texto = "palavra ".repeat(200);
        let falas = (0..300).map(|i| fala(if i % 2 == 0 { "B" } else { "A" }, f64::from(i * 10), f64::from(i * 10 + 5), &texto));
        let resumo = Resumo { texto: "Falaram muito.\n\n### Decisões\n- Nenhuma.".into(), modelo: "qwen".into() };
        let partes = montar(&reg(), falas.collect(), "m", Some(&resumo), &fuso());
        assert!(partes.len() > 1);
        assert!(partes.iter().all(|p| p.len() <= ARTEFATO_MAX));
        assert!(partes[0].starts_with("# Ata da chamada em #geral\n"));
        assert!(partes[1].starts_with("# Ata (parte 2) da chamada em #geral\n"));
        let comeco = "importante.\n\n## Resumo\n\nFalaram muito.\n\n### Decisões\n- Nenhuma.\n\n_Resumo automático (qwen).";
        assert!(partes[0].contains(comeco) && partes[0].contains("\n\n## Transcrição\n\n**10:00:00 · B:**"), "{}", &partes[0][..600]);
        assert!(!partes[1].contains("## Resumo"));
        assert_eq!(partes.iter().map(|p| p.matches("· A:**").count() + p.matches("· B:**").count()).sum::<usize>(), 300);
    }

    #[test]
    fn registro_vai_e_volta_do_disco() {
        let pasta = tempfile::tempdir().unwrap();
        // Como estava em disco numa chamada interrompida: sem fim e com um trecho já fechado.
        let gravado = r#"{"sala": "geral", "inicio": 1797685200.25, "fim": null, "ligada_por": "José",
            "faixas": [{"arquivo": "00-jose-00000.wav", "identidade": "jose", "nome": "José", "inicio": 1797685203.5}]}"#;
        fs::write(pasta.path().join(REGISTRO), gravado).unwrap();
        let registro = Registro::ler(pasta.path()).unwrap();
        assert_eq!((registro.fim, registro.faixas[0].inicio), (None, 1_797_685_203.5));
        registro.gravar(pasta.path()).unwrap();
        let de_novo: serde_json::Value = serde_json::from_slice(&fs::read(pasta.path().join(REGISTRO)).unwrap()).unwrap();
        assert_eq!(de_novo, serde_json::from_str::<serde_json::Value>(gravado).unwrap());
    }
}
