//! Nivelamento da voz: um ganho lento leva quem fala baixo ou longe ao mesmo volume dos outros, um compressor segura
//! as subidas dentro da frase e um limitador impede o estouro.
//!
//! O ganho só anda enquanto há fala: na pausa ele fica parado, então o fundo não "respira" entre as frases. Ele entra
//! antes do supressor de ruído, que toma por ruído a voz que chega baixa demais; o resto vem depois.

use crate::QUADRO;

/// Volume da fala depois de nivelada (RMS, dBFS).
const ALVO_DB: f32 = -18.;
/// A medida é a média em dB, que segue depressa quem troca de lugar com o microfone, mas fica abaixo do RMS da fala
/// (as consoantes puxam para baixo). Isto é a diferença.
const MEDIA_ABAIXO_DB: f32 = 4.5;
const GANHO_MIN_DB: f32 = -15.;
const GANHO_MAX_DB: f32 = 24.;
/// Onde o ruído de fundo pode chegar por causa do ganho, quando ninguém o tirou antes.
const FUNDO_MAX_DB: f32 = -45.;

/// Abaixo disto (já com o ganho) nunca é fala.
const FALA_MIN_DB: f32 = -52.;
/// Quanto a fala passa do ruído de fundo.
const FALA_SOBRE_FUNDO_DB: f32 = 9.;
/// Voz muito mais baixa que a de costume conta pouco: costuma ser o eco que sobrou do alto-falante ou alguém ao longe,
/// e não pode puxar o ganho para cima.
const LONGE_DB: f32 = 18.;
const PESO_LONGE: f32 = 0.1;

/// A média cobre os últimos 2 s de fala. Começa num palpite que pesa 0,1 s.
const MEMORIA: f32 = 200.;
const PALPITE_DB: f32 = -32.;
const PESO_PALPITE: f32 = 10.;
const GANHO_INICIAL_DB: f32 = 6.;

// Passo do ganho por quadro de 10 ms. No primeiro segundo de fala ele corre, para a chamada já começar certa.
const SOBE_DB: f32 = 0.08;
const DESCE_DB: f32 = 0.2;
const COMECO_DB: f32 = 0.35;
const COMECO: f32 = 110.;

const COMPRESSOR_DB: f32 = ALVO_DB + 5.;
const RAZAO: f32 = 3.;
const TETO: f32 = 0.84; // -1,5 dBFS

/// O compressor e o limitador andam em blocos de 0,5 ms.
const BLOCO: usize = 24;
const BLOCOS: usize = QUADRO / BLOCO;
/// Coeficientes por bloco: sobe em 5 ms, solta em 150 ms (compressor) e 60 ms (limitador).
const ATAQUE: f32 = 0.095;
const SOLTURA: f32 = 0.0033;
const SOLTURA_LIMITADOR: f32 = 0.0083;

pub struct Nivelador {
    /// Média da fala na entrada, em dB.
    fala_db: f32,
    /// Quantos quadros a média já viu, até `MEMORIA`.
    ouvidos: f32,
    fundo_db: f32,
    ganho_db: f32,
    /// Ganho lento no fim do quadro anterior, de onde este continua sem degrau.
    lento: f32,
    /// Potência que o compressor enxerga.
    envelope: f32,
    limite: f32,
    /// Idem `lento`, do compressor com o limitador.
    ultimo: f32,
}

impl Default for Nivelador {
    fn default() -> Self {
        Self {
            fala_db: PALPITE_DB,
            ouvidos: PESO_PALPITE,
            fundo_db: -70.,
            ganho_db: GANHO_INICIAL_DB,
            lento: amplitude(GANHO_INICIAL_DB),
            envelope: 0.,
            limite: 1.,
            ultimo: 1.,
        }
    }
}

fn db(potencia: f32) -> f32 {
    10. * (potencia + 1e-12).log10()
}

fn amplitude(db: f32) -> f32 {
    10f32.powf(db / 20.)
}

fn media_quadrada(x: &[f32]) -> f32 {
    x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32
}

impl Nivelador {
    /// Antes do supressor: o ganho lento, que põe a voz no volume certo.
    pub fn aproximar(&mut self, quadro: &mut [f32; QUADRO]) {
        let passo = (amplitude(self.ganho_db) - self.lento) / QUADRO as f32;
        for x in quadro {
            self.lento += passo;
            *x *= self.lento;
        }
    }

    /// Depois do supressor: mede a fala, comprime e limita. `snr` é o quanto ele acha que há de voz sobre o ruído neste
    /// quadro, em dB.
    pub fn assentar(&mut self, quadro: &mut [f32; QUADRO], snr: Option<f32>) {
        self.medir(db(media_quadrada(quadro)), snr);

        // Um ganho por bloco: o do compressor × o que o limitador pede para o pico caber.
        let mut ganhos = [0f32; BLOCOS];
        let mut pedidos = [1f32; BLOCOS];
        for (i, bloco) in quadro.chunks_exact(BLOCO).enumerate() {
            let p = media_quadrada(bloco);
            self.envelope += (p - self.envelope) * if p > self.envelope { ATAQUE } else { SOLTURA };
            let excesso = (db(self.envelope) - COMPRESSOR_DB).max(0.);
            ganhos[i] = amplitude(-excesso * (1. - 1. / RAZAO));
            let pico = bloco.iter().fold(0f32, |m, x| m.max(x.abs())) * ganhos[i];
            pedidos[i] = if pico > TETO { TETO / pico } else { 1. };
        }
        // O quadro inteiro já é conhecido, então a queda começa um bloco antes do pico.
        for i in 0..BLOCOS {
            let pedido = pedidos[i].min(*pedidos.get(i + 1).unwrap_or(&1.));
            self.limite = pedido.min(self.limite + (1. - self.limite) * SOLTURA_LIMITADOR);
            ganhos[i] *= self.limite;
        }

        for (bloco, alvo) in quadro.chunks_exact_mut(BLOCO).zip(ganhos) {
            let passo = (alvo - self.ultimo) / BLOCO as f32;
            for x in bloco {
                self.ultimo += passo;
                *x = (*x * self.ultimo).clamp(-TETO, TETO);
            }
            self.ultimo = alvo;
        }
    }

    /// `saida_db`: o volume do quadro, já com o ganho lento.
    fn medir(&mut self, saida_db: f32, snr: Option<f32>) {
        let nivel = saida_db - self.ganho_db;
        // O fundo desce depressa e sobe devagar (2 dB/s): segue o ventilador que ligou, não a frase comprida.
        self.fundo_db += if nivel < self.fundo_db { (nivel - self.fundo_db) * 0.2 } else { 0.02 };
        self.fundo_db = self.fundo_db.clamp(-90., -40.);

        let fala = saida_db > FALA_MIN_DB && nivel > self.fundo_db + FALA_SOBRE_FUNDO_DB && snr.is_none_or(|s| s > 0.);
        if !fala {
            return;
        }
        let peso = if nivel < self.fala_db - LONGE_DB { PESO_LONGE } else { 1. };
        self.ouvidos = (self.ouvidos + peso).min(MEMORIA);
        self.fala_db += peso * (nivel - self.fala_db) / self.ouvidos;

        let teto = GANHO_MAX_DB.min((FUNDO_MAX_DB - self.fundo_db).max(0.));
        let falta = (ALVO_DB - MEDIA_ABAIXO_DB - self.fala_db).clamp(GANHO_MIN_DB, teto) - self.ganho_db;
        let comeco = self.ouvidos < COMECO;
        self.ganho_db += falta.clamp(if comeco { -COMECO_DB } else { -DESCE_DB }, if comeco { COMECO_DB } else { SOBE_DB });
    }
}
