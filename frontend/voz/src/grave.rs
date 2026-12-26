//! Passa-altas de 80 Hz (Butterworth de 2ª ordem): batida na mesa, ventilador e zumbido da rede, que não são voz e
//! ainda enganariam o nivelador.

use std::f32::consts::{FRAC_1_SQRT_2, TAU};

use crate::TAXA;

const CORTE_HZ: f32 = 80.;

pub struct CortaGrave {
    b: [f32; 3],
    a: [f32; 2],
    z: [f32; 2],
}

impl Default for CortaGrave {
    fn default() -> Self {
        let w = TAU * CORTE_HZ / TAXA as f32;
        let (cos, alfa) = (w.cos(), w.sin() * FRAC_1_SQRT_2);
        let a0 = 1. + alfa;
        let b = (1. + cos) / 2. / a0;
        Self { b: [b, -2. * b, b], a: [-2. * cos / a0, (1. - alfa) / a0], z: [0.; 2] }
    }
}

impl CortaGrave {
    pub fn processar(&mut self, quadro: &mut [f32]) {
        for x in quadro {
            let y = self.b[0] * *x + self.z[0];
            self.z[0] = self.b[1] * *x - self.a[0] * y + self.z[1];
            self.z[1] = self.b[2] * *x - self.a[1] * y;
            *x = y;
        }
    }
}
