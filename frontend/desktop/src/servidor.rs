//! O servidor do relay que este app abre: onde fica guardado, como é conferido e o que o web dele pode chamar.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::ipc::CapabilityBuilder;
use tauri::{AppHandle, Manager, State, Url};

use crate::janela;

const ESPERA: Duration = Duration::from_secs(8);

#[derive(Default, Serialize, Deserialize)]
struct Config {
    servidor: Option<Url>,
}

/// Servidor em uso e a página a abrir quando ele responder (um link `relay://` que chegou antes da conexão).
#[derive(Default)]
pub struct Servidor {
    atual: Mutex<Option<Url>>,
    permitido: Mutex<Option<Url>>,
    pub pendente: Mutex<Option<String>>,
}

impl Servidor {
    pub fn atual(&self) -> Option<Url> {
        self.atual.lock().unwrap().clone()
    }

    /// O web do servidor já está na janela?
    pub fn aberto(&self) -> bool {
        self.permitido.lock().unwrap().is_some()
    }
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Falha {
    EnderecoInvalido,
    SemResposta,
    NaoEhRelay,
}

fn arquivo(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_config_dir().ok().map(|p| p.join("config.json"))
}

pub fn carregar(app: &AppHandle) {
    let config: Config = arquivo(app)
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    *app.state::<Servidor>().atual.lock().unwrap() = config.servidor;
}

fn salvar(app: &AppHandle, servidor: &Url) -> std::io::Result<()> {
    let Some(caminho) = arquivo(app) else { return Ok(()) };
    if let Some(pasta) = caminho.parent() {
        std::fs::create_dir_all(pasta)?;
    }
    std::fs::write(caminho, serde_json::to_vec_pretty(&Config { servidor: Some(servidor.clone()) })?)
}

/// Endereços a tentar, na ordem. Sem `https://` escrito: primeiro HTTPS, depois HTTP (servidor local ou da tailnet).
fn candidatos(endereco: &str) -> Vec<Url> {
    let limpo = endereco.trim();
    let tentativas = match limpo.split_once("://") {
        Some(_) => vec![limpo.to_owned()],
        None => vec![format!("https://{limpo}"), format!("http://{limpo}")],
    };
    tentativas
        .iter()
        .filter_map(|t| Url::parse(t).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
        // Só a origem: quem cola o link de um canal entra no servidor dele.
        .filter_map(|u| Url::parse(&u.origin().ascii_serialization()).ok())
        .collect()
}

/// O servidor do relay responde `servico: relay-api` nesta rota, com ou sem chamadas ligadas.
async fn conferir(servidor: &Url) -> Result<(), Falha> {
    #[derive(Deserialize)]
    struct Saude {
        servico: String,
    }
    let http = reqwest::Client::builder().timeout(ESPERA).build().map_err(|_| Falha::SemResposta)?;
    let destino = servidor.join("chamadas/saude").map_err(|_| Falha::EnderecoInvalido)?;
    let resposta = http.get(destino).send().await.map_err(|_| Falha::SemResposta)?;
    match resposta.json::<Saude>().await {
        Ok(s) if s.servico == "relay-api" => Ok(()),
        _ => Err(Falha::NaoEhRelay),
    }
}

/// Libera os comandos do app para o web deste servidor, e só para ele.
fn permitir(app: &AppHandle, servidor: &Url) -> tauri::Result<()> {
    let mut permissoes = vec!["core:event:allow-listen", "core:event:allow-unlisten", "core:webview:allow-set-webview-zoom", "allow-avisar"];
    if cfg!(target_os = "linux") {
        permissoes.extend([
            "allow-chamada-estado", "allow-chamada-entrar", "allow-chamada-sair", "allow-chamada-microfone", "allow-chamada-camera",
            "allow-chamada-tela", "allow-chamada-volume", "allow-chamada-quadro",
        ]);
    }
    let origem = servidor.origin().ascii_serialization();
    let base = CapabilityBuilder::new("web-do-servidor").local(false).window(janela::PRINCIPAL).remote(format!("{origem}/*"));
    app.add_capability(permissoes.into_iter().fold(base, CapabilityBuilder::permission))
}

#[tauri::command]
pub fn servidor_salvo(servidor: State<'_, Servidor>) -> Option<Url> {
    servidor.atual()
}

/// Confere o endereço, guarda e abre o web dele na janela.
#[tauri::command]
pub async fn conectar(app: AppHandle, endereco: String) -> Result<(), Falha> {
    let mut falha = Falha::EnderecoInvalido;
    for servidor in candidatos(&endereco) {
        match conferir(&servidor).await {
            Ok(()) => return abrir(&app, servidor),
            // "Não é um relay" diz mais do que "não respondeu".
            Err(f) if !matches!(falha, Falha::NaoEhRelay) => falha = f,
            Err(_) => {}
        }
    }
    Err(falha)
}

fn abrir(app: &AppHandle, servidor: Url) -> Result<(), Falha> {
    let estado = app.state::<Servidor>();
    if let Err(e) = salvar(app, &servidor) {
        eprintln!("não deu para guardar o servidor: {e}");
    }
    let anterior = estado.permitido.lock().unwrap().replace(servidor.clone());
    *estado.atual.lock().unwrap() = Some(servidor.clone());
    if anterior.is_some_and(|a| a != servidor) {
        // As permissões do Tauri só somam: recomeçar tira as do servidor antigo.
        app.restart();
    }
    permitir(app, &servidor).map_err(|e| {
        eprintln!("permissões do servidor: {e}");
        Falha::EnderecoInvalido
    })?;
    let caminho = estado.pendente.lock().unwrap().take().unwrap_or_default();
    let destino = servidor.join(&caminho).unwrap_or(servidor);
    janela::navegar(app, destino);
    Ok(())
}

#[cfg(test)]
mod testes {
    use super::*;

    fn enderecos(e: &str) -> Vec<String> {
        candidatos(e).iter().map(Url::to_string).collect()
    }

    #[test]
    fn endereco_digitado_vira_origem() {
        assert_eq!(enderecos(" relay.exemplo.com "), ["https://relay.exemplo.com/", "http://relay.exemplo.com/"]);
        assert_eq!(enderecos("http://100.64.0.1:8790/s/geral?msg=3"), ["http://100.64.0.1:8790/"]);
        assert!(enderecos("file:///etc/passwd").is_empty());
        assert!(enderecos("").is_empty());
    }
}
