//! Corte do microfone de uma pessoa em trechos de fala, pela energia do sinal.
//!
//! Cada trecho guarda o horário em que começou: a ata intercala as falas na ordem real, e um trecho nunca junta frases
//! ditas com outras pessoas falando no meio. O navegador já manda o áudio com supressão de ruído, então silêncio é
//! quase zero.

use std::collections::VecDeque;
use std::path::Path;

/// O que o Whisper espera: 16 kHz, um canal.
pub const TAXA: u32 = 16_000;
/// Silêncio que fecha um trecho.
const PAUSA: usize = amostras(800);
/// Áudio antes da voz que entra no trecho (começo da primeira sílaba).
const ANTES: usize = amostras(300);
/// O Whisper trabalha em janelas de 30 s.
const TRECHO_MAX: usize = amostras(28_000);
/// Com menos voz que isto é estalo, tosse ou clique: não vale a pena transcrever.
const VOZ_MIN: usize = amostras(250);

const fn amostras(ms: usize) -> usize {
    ms * TAXA as usize / 1000
}

fn segundos(amostras: usize) -> f64 {
    amostras as f64 / f64::from(TAXA)
}

#[derive(Debug)]
pub struct Trecho {
    /// Segundos desde a época, na primeira amostra.
    pub inicio: f64,
    pub audio: Vec<i16>,
}

impl Trecho {
    pub fn gravar(&self, arquivo: &Path) -> hound::Result<()> {
        let sample_format = hound::SampleFormat::Int;
        let formato = hound::WavSpec { channels: 1, sample_rate: TAXA, bits_per_sample: 16, sample_format };
        let mut wav = hound::WavWriter::create(arquivo, formato)?;
        for amostra in &self.audio {
            wav.write_sample(*amostra)?;
        }
        wav.finalize()
    }
}

/// Trecho em andamento; `voz` e `silencio` em amostras.
struct Aberto {
    trecho: Trecho,
    voz: usize,
    /// Desde a última voz.
    silencio: usize,
}

pub struct Cortador {
    /// RMS acima disto é voz.
    limiar: f64,
    aberto: Option<Aberto>,
    antes: VecDeque<i16>,
    ultimo: f64,
}

impl Cortador {
    pub fn novo(limiar: f64) -> Self {
        Self { limiar, aberto: None, antes: VecDeque::new(), ultimo: 0.0 }
    }

    /// Recebe um pedaço de áudio que terminou em `agora` (segundos desde a época). Devolve o trecho que isso fechou.
    pub fn escrever(&mut self, pcm: &[i16], agora: f64) -> Option<Trecho> {
        // Parou de chegar áudio no meio de um trecho: o que vem agora é outra fala.
        let interrompido = agora - self.ultimo > segundos(PAUSA + pcm.len());
        let fechado = if interrompido { self.fechar() } else { None };
        self.ultimo = agora;
        let voz = rms(pcm) > self.limiar;
        if let Some(a) = &mut self.aberto {
            a.trecho.audio.extend_from_slice(pcm);
            if voz {
                a.voz += pcm.len();
                a.silencio = 0;
            } else {
                a.silencio += pcm.len();
            }
            let acabou = a.silencio >= PAUSA || a.trecho.audio.len() >= TRECHO_MAX;
            return if acabou { self.fechar() } else { None };
        }
        self.antes.extend(pcm);
        self.antes.drain(..self.antes.len().saturating_sub(ANTES));
        if voz {
            let audio: Vec<i16> = self.antes.drain(..).collect();
            let trecho = Trecho { inicio: agora - segundos(audio.len()), audio };
            self.aberto = Some(Aberto { trecho, voz: pcm.len(), silencio: 0 });
        }
        fechado
    }

    /// Fecha o trecho em andamento, se houver um com voz que chegue.
    pub fn fechar(&mut self) -> Option<Trecho> {
        self.aberto.take().filter(|a| a.voz >= VOZ_MIN).map(|a| a.trecho)
    }
}

fn rms(pcm: &[i16]) -> f64 {
    let soma: f64 = pcm.iter().map(|&a| f64::from(a).powi(2)).sum();
    (soma / pcm.len().max(1) as f64).sqrt()
}

#[cfg(test)]
mod testes {
    use super::*;

    const T0: f64 = 1_766_000_000.0;

    /// Um microfone que manda quadros de 10 ms, como o LiveKit; `agora` anda junto com o áudio.
    struct Microfone {
        cortador: Cortador,
        agora: f64,
        trechos: Vec<Trecho>,
    }

    impl Microfone {
        fn novo() -> Self {
            Self { cortador: Cortador::novo(300.0), agora: T0, trechos: Vec::new() }
        }

        fn manda(&mut self, ms: usize, amplitude: i16) -> &mut Self {
            for _ in 0..ms / 10 {
                self.agora += 0.01;
                self.trechos.extend(self.cortador.escrever(&[amplitude; amostras(10)], self.agora));
            }
            self
        }

        fn fala(&mut self, ms: usize) -> &mut Self {
            self.manda(ms, 2000)
        }

        fn cala(&mut self, ms: usize) -> &mut Self {
            self.manda(ms, 0)
        }

        /// (início em relação a T0, duração), em ms.
        fn tempos(&self) -> Vec<(i64, usize)> {
            let ms = |s: f64| ((s - T0) * 1000.0).round() as i64;
            self.trechos.iter().map(|t| (ms(t.inicio), t.audio.len() / amostras(1))).collect()
        }
    }

    #[test]
    fn pausa_longa_separa_e_pausa_curta_nao() {
        let mut m = Microfone::novo();
        m.cala(1000).fala(500).cala(400).fala(500).cala(900).fala(600).cala(800);
        // O primeiro começa 290 ms antes da voz (os 300 ms incluem o quadro que a abriu) e leva a pausa junto. O segundo
        // só tem 100 ms para trás: o resto do silêncio já está no fim do primeiro.
        assert_eq!(m.tempos(), [(710, 290 + 500 + 400 + 500 + 800), (3200, 100 + 600 + 800)]);
    }

    #[test]
    fn o_trecho_guarda_o_comeco_da_primeira_silaba() {
        let mut m = Microfone::novo();
        m.manda(200, 100).fala(300).cala(800);
        let audio = &m.trechos[0].audio;
        assert!(audio[..amostras(200)].iter().all(|a| *a == 100), "o que veio logo antes da voz entra");
        assert_eq!(audio[amostras(200)], 2000);
    }

    #[test]
    fn estalo_curto_nao_vira_trecho() {
        let mut m = Microfone::novo();
        m.fala(240).cala(1000);
        assert!(m.trechos.is_empty());
        m.fala(250).cala(1000);
        assert_eq!(m.trechos.len(), 1);
    }

    #[test]
    fn fala_sem_pausa_e_cortada_antes_da_janela_do_whisper() {
        let mut m = Microfone::novo();
        m.fala(60_000);
        assert_eq!(m.tempos(), [(0, 28_000), (28_000, 28_000)]);
        assert_eq!(m.cortador.fechar().map(|t| t.audio.len()), Some(amostras(4000)), "o resto sai no fim da chamada");
        assert!(m.cortador.fechar().is_none());
    }

    #[test]
    fn microfone_que_para_de_mandar_audio_nao_emenda_as_falas() {
        let mut m = Microfone::novo();
        m.fala(500);
        m.agora += 5.0;
        m.fala(500).cala(800);
        assert_eq!(m.tempos(), [(0, 500), (5500, 500 + 800)]);
    }

    #[test]
    fn wav_de_16_khz_mono() {
        let pasta = tempfile::tempdir().unwrap();
        let arquivo = pasta.path().join("a.wav");
        Trecho { inicio: T0, audio: vec![1, -2, 3] }.gravar(&arquivo).unwrap();
        let mut wav = hound::WavReader::open(&arquivo).unwrap();
        assert_eq!((wav.spec().channels, wav.spec().sample_rate, wav.spec().bits_per_sample), (1, 16_000, 16));
        assert_eq!(wav.samples::<i16>().map(Result::unwrap).collect::<Vec<_>>(), [1, -2, 3]);
    }
}
