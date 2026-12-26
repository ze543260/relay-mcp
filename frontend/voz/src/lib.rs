//! Voz do microfone nas chamadas do web, em quadros de 10 ms (480 amostras, mono, 48 kHz):
//! corta o grave → aproxima o volume → tira o ruído (DeepFilterNet3) → comprime e limita. O ruído e o nivelamento são
//! opcionais, cada um por si.
//!
//! No navegador roda dentro de um AudioWorklet, sem wasm-bindgen: as funções `extern "C"` do fim são a interface toda.

mod grave;
mod nivelador;

use anyhow::Result;
use df::tract::{DfParams, DfTract, RuntimeParams};
use ndarray::{ArrayView2, ArrayViewMut2};

use grave::CortaGrave;
use nivelador::Nivelador;

pub const TAXA: usize = 48_000;
pub const QUADRO: usize = 480;

/// Quanto o ruído pode cair, em dB. Um fundo quase inaudível soa mais natural do que o silêncio digital entre as
/// palavras, e poupa a voz quando o modelo erra.
const ATENUACAO_DB: f32 = 40.;

/// Fora desta faixa o modelo pula etapas. São os limites do programa oficial; os padrões da biblioteca (-10, 30 e 20)
/// pulam a segunda etapa no meio da fala.
const SNR_MIN_DB: f32 = -15.;
const SNR_MAX_DB: f32 = 35.;

pub struct Voz {
    grave: CortaGrave,
    ruido: Option<DfTract>,
    nivelador: Option<Nivelador>,
    entrada: [f32; QUADRO],
    quadro: [f32; QUADRO],
}

impl Voz {
    /// `modelo`: o `DeepFilterNet3_onnx.tar.gz`; sem ele o ruído fica como veio.
    pub fn nova(modelo: Option<&[u8]>, nivelar: bool) -> Result<Self> {
        let ruido = modelo
            .map(|m| {
                let ajustes = RuntimeParams::default().with_atten_lim(ATENUACAO_DB).with_thresholds(SNR_MIN_DB, SNR_MAX_DB, SNR_MAX_DB);
                DfTract::new(DfParams::from_bytes(m)?, &ajustes)
            })
            .transpose()?;
        if let Some(r) = &ruido {
            anyhow::ensure!(r.hop_size == QUADRO && r.sr == TAXA, "modelo com outro tamanho de quadro ou taxa");
        }
        Ok(Self {
            grave: CortaGrave::default(),
            ruido,
            nivelador: nivelar.then(Nivelador::default),
            entrada: [0.; QUADRO],
            quadro: [0.; QUADRO],
        })
    }

    /// O quadro a tratar; `processar` devolve o resultado no mesmo lugar.
    pub fn quadro(&mut self) -> &mut [f32; QUADRO] {
        &mut self.quadro
    }

    pub fn processar(&mut self) -> Result<()> {
        self.grave.processar(&mut self.quadro);
        if let Some(n) = &mut self.nivelador {
            n.aproximar(&mut self.quadro);
        }
        let mut snr = None;
        if let Some(r) = &mut self.ruido {
            self.entrada = self.quadro;
            snr = Some(r.process(
                ArrayView2::from_shape((1, QUADRO), &self.entrada)?,
                ArrayViewMut2::from_shape((1, QUADRO), &mut self.quadro)?,
            )?);
        }
        if let Some(n) = &mut self.nivelador {
            n.assentar(&mut self.quadro, snr);
        }
        Ok(())
    }
}

/// Memória para o JS escrever o modelo; `criar` fica com ela e libera.
#[unsafe(no_mangle)]
pub extern "C" fn reservar(bytes: usize) -> *mut u8 {
    Box::into_raw(vec![0u8; bytes].into_boxed_slice()).cast()
}

/// Nulo se o modelo não abrir.
///
/// # Safety
/// `modelo` vem de `reservar(bytes)` e não é usado depois; com `bytes` zero, é ignorado.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn criar(modelo: *mut u8, bytes: usize, nivelar: bool) -> *mut Voz {
    let modelo = (bytes > 0).then(|| unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(modelo, bytes)) });
    Voz::nova(modelo.as_deref(), nivelar).map_or(std::ptr::null_mut(), |v| Box::into_raw(Box::new(v)))
}

/// # Safety
/// `voz` vem de `criar` e não é nulo.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn quadro(voz: *mut Voz) -> *mut f32 {
    unsafe { (*voz).quadro.as_mut_ptr() }
}

/// Falso se o modelo falhou neste quadro.
///
/// # Safety
/// `voz` vem de `criar` e não é nulo.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn processar(voz: *mut Voz) -> bool {
    unsafe { (*voz).processar().is_ok() }
}

#[cfg(target_arch = "wasm32")]
fn sem_acaso(_: &mut [u8]) -> Result<(), getrandom::Error> {
    Err(getrandom::Error::UNSUPPORTED)
}
#[cfg(target_arch = "wasm32")]
getrandom::register_custom_getrandom!(sem_acaso);
