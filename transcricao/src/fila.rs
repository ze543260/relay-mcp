//! Da pasta de uma chamada encerrada até a ata publicada na sala: uma por vez, porque o Whisper sozinho já ocupa as CPUs
//! que o serviço pode usar.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use serde_json::json;
use tokio::sync::Notify;
use tracing::{error, info, warn};

use crate::ata::{self, Faixa, Fala, Registro};
use crate::whisper::Transcricao;
use crate::{Escriba, Resultado};

#[derive(Default)]
pub struct Fila {
    pastas: Mutex<VecDeque<PathBuf>>,
    chegou: Notify,
}

impl Fila {
    pub fn acrescentar(&self, pasta: PathBuf) {
        self.pastas().push_back(pasta);
        self.chegou.notify_one();
    }

    /// Quantas esperam, sem contar a que está sendo transcrita.
    pub fn tamanho(&self) -> usize {
        self.pastas().len()
    }

    async fn proxima(&self) -> PathBuf {
        loop {
            if let Some(pasta) = self.pastas().pop_front() {
                return pasta;
            }
            self.chegou.notified().await;
        }
    }

    fn pastas(&self) -> MutexGuard<'_, VecDeque<PathBuf>> {
        self.pastas.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Põe na fila o que a última execução deixou em disco. Pasta sem registro é de uma gravação que não chegou a começar.
pub fn retomar(escriba: &Escriba) -> Resultado<()> {
    let mut pastas = fs::read_dir(&escriba.dados)?.map(|item| Ok(item?.path())).collect::<std::io::Result<Vec<_>>>()?;
    pastas.retain(|p| p.is_dir());
    pastas.sort();
    for pasta in pastas {
        if pasta.join(ata::REGISTRO).exists() {
            info!("retomando {}", pasta.display());
            escriba.fila.acrescentar(pasta);
        } else {
            apagar(&pasta);
        }
    }
    Ok(())
}

/// Atende a fila enquanto o serviço estiver no ar.
pub async fn atender(escriba: &Escriba) {
    loop {
        let pasta = escriba.fila.proxima().await;
        let registro = match Registro::ler(&pasta) {
            Ok(registro) => registro,
            Err(e) => {
                error!("não deu para ler o registro de {}: {e}", pasta.display());
                continue;
            }
        };
        let sala = &registro.sala;
        if let Err(e) = processar(escriba, &pasta, &registro).await {
            error!("{sala}: a ata falhou: {e}. O áudio fica em {} para o próximo início do serviço", pasta.display());
            let texto = "⚠️ A ata desta chamada falhou ao processar. Vou tentar de novo quando o serviço reiniciar.";
            if let Err(e) = escriba.postar("/mensagens", json!({ "sala": sala, "de": "relay", "texto": texto })).await {
                error!("{sala}: também não deu para avisar a sala: {e}");
            }
        }
    }
}

/// Na GPU, se houver uma; no whisper-cli daqui quando ela não dá conta.
async fn transcrever(escriba: &Escriba, sala: &str, faixas: &[&Faixa], audios: &[PathBuf]) -> Resultado<Transcricao> {
    if let Some(gpu) = escriba.gpu.as_ref().filter(|gpu| gpu.compensa(audios)) {
        match gpu.transcrever(faixas, audios).await {
            Ok(transcricao) => return Ok(transcricao),
            Err(e) => warn!("{sala}: sem GPU, vai no whisper-cli: {e}"),
        }
    }
    escriba.motor.transcrever(audios).await
}

async fn processar(escriba: &Escriba, pasta: &Path, registro: &Registro) -> Resultado<()> {
    let comeco = Instant::now();
    let caminho = |faixa: &Faixa| pasta.join(&faixa.arquivo);
    let faixas: Vec<&Faixa> = registro.faixas.iter().filter(|f| caminho(f).exists()).collect();
    let audios: Vec<PathBuf> = faixas.iter().map(|f| caminho(f)).collect();
    let Transcricao { segmentos, motor, resumo } = transcrever(escriba, &registro.sala, &faixas, &audios).await?;
    let mut falas = Vec::new();
    for (faixa, segmentos) in faixas.iter().zip(segmentos) {
        falas.extend(segmentos.into_iter().map(|s| Fala {
            nome: faixa.nome.clone(),
            inicio: faixa.inicio + s.inicio,
            fim: faixa.inicio + s.fim,
            texto: s.texto,
        }));
    }
    let quantas = falas.len();
    let partes = ata::montar(registro, falas, &motor, resumo.as_ref(), &escriba.fuso);
    let titulo = format!("Ata da chamada {}", ata::hora(registro.inicio, "%d/%m %H:%M", &escriba.fuso));
    for (i, conteudo) in partes.iter().enumerate() {
        let titulo = if partes.len() > 1 { format!("{titulo} ({}/{})", i + 1, partes.len()) } else { titulo.clone() };
        let artefato = json!({
            "sala": registro.sala, "tipo": "markdown", "conteudo": conteudo, "de": "transcricao", "titulo": titulo,
        });
        escriba.postar("/artefatos", artefato).await?;
    }
    apagar(pasta);
    let segundos = comeco.elapsed().as_secs();
    info!("{}: ata publicada ({quantas} falas, {} parte(s), {motor}) em {segundos} s", registro.sala, partes.len());
    Ok(())
}

fn apagar(pasta: &Path) {
    if let Err(e) = fs::remove_dir_all(pasta) {
        warn!("não deu para apagar {}: {e}", pasta.display());
    }
}
