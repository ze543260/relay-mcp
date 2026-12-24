//! Executor local de workflows: roda nesta máquina só o que o dono dela aprovou (docs/PLANO-FLUXOS.md, 5, 6, 11 e 12).
//!
//! Quem pede manda nome, versão, hash esperado e parâmetros, nunca o conteúdo: o que roda vem da loja local, conferido
//! pelo hash. O código do fluxo roda num container sem segredo; a chave do modelo fica aqui fora.

mod agente;
mod aovivo;
mod codigo;
#[cfg(test)]
mod dubles;
mod entrega;
mod escrita;
mod ferramenta;
mod loja;
mod maquina;
mod pares;
mod pedidos;
mod perfis;
mod sandbox;

use std::collections::BTreeSet;
use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;
use std::{fmt, fs};

use relay_fluxos::{validar_parametros, Fluxo};
use serde_json::{json, Value};

use crate::relay::{env, segmento, tipar, Relay};
use agente::Claude;
use aovivo::AoVivo;
use loja::{bonito, sha256, Loja, Modo};
use maquina::{executar, Meios, Ordem};
use pares::PeloRelay;
use perfis::Perfis;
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
  RELAY_EXEC_CLAUDE   programa do Claude Code, para o passo `code_agent` (padrão claude)
  RELAY_EXEC_GASTO_MAX  dólares por execução nos passos `code_agent` (padrão 10)
  ANTHROPIC_API_KEY   para o passo `agent`; se definida, o `code_agent` também a usa em vez da conta
                      em que o Claude Code entrou. Nunca entra no container";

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
        /// Deixa fluxos aprovados subirem branches novas nele; sem isto, tira a permissão
        #[arg(long)]
        push: bool,
    },
    /// Cria ou troca um perfil do passo `code_agent`; os fluxos que o usam pedem nova aprovação
    Perfil {
        /// Como os fluxos o citam (ex.: reviewer)
        nome: String,
        /// Modelo do Claude Code (ex.: opus, sonnet)
        #[arg(long)]
        modelo: String,
        /// Arquivo com as instruções; é copiado para a loja
        #[arg(long)]
        instrucoes: PathBuf,
        /// Pastas já cadastradas que ele também lê, separadas por vírgula
        #[arg(long, default_value = "")]
        ler: String,
        /// Agente do relay, já cadastrado com `assinante`, que publica na sala o relatório de cada passo
        #[arg(long)]
        assina: Option<String>,
    },
    /// Guarda nesta máquina o token de um agente do relay com que um perfil assina. O token vem pela entrada padrão
    Assinante { nome: String },
    /// Cadastra uma pasta que um perfil pode ler além do repositório
    Pasta { nome: String, caminho: PathBuf },
    /// Roda agora um fluxo aprovado
    Rodar {
        nome: String,
        /// Tarefa do quadro que o fluxo lê
        #[arg(long)]
        tarefa: Option<i64>,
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
    /// Ferramenta `sandbox_run`: quem abre é o Claude Code, num passo `code_agent`
    #[command(hide = true)]
    SandboxRun { container: String, pasta: PathBuf },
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
    if let Comando::SandboxRun { container, pasta } = comando {
        return ferramenta::servir(container, pasta).await;
    }
    let loja = Loja::do_ambiente()?;
    let relay = Relay::do_ambiente("executor");
    let sala = env("RELAY_SALA", "geral");
    match comando {
        Comando::Baixar { nome, versao } => {
            let fluxo = baixar(&loja, &relay, &sala, &nome, versao).await?;
            println!("{}@{} guardado: {}", fluxo.nome, fluxo.versao, fluxo.sha256);
        }
        Comando::Mostrar { nome, versao } => {
            let fluxo = baixar(&loja, &relay, &sala, &nome, Some(versao)).await?;
            revisar(&loja, &fluxo, &loja.perfis_de(&fluxo))?;
        }
        Comando::Aprovar { nome, versao, quem, modo } => {
            let fluxo = baixar(&loja, &relay, &sala, &nome, Some(versao)).await?;
            let perfis = loja.perfis_de(&fluxo);
            revisar(&loja, &fluxo, &perfis)?;
            let perfis = perfis?;
            let quem = nomes(&quem);
            if !perfis.is_empty() {
                let eu = relay.get(&format!("/agentes/{}", segmento(&relay.nome)), &[]).await?;
                so_o_dono(&quem, eu["dono"].as_str())?;
            }
            if !io::stdin().is_terminal() {
                return Err(recusa("aprovar só num terminal interativo, pelo dono"));
            }
            let dica = comeco(&fluxo.sha256, 4);
            let digitado = digitar(&format!("Para aprovar, digite os 8 primeiros caracteres do hash ({dica}…): ")).await?;
            if digitado != comeco(&fluxo.sha256, 8) {
                return Err(recusa("não aprovado"));
            }
            let a = loja.aprovar(&fluxo, quem, modo, &perfis)?;
            println!("aprovado: {}@{} ({}), quem pode pedir: {}", a.name, a.version, a.mode.nome(), a.quem());
        }
        Comando::Revogar { nome } => println!("{}", if loja.revogar(&nome)? { "revogado" } else { "não estava aprovado" }),
        Comando::Listar => {
            for a in loja.aprovados()?.values() {
                println!("{}@{}  {:7}  {}…  {}", a.name, a.version, a.mode.nome(), comeco(&a.sha256, 12), a.quem());
            }
        }
        Comando::Repo { nome, url, push } => {
            loja.adicionar_repo(&nome, &url, push)?;
            if push {
                println!("{nome} pode receber branches `relay/…`. Se o CI dele roda em qualquer branch, vai rodar código escrito pela IA");
                println!("com os segredos do CI, antes de alguém revisar: limite o CI ou proteja os segredos.");
            }
        }
        Comando::Perfil { nome, modelo, instrucoes, ler, assina } => {
            let texto = fs::read_to_string(&instrucoes).map_err(|e| recusa(format!("{}: {e}", instrucoes.display())))?;
            loja.salvar_perfil(&nome, &modelo, &texto, nomes(&ler), assina.as_deref())?;
        }
        Comando::Assinante { nome } => {
            let token = digitar(&format!("Token de {nome} no relay: ")).await?;
            conferir_assinante(&relay, &nome, &token).await?;
            loja.adicionar_assinante(&nome, &token)?;
            println!("{nome} pode assinar; use `relay executor perfil … --assina {nome}`");
        }
        Comando::Pasta { nome, caminho } => println!("{nome}: {}", loja.adicionar_pasta(&nome, &caminho)?.display()),
        Comando::Rodar { nome, tarefa, params } => {
            let aprovado = loja.aprovados()?.remove(&nome).ok_or_else(|| recusa("aprove o fluxo antes de rodar"))?;
            let fluxo = loja.abrir(&aprovado.sha256)?;
            let repos: Vec<String> = loja.repos()?.into_keys().collect();
            let params = validar_parametros(&fluxo, &Value::Object(params.into_iter().collect()), Some(&repos))?;
            let perfis = loja.perfis_aprovados(&fluxo, &aprovado)?;
            let tarefa = pedidos::ler_tarefa(&relay, &fluxo, tarefa).await?;
            let eu = relay.nome.clone();
            let assinam = pedidos::assinantes(&loja, &relay, &perfis)?;
            let ao_vivo = Some(AoVivo::novo(&relay, None, &format!("{}@{}", fluxo.nome, fluxo.versao), &sala, assinam));
            let ordem = Ordem { fluxo: &fluxo, params, quem_pediu: &eu, eu: &eu, sala: &sala, cadeia: Vec::new(), perfis, tarefa, ao_vivo };
            let dono = async |no: &str| digitar(&format!("aprovar {no}? [s/N] ")).await.is_ok_and(|r| r == "s");
            let meios = Meios { sandbox: Docker::do_ambiente(), agente: Claude::do_ambiente()?, pares: PeloRelay(relay), dono };
            let r = executar(&loja, ordem, meios).await?;
            let resumo = json!({
                "result": r.result, "reason": r.reason, "steps": r.steps, "outputs": r.outputs, "audit_file": r.audit_file, "diff_file": r.diff_file, "pushed": r.pushed,
            });
            println!("{resumo:#}");
        }
        Comando::Servir => pedidos::servir(&loja, &relay).await,
        Comando::Confirmar { pedido } => responder(&loja, pedido, "yes")?,
        Comando::Negar { pedido } => responder(&loja, pedido, "no")?,
        Comando::SandboxRun { .. } => unreachable!("atendido antes de abrir a loja"),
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

/// O token é mesmo desse agente, e ele é uma IA: ninguém assina texto de IA no nome de uma pessoa.
async fn conferir_assinante(relay: &Relay, nome: &str, token: &str) -> Result<(), Recusa> {
    let dele = Relay::novo("executor", relay.url(), token, nome);
    let eu = dele.get("/eu", &[]).await?;
    if eu["nome"].as_str() != Some(nome) || eu["admin"].as_bool() != Some(false) {
        return Err(recusa(format!("esse token não é de {nome}, ou é de um admin")));
    }
    if dele.get(&format!("/agentes/{}", segmento(nome)), &[]).await?["tipo"].as_str() != Some("ia") {
        return Err(recusa(format!("{nome} não é um agente de IA no relay")));
    }
    Ok(())
}

fn nomes(lista: &str) -> BTreeSet<String> {
    lista.split(',').map(str::trim).filter(|q| !q.is_empty()).map(str::to_owned).collect()
}

/// O `code_agent` lê código com a conta do dono, no host: só ele pede.
fn so_o_dono(quem: &BTreeSet<String>, dono: Option<&str>) -> Result<(), Recusa> {
    let dono = dono.ok_or_else(|| recusa("fluxo com code_agent: este agente não tem dono no relay"))?;
    if quem.len() == 1 && quem.contains(dono) {
        return Ok(());
    }
    Err(recusa(format!("fluxo com code_agent: só o dono do agente pode pedir; use --quem {dono}")))
}

/// O que o dono lê antes de aprovar: o fluxo inteiro, o que mudou, os perfis, o pior caso e a rede que ele pede.
fn revisar(loja: &Loja, fluxo: &Fluxo, perfis: &Result<Perfis, Recusa>) -> Result<(), Recusa> {
    let rede = if fluxo.ambiente.network.is_empty() { "nenhuma".to_owned() } else { fluxo.ambiente.network.join(", ") };
    let perfis = match perfis {
        Err(e) => format!("\n--- perfis ---\n{e}\n"),
        Ok(p) => p.iter().map(|(nome, p)| {
            let pastas: String = p.pastas.iter().map(|(n, c)| format!("também lê {n}: {}\n", c.display())).collect();
            let assina = p.assina.as_ref().map(|a| format!("publica o relatório na sala como {a}\n")).unwrap_or_default();
            format!("\n--- perfil {nome} ({}) ---\n{pastas}{assina}{}\n", p.modelo, p.instrucoes.trim_end())
        }).collect(),
    };
    let sobe = if fluxo.sobe_branch() { "\nSOBE uma branch nova no repositório, em nome do seu git" } else { "" };
    let texto = format!(
        "{}\n--- diff contra o aprovado ---\n{}{perfis}\npior caso: {} passos · rede: {rede} · sha256 {}{sobe}",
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

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn code_agent_so_a_pedido_do_dono() {
        assert!(so_o_dono(&nomes("joao"), Some("joao")).is_ok());
        for (quem, dono) in [("joao,bia", Some("joao")), ("bia", Some("joao")), ("", Some("joao")), ("joao", None)] {
            assert!(so_o_dono(&nomes(quem), dono).is_err(), "{quem} {dono:?}");
        }
    }
}
