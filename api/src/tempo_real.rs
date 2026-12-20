//! O que acorda long-poll e SSE (docs/PLANO-FASE0.md, seção 6.3).
//!
//! - `versao`: contador num `watch`. Quem espera guarda a versão, lê o banco e, se não achou nada, espera a versão
//!   mudar (com teto). Sem corrida: se algo mudou entre a leitura e a espera, `changed()` volta na hora.
//! - O próprio Rust sobe a versão depois de escrever (`avisar`). O que o Python escreve (avisos do sistema, tarefas,
//!   reuniões, fatos) chega pelo vigia: uma conexão só de leitura olha `PRAGMA data_version` a cada 200 ms; o número
//!   muda quando outra conexão confirma uma escrita.
//! - "Digitando": efêmero, só em memória (como o `DIGITANDO` do Python, que deixa de ser usado depois do corte).
//! - `esperas`: teto de conexões longas abertas (long-poll + SSE), igual ao `RELAY_MAX_ESPERAS` do Python.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};

pub const DIGITANDO_TTL: Duration = Duration::from_secs(6);
const VIGIA_INTERVALO: Duration = Duration::from_millis(200);

pub struct TempoReal {
    versao: watch::Sender<u64>,
    digitando: Mutex<HashMap<String, HashMap<String, Instant>>>,
    esperas: Arc<Semaphore>,
}

impl TempoReal {
    pub fn novo(max_esperas: usize) -> Self {
        Self { versao: watch::channel(0).0, digitando: Mutex::new(HashMap::new()), esperas: Arc::new(Semaphore::new(max_esperas)) }
    }

    pub fn avisar(&self) {
        self.versao.send_modify(|v| *v = v.wrapping_add(1));
    }

    pub fn assinar(&self) -> watch::Receiver<u64> {
        self.versao.subscribe()
    }

    /// `None`: já há conexões longas demais (o pedido responde 503).
    pub fn reservar_espera(&self) -> Option<OwnedSemaphorePermit> {
        self.esperas.clone().try_acquire_owned().ok()
    }

    /// Volta quando a versão muda ou o tempo acaba (o que vier primeiro).
    pub async fn esperar(rx: &mut watch::Receiver<u64>, teto: Duration) {
        let _ = tokio::time::timeout(teto, rx.changed()).await;
    }

    fn com_digitando<T>(&self, f: impl FnOnce(&mut HashMap<String, HashMap<String, Instant>>) -> T) -> T {
        let mut d = self.digitando.lock().unwrap_or_else(|e| e.into_inner());
        f(&mut d)
    }

    pub fn marcar_digitando(&self, sala: &str, nome: &str, parou: bool) {
        self.com_digitando(|d| {
            let nomes = d.entry(sala.to_owned()).or_default();
            if parou {
                nomes.remove(nome);
            } else {
                nomes.insert(nome.to_owned(), Instant::now() + DIGITANDO_TTL);
            }
        });
        self.avisar();
    }

    /// A mensagem chegou: o "digitando" de quem mandou some junto.
    pub fn parou_de_digitar(&self, sala: &str, nome: &str) {
        self.com_digitando(|d| {
            if let Some(nomes) = d.get_mut(sala) {
                nomes.remove(nome);
            }
        });
    }

    /// Quem está digitando agora (já sem os expirados), em ordem.
    pub fn digitando_em(&self, sala: &str) -> Vec<String> {
        let agora = Instant::now();
        self.com_digitando(|d| {
            let Some(nomes) = d.get_mut(sala) else { return Vec::new() };
            nomes.retain(|_, expira| *expira > agora);
            let mut v: Vec<String> = nomes.keys().cloned().collect();
            v.sort();
            v
        })
    }

    /// Quanto falta para o próximo "digitando" expirar (para o SSE acordar a tempo de apagá-lo).
    pub fn proxima_expiracao(&self, sala: &str) -> Option<Duration> {
        let agora = Instant::now();
        self.com_digitando(|d| d.get(sala)?.values().min().map(|t| t.saturating_duration_since(agora)))
    }

    /// Tarefa de fundo: escrita de outra conexão (o Python, ou outra thread daqui) sobe a versão.
    pub fn vigiar(self: &Arc<Self>, db: PathBuf) {
        let eu = Arc::clone(self);
        std::thread::Builder::new()
            .name("vigia-banco".into())
            .spawn(move || {
                let mut ultima: Option<i64> = None;
                let mut con = None;
                loop {
                    std::thread::sleep(VIGIA_INTERVALO);
                    if con.is_none() {
                        con = crate::auth::abrir(&db).map_err(|e| tracing::warn!("vigia: abrir banco: {e}")).ok();
                    }
                    let Some(c) = &con else { continue };
                    match c.query_row("PRAGMA data_version", [], |r| r.get::<_, i64>(0)) {
                        Ok(v) => {
                            if ultima.is_some_and(|u| u != v) {
                                eu.avisar();
                            }
                            ultima = Some(v);
                        }
                        Err(e) => {
                            tracing::warn!("vigia: {e}");
                            con = None;
                        }
                    }
                }
            })
            .expect("thread do vigia");
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn digitando_expira_e_some_ao_mandar() {
        let t = TempoReal::novo(2);
        t.marcar_digitando("geral", "bia", false);
        t.marcar_digitando("geral", "ana", false);
        assert_eq!(t.digitando_em("geral"), vec!["ana", "bia"]);
        assert!(t.proxima_expiracao("geral").unwrap() <= DIGITANDO_TTL);
        t.parou_de_digitar("geral", "ana");
        assert_eq!(t.digitando_em("geral"), vec!["bia"]);
        t.marcar_digitando("geral", "bia", true);
        assert!(t.digitando_em("geral").is_empty());
        assert!(t.digitando_em("outra").is_empty());
    }

    #[test]
    fn teto_de_esperas() {
        let t = TempoReal::novo(1);
        let a = t.reservar_espera();
        assert!(a.is_some());
        assert!(t.reservar_espera().is_none());
        drop(a);
        assert!(t.reservar_espera().is_some());
    }

    #[tokio::test]
    async fn avisar_acorda_quem_espera() {
        let t = Arc::new(TempoReal::novo(1));
        let mut rx = t.assinar();
        let t2 = Arc::clone(&t);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            t2.avisar();
        });
        let inicio = Instant::now();
        TempoReal::esperar(&mut rx, Duration::from_secs(5)).await;
        assert!(inicio.elapsed() < Duration::from_secs(1));
    }
}
