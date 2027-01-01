//! Limite de taxa por identidade (token bucket): uma rajada e depois um ritmo constante.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use axum::http::StatusCode;

use crate::erro::{ErroHttp, Resultado};

pub struct Balde {
    capacidade: f64,
    por_segundo: f64,
    estado: Mutex<HashMap<String, (f64, Instant)>>,
}

/// Mensagens, anexos, artefatos e fluxos: rajada de 10, depois 30 por minuto.
pub static ENVIOS: LazyLock<Balde> = LazyLock::new(|| Balde::novo(10.0, 0.5));
/// Fatos da memória: rajada de 20, depois 20 por minuto.
pub static FATOS: LazyLock<Balde> = LazyLock::new(|| Balde::novo(20.0, 1.0 / 3.0));
/// Transcrições de áudio: rajada de 10, depois 10 por minuto.
pub static AUDIOS: LazyLock<Balde> = LazyLock::new(|| Balde::novo(10.0, 10.0 / 60.0));

impl Balde {
    pub fn novo(capacidade: f64, por_segundo: f64) -> Self {
        Self { capacidade, por_segundo, estado: Mutex::new(HashMap::new()) }
    }

    /// `None` se pode; senão, segundos até poder.
    pub fn consumir(&self, chave: &str) -> Option<u64> {
        let agora = Instant::now();
        let mut e = self.estado.lock().unwrap_or_else(|x| x.into_inner());
        let (fichas, antes) = e.get(chave).copied().unwrap_or((self.capacidade, agora));
        let fichas = (fichas + agora.duration_since(antes).as_secs_f64() * self.por_segundo).min(self.capacidade);
        if fichas >= 1.0 {
            e.insert(chave.to_owned(), (fichas - 1.0, agora));
            return None;
        }
        e.insert(chave.to_owned(), (fichas, agora));
        Some(((1.0 - fichas) / self.por_segundo + 0.999).floor().max(1.0) as u64)
    }

    /// Gasta uma ficha ou devolve 429 `limite_excedido` com `Retry-After`.
    pub fn gastar(&self, chave: &str, detalhe: &str) -> Resultado<()> {
        match self.consumir(chave) {
            None => Ok(()),
            Some(s) => Err(ErroHttp::novo(StatusCode::TOO_MANY_REQUESTS, "limite_excedido", detalhe).tentar_em(s)),
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn balde_limita_rajada() {
        let b = Balde::novo(10.0, 0.5);
        for _ in 0..10 {
            assert!(b.consumir("x").is_none());
        }
        assert_eq!(b.consumir("x"), Some(2));
        assert!(b.consumir("y").is_none());
    }
}
