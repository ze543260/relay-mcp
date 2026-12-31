//! Presença automática: o modelo não tem tecla para avisar que está lendo, respondendo ou trabalhando.
//!
//! - "digitando…": quando ele lê uma mensagem que é com ele, aparece na sala até ele responder.
//! - "trabalhando…": usar uma ferramenta do relay já mostra que ele está ativo.
//!
//! Tudo aqui é enfeite: relay fora do ar ou sem essas rotas não atrapalha ferramenta nenhuma.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use reqwest::Method;
use serde_json::{json, Value};
use tokio::time::MissedTickBehavior;

use crate::relay::{Conexao, Mensagem};

/// O relay apaga o "digitando" em 6 s sem renovação.
const PULSO: Duration = Duration::from_secs(4);
const DIGITANDO_MAX: Duration = Duration::from_secs(120);
const TRABALHANDO_CADA: Duration = Duration::from_secs(60);
const TRABALHANDO_DURA_S: u64 = 180;
const TEMPO_AVISO: Duration = Duration::from_secs(5);

#[derive(Clone)]
pub struct Presenca {
    conexao: Conexao,
    /// Sala → até quando mostrar.
    digitando: Arc<Mutex<HashMap<String, Instant>>>,
    trabalhando_em: Arc<Mutex<Option<Instant>>>,
}

impl Presenca {
    pub fn nova(conexao: Conexao) -> Self {
        Self { conexao, digitando: Arc::default(), trabalhando_em: Arc::default() }
    }

    /// Chegaram mensagens nesta sala: se alguma é comigo, começa a digitar.
    pub fn leu(&self, sala: &str, mensagens: &[Mensagem]) {
        if mensagens.iter().any(|m| self.conexao.atual().me_chama(m)) {
            abrir(&self.digitando).insert(sala.to_owned(), Instant::now() + DIGITANDO_MAX);
        }
    }

    pub fn respondeu(&self, sala: &str) {
        abrir(&self.digitando).remove(sala);
    }

    /// Renova o "digitando" das salas ativas, enquanto o programa roda.
    pub async fn pulsar(self) {
        let mut relogio = tokio::time::interval(PULSO);
        relogio.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            relogio.tick().await;
            for sala in self.digitando_agora(Instant::now()) {
                self.avisar(Method::POST, "/digitando", &json!({ "sala": sala, "de": self.conexao.atual().nome })).await;
            }
        }
    }

    fn digitando_agora(&self, agora: Instant) -> Vec<String> {
        let mut salas = abrir(&self.digitando);
        salas.retain(|_, ate| *ate > agora);
        salas.keys().cloned().collect()
    }

    /// Avisa sem segurar a ferramenta que chamou.
    pub fn trabalhando(&self) {
        if !self.hora_de_avisar(Instant::now()) {
            return;
        }
        let eu = self.clone();
        tokio::spawn(async move {
            let corpo = json!({ "atividade": "trabalhando", "dura_s": TRABALHANDO_DURA_S });
            eu.avisar(Method::PUT, "/status/atividade", &corpo).await;
        });
    }

    fn hora_de_avisar(&self, agora: Instant) -> bool {
        let mut ultimo = abrir(&self.trabalhando_em);
        let hora = ultimo.is_none_or(|t| agora.duration_since(t) >= TRABALHANDO_CADA);
        if hora {
            *ultimo = Some(agora);
        }
        hora
    }

    async fn avisar(&self, metodo: Method, caminho: &str, corpo: &Value) {
        let _ = self.conexao.atual().pedir(metodo, caminho, &[], Some(corpo), TEMPO_AVISO).await;
    }
}

fn abrir<T>(trava: &Mutex<T>) -> MutexGuard<'_, T> {
    trava.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod testes {
    use super::*;

    fn presenca() -> Presenca {
        Presenca::nova(Conexao::nova(crate::relay::Relay::de_teste("lume")))
    }

    fn mensagem(de: &str, para: Option<&str>, texto: &str) -> Mensagem {
        Mensagem { id: 1, de: de.into(), para: para.map(str::to_owned), texto: texto.into(), anexos: Vec::new() }
    }

    #[test]
    fn digita_ate_responder_e_por_no_maximo_dois_minutos() {
        let p = presenca();
        p.leu("geral", &[mensagem("ana", None, "bom dia"), mensagem("lume", None, "sou a @lume")]);
        assert!(p.digitando_agora(Instant::now()).is_empty());

        p.leu("geral", &[mensagem("ana", None, "bom dia"), mensagem("ana", None, "@Lume?")]);
        p.leu("dev", &[mensagem("ana", Some("lume"), "oi")]);
        let agora = Instant::now();
        assert_eq!(p.digitando_agora(agora).len(), 2);
        p.respondeu("geral");
        assert_eq!(p.digitando_agora(agora + Duration::from_secs(119)), ["dev"]);
        assert!(p.digitando_agora(agora + DIGITANDO_MAX).is_empty());
    }

    #[test]
    fn trabalhando_no_maximo_uma_vez_por_minuto() {
        let (p, t) = (presenca(), Instant::now());
        assert!(p.hora_de_avisar(t));
        assert!(!p.hora_de_avisar(t + Duration::from_secs(59)));
        assert!(p.hora_de_avisar(t + Duration::from_secs(60)));
        assert!(!p.hora_de_avisar(t + Duration::from_secs(61)));
    }
}
