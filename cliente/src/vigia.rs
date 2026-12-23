//! Imprime uma linha por mensagem nova em qualquer sala (canal de reunião também), para um agente vigiar: cada linha é um
//! aviso. Começa do fim de cada sala, sem repetir o histórico, e ignora as próprias mensagens.
//!
//! Ambiente, além do comum (`RELAY_NOME` é quem vigia):
//! - `RELAY_GATILHOS` (opcional, `claude-jose,lume`): só avisa menção a esses nomes, o "Vez de @…" das reuniões e privada
//!   para eles. O resto fica para ler sob demanda, sem gastar tokens.
//! - `RELAY_SEMPRE` (opcional, `jose,jose-app`): mensagem dessas pessoas avisa sempre.

use std::collections::HashMap;
use std::io::{self, Write};
use std::ops::ControlFlow;
use std::process::ExitCode;
use std::time::Duration;

use serde::Deserialize;

use crate::relay::{env, tipar, ErroRelay, Mensagem, Relay};

const INTERVALO: Duration = Duration::from_secs(3);
const TEXTO_MAX: usize = 240;

#[derive(Deserialize)]
struct Sala {
    sala: String,
    ultimo_id: Option<i64>,
}

struct Filtro {
    eu: String,
    gatilhos: Vec<String>,
    sempre: Vec<String>,
}

pub async fn rodar() -> ExitCode {
    let relay = Relay::do_ambiente("vigia");
    let filtro = Filtro {
        eu: relay.nome.clone(),
        gatilhos: nomes(&env("RELAY_GATILHOS", "")),
        sempre: nomes(&env("RELAY_SEMPRE", "")),
    };
    let mut vistos: HashMap<String, i64> = match salas(&relay).await {
        Ok(salas) => salas.into_iter().map(|s| (s.sala, s.ultimo_id.unwrap_or(0))).collect(),
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::FAILURE;
        }
    };
    eprintln!("vigiando {} salas", vistos.len());
    loop {
        match olhar(&relay, &filtro, &mut vistos).await {
            Ok(ControlFlow::Continue(())) => {}
            Ok(ControlFlow::Break(())) => return ExitCode::SUCCESS,
            Err(e) => eprintln!("{e}"),
        }
        tokio::time::sleep(INTERVALO).await;
    }
}

async fn salas(relay: &Relay) -> Result<Vec<Sala>, ErroRelay> {
    tipar(relay.get("/salas", &[]).await?)
}

/// Uma volta por todas as salas, avisando o que chegou desde a anterior. `Break`: ninguém mais lê a saída.
async fn olhar(relay: &Relay, filtro: &Filtro, vistos: &mut HashMap<String, i64>) -> Result<ControlFlow<()>, ErroRelay> {
    for Sala { sala, ultimo_id } in salas(relay).await? {
        let (antes, ultimo) = (vistos.get(&sala).copied().unwrap_or(0), ultimo_id.unwrap_or(0));
        if ultimo <= antes {
            continue;
        }
        let query = [("sala", sala.clone()), ("depois", antes.to_string()), ("eu", relay.nome.clone()), ("todas", "1".into())];
        let novas: Vec<Mensagem> = tipar(relay.get("/mensagens", &query).await?)?;
        for m in novas.iter().filter(|m| filtro.importa(m)) {
            if avisar(&linha(&sala, m)).is_err() {
                return Ok(ControlFlow::Break(()));
            }
        }
        // O último da sala pode ser uma privada entre outros, que não vem na lista.
        vistos.insert(sala, novas.iter().map(|m| m.id).fold(ultimo, i64::max));
    }
    Ok(ControlFlow::Continue(()))
}

/// Descarrega a cada linha: quem lê é outro programa, esperando do outro lado do pipe.
fn avisar(linha: &str) -> io::Result<()> {
    let mut saida = io::stdout().lock();
    writeln!(saida, "{linha}")?;
    saida.flush()
}

fn linha(sala: &str, m: &Mensagem) -> String {
    let texto = m.texto.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("#{sala} [{}] {}: {texto:.TEXTO_MAX$}", m.id, m.remetente())
}

/// `"Lume, claude-jose"` → `["lume", "claude-jose"]`.
fn nomes(lista: &str) -> Vec<String> {
    lista.split(',').map(|n| n.trim().to_lowercase()).filter(|n| !n.is_empty()).collect()
}

impl Filtro {
    /// Sem gatilhos, tudo dos outros importa. Com eles, só o que é comigo ou de quem está em `sempre`.
    fn importa(&self, m: &Mensagem) -> bool {
        if m.de == self.eu {
            return false;
        }
        if self.gatilhos.is_empty() || self.sempre.contains(&m.de.to_lowercase()) {
            return true;
        }
        let (para, texto) = (m.para.as_deref().unwrap_or_default().to_lowercase(), m.texto.to_lowercase());
        self.gatilhos.iter().any(|g| *g == para || texto.contains(&format!("@{g}")))
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn mensagem(de: &str, para: Option<&str>, texto: &str) -> Mensagem {
        Mensagem { id: 41, de: de.into(), para: para.map(str::to_owned), texto: texto.into(), anexos: Vec::new() }
    }

    fn filtro(gatilhos: &str, sempre: &str) -> Filtro {
        Filtro { eu: "claude-jose".into(), gatilhos: nomes(gatilhos), sempre: nomes(sempre) }
    }

    #[test]
    fn sem_gatilhos_tudo_dos_outros_importa() {
        let f = filtro(" , ", "");
        assert!(f.importa(&mensagem("ana", None, "bom dia")));
        assert!(!f.importa(&mensagem("claude-jose", None, "falei eu")));
    }

    #[test]
    fn com_gatilhos_so_o_que_e_comigo() {
        let f = filtro("Claude-Jose, lume", "Jose");
        assert!(f.importa(&mensagem("ana", None, "e aí, @LUME?")));
        assert!(f.importa(&mensagem("relay", None, "Vez de @claude-jose")));
        assert!(f.importa(&mensagem("ana", Some("Lume"), "oi")));
        assert!(f.importa(&mensagem("jose", None, "bom dia")));
        assert!(!f.importa(&mensagem("ana", None, "o lume falou")));
        assert!(!f.importa(&mensagem("ana", Some("bia"), "oi")));
        assert!(!f.importa(&mensagem("claude-jose", None, "@lume")));
    }

    #[test]
    fn aviso_em_uma_linha_so() {
        let m = mensagem("ana", Some("lume"), "olha:\n\n  - um\t- dois ");
        assert_eq!(linha("dev", &m), "#dev [41] ana → lume: olha: - um - dois");
        let longa = linha("dev", &mensagem("ana", None, &"é ".repeat(300)));
        assert_eq!(longa, format!("#dev [41] ana: {}", "é ".repeat(120)));
    }
}
