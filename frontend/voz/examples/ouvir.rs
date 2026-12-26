//! Passa um WAV mono de 48 kHz pela mesma cadeia das chamadas, para ouvir o antes e o depois:
//! `cargo run --release --example ouvir -- modelo.bin entrada.wav saida.wav [sem-ruido] [sem-nivel]`

use anyhow::{Context, Result};
use voz::{QUADRO, TAXA, Voz};

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [modelo, entrada, saida, opcoes @ ..] = args.as_slice() else { anyhow::bail!("uso: ouvir modelo.bin entrada.wav saida.wav") };
    let sem = |o: &str| opcoes.iter().any(|x| x == o);
    let modelo = std::fs::read(modelo).context("modelo")?;
    let mut voz = Voz::nova((!sem("sem-ruido")).then_some(modelo.as_slice()), !sem("sem-nivel"))?;

    let mut leitor = hound::WavReader::open(entrada)?;
    let spec = leitor.spec();
    anyhow::ensure!(spec.channels == 1 && spec.sample_rate == TAXA as u32, "precisa ser mono, 48 kHz");
    let amostras: Vec<f32> = match spec.sample_format {
        hound::SampleFormat::Float => leitor.samples::<f32>().collect::<Result<_, _>>()?,
        hound::SampleFormat::Int => {
            let cheio = (1i64 << (spec.bits_per_sample - 1)) as f32;
            leitor.samples::<i32>().map(|x| x.map(|x| x as f32 / cheio)).collect::<Result<_, _>>()?
        }
    };

    let float = hound::WavSpec { channels: 1, sample_rate: TAXA as u32, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
    let mut escritor = hound::WavWriter::create(saida, float)?;
    let inicio = std::time::Instant::now();
    for bloco in amostras.chunks_exact(QUADRO) {
        voz.quadro().copy_from_slice(bloco);
        voz.processar()?;
        voz.quadro().iter().try_for_each(|x| escritor.write_sample(*x))?;
    }
    escritor.finalize()?;
    println!("{:.2} ms por quadro de 10 ms", inicio.elapsed().as_secs_f64() * 1e3 / (amostras.len() / QUADRO) as f64);
    Ok(())
}
