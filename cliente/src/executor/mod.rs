//! Executor local de workflows: roda nesta máquina só o que o dono dela aprovou (docs/PLANO-FLUXOS.md, 5, 6, 11 e 12).
//!
//! Quem pede manda nome, versão, hash esperado e parâmetros, nunca o conteúdo: o que roda vem da loja local, conferido
//! pelo hash. O código do fluxo roda num container sem segredo; a chave do modelo fica aqui fora.

mod agente;
#[cfg(test)]
mod dubles;
mod loja;
mod maquina;
mod pares;
mod pedidos;
mod sandbox;

use std::io::{self, IsTerminal, Write};
use std::process::ExitCode;
use std::time::Duration;
use std::{fmt, fs};

use relay_fluxos::{validar_parametros, Fluxo};
use serde_json::{json, Value};

use crate::relay::{env, segmento, tipar, Relay};
use agente::Claude;
use loja::{bonito, sha256, Loja, Modo};
use maquina::{executar, Meios, Ordem};
use pares::PeloRelay;
use sandbox::Docker;

/// Quanto do relatório dos agentes se guarda, em caracteres.
const RELATORIO_MAX: usize = 20_000;
/// Entre uma consulta ao relay e a seguinte.
const PAUSA: Duration = if cfg!(test) { Duration::from_millis(20) } else { Duration::from_secs(3) };

const AMBIENTE: &str = "\
Ambiente:
  RELAY_EXEC_DIR      loja local (padrão ~/.relay/workflows)
  RELAY_EXEC_REDE     rede Docker com saída filtrada; sem ela, fluxo que pede rede não roda
  RELAY_EXEC_MODELO   modelo do passo `agent` (padrão claude-sonnet-5-5)
  ANTHROPIC_API_KEY   só para o passo `agent`; nunca entra no container";

#[derive(clap::Subcommand)]
#[command(after_help = AMBIENTE)]
pub enum Comando {
    /// Baixa um fluxo do catálogo da sala, confere o hash e guarda na loja local
    Baixar {
        nome: String,
        /// Sem ela, a mais nova
        #[arg(long)]
        versao: Option<i64>,
    },
    /// Mostra um fluxo e o que muda em relação ao aprovado
    Mostrar {
        nome: String,
        #[arg(long)]
        versao: i64,
    },
    /// Aprova uma versão: só o dono, num terminal interativo
    Aprovar {
        nome: String,
        #[arg(long)]
        versao: i64,
        /// Quem pode pedir, separado por vírgula
        #[arg(long)]
        quem: String,
        #[arg(long, value_enum, default_value_t = Modo::Confirm)]
        modo: Modo,
    },
    /// Tira a aprovação de um fluxo
    Revogar { nome: String },
    /// Fluxos aprovados nesta máquina
    Listar,
    /// Põe um repositório na lista que os fluxos podem clonar
    Repo {
        /// Como os fluxos o citam (ex.: joao/landing)
        nome: String,
        /// https://…
        url: String,
    },
    /// Roda agora um fluxo aprovado
    Rodar {
        nome: String,
        /// param=valor; o valor é lido como JSON ou, se não for, como texto
        #[arg(value_parser = ler_param)]
        params: Vec<(String, Value)>,
    },
    /// Atende os pedidos feitos a este agente, um por vez
    Servir,
    /// Confirma um pedido que está esperando você
    Confirmar { pedido: i64 },
    /// Nega um pedido que está esperando você
    Negar { pedido: i64 },
}

/// Por que algo não rodou, em uma frase: vai para a tela do dono ou para a sala.
#[derive(Debug)]
pub struct Recusa(String);

impl fmt::Display for Recusa {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl<E: std::error::Error> From<E> for Recusa {
    fn from(e: E) -> Self {
        Self(e.to_string())
    }
}

fn recusa(motivo: impl Into<String>) -> Recusa {
    Recusa(motivo.into())
}

/// Os primeiros `n` caracteres.
fn comeco(texto: &str, n: usize) -> &str {
    texto.char_indices().nth(n).map_or(texto, |(i, _)| &texto[..i])
}

/// Os últimos `n` caracteres.
fn fim(texto: &str, n: usize) -> &str {
    texto.char_indices().rev().take(n).last().map_or("", |(i, _)| &texto[i..])
}

pub async fn rodar(comando: Comando) -> ExitCode {
    // Interrompido, o trabalho é largado no meio: o container cai e a pasta temporária some.
    let feito = tokio::select! {
        r = fazer(comando) => r,
        () = interrompido() => return ExitCode::from(130),
    };
    match feito {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("recusado: {e}");
            ExitCode::FAILURE
        }
    }
}

async fn fazer(comando: Comando) -> Result<(), Recusa> {
    let loja = Loja::do_ambiente()?;
    let relay = Relay::do_ambiente("executor");
    let sala = env("RELAY_SALA", "geral");
    match comando {
        Comando::Baixar { nome, versao } => {
            let fluxo = baixar(&loja, &relay, &sala, &nome, versao).await?;
            println!("{}@{} guardado: {}", fluxo.nome, fluxo.versao, fluxo.sha256);
        }
        Comando::Mostrar { nome, versao } => {
            revisar(&loja, &baixar(&loja, &relay, &sala, &nome, Some(versao)).await?)?;
        }
        Comando::Aprovar { nome, versao, quem, modo } => {
            let fluxo = baixar(&loja, &relay, &sala, &nome, Some(versao)).await?;
            revisar(&loja, &fluxo)?;
            if !io::stdin().is_terminal() {
                return Err(recusa("aprovar só num terminal interativo, pelo dono"));
            }
            let dica = comeco(&fluxo.sha256, 4);
            let digitado = digitar(&format!("Para aprovar, digite os 8 primeiros caracteres do hash ({dica}…): ")).await?;
            if digitado != comeco(&fluxo.sha256, 8) {
                return Err(recusa("não aprovado"));
            }
            let quem = quem.split(',').map(str::trim).filter(|q| !q.is_empty()).map(str::to_owned).collect();
            let a = loja.aprovar(&fluxo, quem, modo)?;
            println!("aprovado: {}@{} ({}), quem pode pedir: {}", a.name, a.version, a.mode.nome(), a.quem());
        }
        Comando::Revogar { nome } => println!("{}", if loja.revogar(&nome)? { "revogado" } else { "não estava aprovado" }),
        Comando::Listar => {
            for a in loja.aprovados()?.values() {
                println!("{}@{}  {:7}  {}…  {}", a.name, a.version, a.mode.nome(), comeco(&a.sha256, 12), a.quem());
            }
        }
        Comando::Repo { nome, url } => loja.adicionar_repo(&nome, &url)?,
        Comando::Rodar { nome, params } => {
            let aprovado = loja.aprovados()?.remove(&nome).ok_or_else(|| recusa("aprove o fluxo antes de rodar"))?;
            let fluxo = loja.abrir(&aprovado.sha256)?;
            let repos: Vec<String> = loja.repos()?.into_keys().collect();
            let params = validar_parametros(&fluxo, &Value::Object(params.into_iter().collect()), Some(&repos))?;
            let eu = relay.nome.clone();
            let ordem = Ordem { fluxo: &fluxo, params, quem_pediu: &eu, eu: &eu, sala: &sala, cadeia: Vec::new() };
            let dono = async |no: &str| digitar(&format!("aprovar {no}? [s/N] ")).await.is_ok_and(|r| r == "s");
            let meios = Meios { sandbox: Docker::do_ambiente(), agente: Claude::do_ambiente(), pares: PeloRelay(relay), dono };
            let r = executar(&loja, ordem, meios).await?;
            let resumo = json!({
                "result": r.result, "reason": r.reason, "steps": r.steps, "outputs": r.outputs, "audit_file": r.audit_file,
            });
            println!("{resumo:#}");
        }
        Comando::Servir => pedidos::servir(&loja, &relay).await,
        Comando::Confirmar { pedido } => responder(&loja, pedido, "yes")?,
        Comando::Negar { pedido } => responder(&loja, pedido, "no")?,
    }
    Ok(())
}

async fn baixar(loja: &Loja, relay: &Relay, sala: &str, nome: &str, versao: Option<i64>) -> Result<Fluxo, Recusa> {
    #[derive(serde::Deserialize)]
    struct DoCatalogo {
        conteudo: String,
        sha256: String,
        layout: Option<Value>,
    }
    let mut query = vec![("sala", sala.to_owned())];
    query.extend(versao.map(|v| ("versao", v.to_string())));
    let r: DoCatalogo = tipar(relay.get(&format!("/fluxos/{}", segmento(nome)), &query).await?)?;
    if sha256(r.conteudo.as_bytes()) != r.sha256 {
        return Err(recusa("o hash do catálogo não bate com o conteúdo baixado"));
    }
    loja.abrir(&loja.guardar(&r.conteudo, r.layout.as_ref())?)
}

/// O que o dono lê antes de aprovar: o fluxo inteiro, o que mudou, o pior caso e a rede que ele pede.
fn revisar(loja: &Loja, fluxo: &Fluxo) -> Result<(), Recusa> {
    let rede = if fluxo.ambiente.network.is_empty() { "nenhuma".to_owned() } else { fluxo.ambiente.network.join(", ") };
    let texto = format!(
        "{}\n--- diff contra o aprovado ---\n{}\npior caso: {} passos · rede: {rede} · sha256 {}",
        bonito(fluxo), loja.diff_contra_aprovado(fluxo)?, fluxo.pior_caso, fluxo.sha256,
    );
    // Quem lê pode fechar o cano antes do fim (`mostrar … | head`): não é erro.
    let _ = writeln!(io::stdout(), "{texto}");
    Ok(())
}

fn responder(loja: &Loja, pedido: i64, resposta: &str) -> Result<(), Recusa> {
    if !loja.confirmacao(pedido, "pending").exists() {
        return Err(recusa("esse pedido não está esperando confirmação"));
    }
    Ok(fs::write(loja.confirmacao(pedido, resposta), "")?)
}

fn ler_param(texto: &str) -> Result<(String, Value), &'static str> {
    let (nome, valor) = texto.split_once('=').ok_or("use param=valor")?;
    Ok((nome.to_owned(), serde_json::from_str(valor).unwrap_or_else(|_| valor.into())))
}

/// Pergunta no terminal. A leitura fica numa thread solta: presa ao tokio, ela seguraria o Ctrl-C até vir uma linha.
async fn digitar(pergunta: &str) -> Result<String, Recusa> {
    print!("{pergunta}");
    io::stdout().flush()?;
    let (manda, recebe) = tokio::sync::oneshot::channel();
    std::thread::spawn(move || {
        let mut linha = String::new();
        let _ = manda.send(io::stdin().read_line(&mut linha).map(|_| linha));
    });
    Ok(recebe.await??.trim().to_owned())
}

/// Ctrl-C ou, no Unix, o SIGTERM de quem gerencia o serviço.
async fn interrompido() {
    #[cfg(unix)]
    let termino = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => s.recv().await,
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let termino = std::future::pending::<()>();
    tokio::select! {
        Ok(()) = tokio::signal::ctrl_c() => {}
        _ = termino => {}
    }
}
