//! Reconhecimento de fala: o `whisper-cli` (whisper.cpp), chamado como processo.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use serde::Deserialize;
use tokio::process::Command;

use crate::ata::Resumo;
use crate::{env, Resultado};

/// Arquivos por processo: o modelo carrega uma vez por lote.
const LOTE: usize = 200;
const TEMPO_MAX: Duration = Duration::from_secs(6 * 3600);

/// Frases que o Whisper "ouve" em ruído e silêncio (vêm das legendas de vídeo do treino). Fala real assim é rara.
static ALUCINACOES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)^\s*(legendas? (pela comunidade|por) .*|obrigad[oa] por assistir.*|inscreva-se.*|\[?m[úu]sica\]?|",
        r"\(?risos\)?|\.+|tchau\.?|amara\.org.*)\s*$",
    ))
    .expect("regex das alucinações")
});

/// O que sai de um motor de transcrição.
pub struct Transcricao {
    /// Um por arquivo, na ordem do pedido.
    pub segmentos: Vec<Vec<Segmento>>,
    /// Modelo e lugar, como a ata cita.
    pub motor: String,
    pub resumo: Option<Resumo>,
}

/// Uma frase reconhecida, com tempos em segundos desde o início do arquivo.
#[derive(Debug, PartialEq, Deserialize)]
pub struct Segmento {
    pub inicio: f64,
    pub fim: f64,
    pub texto: String,
}

pub struct Whisper {
    binario: String,
    modelo: PathBuf,
    /// Detector de voz (silero), opcional: sem ele o Whisper alucina mais em trechos com ruído.
    vad: Option<PathBuf>,
    threads: u16,
    idioma: String,
    /// Modelo e lugar, como a ata cita.
    pub descricao: String,
}

impl Whisper {
    pub fn do_ambiente() -> Resultado<Self> {
        let pasta = PathBuf::from(env("ESCRIBA_MODELOS", "/modelos"));
        let modelo = pasta.join(env("ESCRIBA_MODELO", "ggml-small-q5_1.bin"));
        if !modelo.exists() {
            return Err(format!("modelo não encontrado: {}", modelo.display()).into());
        }
        let nome = modelo.file_stem().unwrap_or_default().to_string_lossy();
        Ok(Self {
            binario: env("ESCRIBA_WHISPER", "whisper-cli"),
            vad: Some(pasta.join(env("ESCRIBA_VAD", "ggml-silero-v5.1.2.bin"))).filter(|v| v.exists()),
            threads: env("ESCRIBA_THREADS", "3").parse().map_err(|e| format!("ESCRIBA_THREADS: {e}"))?,
            idioma: env("ESCRIBA_IDIOMA", "pt"),
            descricao: format!("whisper.cpp {}, na VPS", nome.strip_prefix("ggml-").unwrap_or(&nome)),
            modelo,
        })
    }

    pub async fn transcrever(&self, wavs: &[PathBuf]) -> Resultado<Transcricao> {
        self.transcrever_com_prompt(wavs, None, None).await
    }

    pub async fn transcrever_com_prompt(&self, wavs: &[PathBuf], prompt: Option<&str>, threads: Option<u16>) -> Resultado<Transcricao> {
        let prompt = prompt.map(limpar_prompt).filter(|p| !p.is_empty());
        for lote in wavs.chunks(LOTE) {
            self.rodar(lote, prompt.as_deref(), threads).await?;
        }
        let segmentos = wavs.iter().map(|w| ler(&saida(w))).collect::<Resultado<_>>()?;
        Ok(Transcricao { segmentos, motor: self.descricao.clone(), resumo: None })
    }

    pub fn threads(&self) -> u16 {
        self.threads
    }

    async fn rodar(&self, lote: &[PathBuf], prompt: Option<&str>, threads: Option<u16>) -> Resultado<()> {
        let mut cmd = Command::new(&self.binario);
        let t = threads.unwrap_or(self.threads).max(1);
        // `-mc 0`: sem o contexto do trecho anterior (menos repetição e alucinação).
        cmd.args(["-l", &self.idioma, "-t", &t.to_string(), "-oj", "-np", "-mc", "0", "-m"]).arg(&self.modelo);
        if let Some(p) = prompt {
            cmd.args(["--prompt", p]);
        }
        if let Some(vad) = &self.vad {
            cmd.args(["--vad", "-vm"]).arg(vad);
        }
        for wav in lote {
            cmd.arg("-f").arg(wav);
        }
        // O texto reconhecido também sai no stdout; no stderr só vêm nomes de arquivo e erros.
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped()).kill_on_drop(true);
        let processo = cmd.spawn().map_err(|e| format!("{}: {e}", self.binario))?;
        let fim = tokio::time::timeout(TEMPO_MAX, processo.wait_with_output()).await.map_err(|_| "o whisper-cli passou de 6 h")??;
        if !fim.status.success() {
            let erros = String::from_utf8_lossy(&fim.stderr);
            let motivo = erros.lines().find(|l| l.starts_with("error:")).unwrap_or("sem motivo");
            return Err(format!("o whisper-cli falhou ({}): {motivo}", fim.status).into());
        }
        Ok(())
    }
}

/// Prompt inicial para o Whisper: uma linha limpa, até 500 caracteres.
pub fn limpar_prompt(prompt: &str) -> String {
    prompt
        .replace(char::is_control, " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(500)
        .collect()
}

/// O texto com espaços simples; `None` se não sobrou fala.
pub fn limpar(texto: &str) -> Option<String> {
    let texto = texto.split_whitespace().collect::<Vec<_>>().join(" ");
    (!texto.is_empty() && !ALUCINACOES.is_match(&texto)).then_some(texto)
}

/// `-oj` sem `-of` grava o resultado ao lado do áudio.
fn saida(wav: &Path) -> PathBuf {
    let mut nome = wav.as_os_str().to_owned();
    nome.push(".json");
    nome.into()
}

#[derive(Deserialize)]
struct Saida {
    #[serde(default)]
    transcription: Vec<Item>,
}

#[derive(Deserialize)]
struct Item {
    #[serde(default)]
    text: String,
    #[serde(default)]
    offsets: Tempos,
}

/// Milissegundos desde o início do arquivo.
#[derive(Deserialize, Default)]
struct Tempos {
    #[serde(default)]
    from: f64,
    #[serde(default)]
    to: f64,
}

fn ler(json: &Path) -> Resultado<Vec<Segmento>> {
    if !json.exists() {
        return Ok(Vec::new());
    }
    // O whisper-cli corta caracteres UTF-8 no meio e não escapa os de controle dentro do JSON.
    let texto = String::from_utf8_lossy(&fs::read(json)?).replace(char::is_control, " ");
    let saida: Saida = serde_json::from_str(&texto).map_err(|e| format!("{}: {e}", json.display()))?;
    let segmentos = saida.transcription.into_iter().filter_map(|item| {
        let texto = limpar(&item.text)?;
        Some(Segmento { inicio: item.offsets.from / 1000.0, fim: item.offsets.to / 1000.0, texto })
    });
    Ok(segmentos.collect())
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn filtro_de_alucinacoes() {
        let lixos = ["Legendas pela comunidade Amara.org", "Obrigado por assistir!", "[Música]", "...", "Inscreva-se no canal"];
        for lixo in lixos {
            assert!(ALUCINACOES.is_match(lixo), "{lixo}");
        }
        for fala in ["Obrigado, João, era isso.", "A música do app quebrou", "Tchau pessoal, até amanhã"] {
            assert!(!ALUCINACOES.is_match(fala), "{fala}");
        }
    }

    #[test]
    fn le_a_saida_do_whisper_cli() {
        let pasta = tempfile::tempdir().unwrap();
        let wav = pasta.path().join("00-jose-00000.wav");
        assert_eq!(ler(&saida(&wav)).unwrap(), [], "sem fala, o arquivo pode nem existir");
        let json = r#"{"systeminfo": "NEON = 1", "transcription": [
            {"timestamps": {"from": "00:00:00,320"},
             "offsets": {"from": 320, "to": 1500}, "text": "  Bom   dia, \"gente\"CORTE ."},
            {"offsets": {"from": 1500, "to": 2000}, "text": " [Música]"}, {"offsets": {"from": 1, "to": 2}, "text": " "}]}"#;
        // Meio caractere UTF-8 e um de controle, como o whisper-cli deixa passar.
        let json: Vec<u8> = json.split("CORTE").map(str::as_bytes).collect::<Vec<_>>().join(&b"\xc3 \x07"[..]);
        fs::write(saida(&wav), json).unwrap();
        let texto = "Bom dia, \"gente\"\u{fffd} .".to_owned();
        assert_eq!(ler(&saida(&wav)).unwrap(), [Segmento { inicio: 0.32, fim: 1.5, texto }]);
    }
}
