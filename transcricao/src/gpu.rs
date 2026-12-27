//! GPU emprestada: uma fila de tarefas na mesma máquina transcreve com um modelo maior e resume a reunião.
//!
//! É opcional. Sem `ESCRIBA_GPU_URL`, ou quando ela falha ou demora, a ata sai do whisper-cli daqui, sem resumo.

use std::fs;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use reqwest::{Client, Method, RequestBuilder};
use serde::Deserialize;
use serde_json::{json, Value};
use tracing::warn;

use crate::ata::{Faixa, Resumo};
use crate::whisper::{limpar, Segmento, Transcricao};
use crate::{env, Resultado};

const INTERVALO: Duration = Duration::from_secs(5);
/// Consultas seguidas sem resposta: cobre a fila reiniciar no meio da tarefa.
const FALHAS_MAX: u32 = 24;
/// Com menos fala que isto, o whisper-cli termina antes de a GPU carregar os modelos.
const FALA_MIN: Duration = Duration::from_secs(60);
/// WAV de 16 kHz, mono, 16 bits.
const BYTES_POR_SEGUNDO: u64 = 32_000;
/// Um resumo maior que isto é o modelo repetindo a transcrição.
const RESUMO_MAX: usize = 12 * 1024;

pub struct Gpu {
    url: String,
    token: String,
    http: Client,
    espera: Duration,
    idioma: String,
    /// Nomes e termos que o resumo deve reconhecer quando a transcrição os troca por palavras parecidas.
    glossario: Vec<String>,
    /// Onde a GPU roda, para a ata dizer.
    onde: String,
}

#[derive(Deserialize)]
struct Tarefa {
    estado: String,
    #[serde(default)]
    erro: String,
    resultado: Option<Saida>,
}

#[derive(Deserialize)]
struct Saida {
    modelo: String,
    /// Um por arquivo, na ordem do pedido.
    segmentos: Vec<Vec<Segmento>>,
    #[serde(default)]
    resumo: String,
    #[serde(default)]
    modelo_resumo: String,
    #[serde(default)]
    erro_resumo: String,
}

impl Gpu {
    pub fn do_ambiente(http: &Client) -> Resultado<Option<Self>> {
        let url = env("ESCRIBA_GPU_URL", "").trim_end_matches('/').to_owned();
        if url.is_empty() {
            return Ok(None);
        }
        // Sem o nome do lugar, o áudio sairia da máquina sem ninguém na chamada ser avisado.
        let [token, onde] = ["ESCRIBA_GPU_TOKEN", "RELAY_TRANSCRICAO_EXTERNA"].map(|nome| env(nome, "").trim().to_owned());
        if token.is_empty() || onde.is_empty() {
            return Err("com ESCRIBA_GPU_URL, defina ESCRIBA_GPU_TOKEN e RELAY_TRANSCRICAO_EXTERNA".into());
        }
        let minutos: u64 = env("ESCRIBA_GPU_ESPERA_MIN", "45").parse().map_err(|e| format!("ESCRIBA_GPU_ESPERA_MIN: {e}"))?;
        let glossario = env("ESCRIBA_GLOSSARIO", "");
        Ok(Some(Self {
            url,
            token,
            http: http.clone(),
            espera: Duration::from_secs(minutos * 60),
            idioma: env("ESCRIBA_IDIOMA", "pt"),
            glossario: glossario.split(',').map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()).collect(),
            onde,
        }))
    }

    /// Se há fala que compense ligar a GPU.
    pub fn compensa(&self, audios: &[PathBuf]) -> bool {
        let bytes: u64 = audios.iter().filter_map(|a| fs::metadata(a).ok()).map(|m| m.len()).sum();
        bytes / BYTES_POR_SEGUNDO >= FALA_MIN.as_secs()
    }

    pub async fn transcrever(&self, faixas: &[&Faixa], audios: &[PathBuf]) -> Resultado<Transcricao> {
        let parametros = json!({
            "idioma": self.idioma, "resumir": true, "glossario": self.glossario,
            "faixas": faixas.iter().map(|f| json!({ "arquivo": f.arquivo, "nome": f.nome, "inicio": f.inicio })).collect::<Vec<_>>(),
        });
        let criada = self.pedir(Method::POST, "").json(&json!({ "tipo": "chamada", "parametros": parametros }));
        let criada: Value = criada.send().await?.error_for_status()?.json().await?;
        let id = criada["id"].as_str().ok_or("a fila de GPU não devolveu o id")?;
        let saida = self.acompanhar(id, faixas, audios).await;
        // Dando certo ou não, nada da chamada fica na fila.
        if let Err(e) = self.pedir(Method::DELETE, &format!("/{id}")).send().await {
            warn!("a tarefa {id} ficou na fila de GPU: {e}");
        }
        self.conferir(saida?, faixas.len())
    }

    async fn acompanhar(&self, id: &str, faixas: &[&Faixa], audios: &[PathBuf]) -> Resultado<Saida> {
        for (faixa, audio) in faixas.iter().zip(audios) {
            let envio = self.pedir(Method::PUT, &format!("/{id}/{}", faixa.arquivo)).body(tokio::fs::read(audio).await?);
            envio.send().await?.error_for_status()?;
        }
        self.pedir(Method::POST, &format!("/{id}/iniciar")).send().await?.error_for_status()?;
        let (comeco, mut falhas) = (Instant::now(), 0);
        while comeco.elapsed() < self.espera {
            tokio::time::sleep(INTERVALO).await;
            match self.consultar(id).await {
                Ok(Tarefa { estado, resultado: Some(saida), .. }) if estado == "pronta" => return Ok(saida),
                Ok(Tarefa { estado, erro, .. }) if estado == "falhou" => return Err(format!("a tarefa falhou: {erro}").into()),
                Ok(_) => falhas = 0,
                Err(e) => {
                    falhas += 1;
                    if falhas >= FALHAS_MAX {
                        return Err(format!("a fila parou de responder: {e}").into());
                    }
                }
            }
        }
        Err(format!("não terminou em {} min", self.espera.as_secs() / 60).into())
    }

    async fn consultar(&self, id: &str) -> Resultado<Tarefa> {
        Ok(self.pedir(Method::GET, &format!("/{id}")).send().await?.error_for_status()?.json().await?)
    }

    fn pedir(&self, metodo: Method, caminho: &str) -> RequestBuilder {
        self.http.request(metodo, format!("{}/tarefas{caminho}", self.url)).bearer_auth(&self.token)
    }

    fn conferir(&self, saida: Saida, faixas: usize) -> Resultado<Transcricao> {
        if saida.segmentos.len() != faixas {
            return Err(format!("vieram {} transcrições para {faixas} trechos", saida.segmentos.len()).into());
        }
        if !saida.erro_resumo.is_empty() {
            warn!("a ata sai sem resumo: {}", saida.erro_resumo);
        }
        let limpos = saida.segmentos.into_iter().map(|trecho| {
            trecho.into_iter().filter_map(|s| limpar(&s.texto).map(|texto| Segmento { texto, ..s })).collect()
        });
        let texto = saida.resumo.trim();
        let resumo = (1..=RESUMO_MAX).contains(&texto.len()).then(|| Resumo { texto: texto.to_owned(), modelo: saida.modelo_resumo });
        Ok(Transcricao { segmentos: limpos.collect(), motor: format!("{}, no {}", saida.modelo, self.onde), resumo })
    }
}

#[cfg(test)]
mod testes {
    use std::sync::{Arc, Mutex};

    use axum::extract::{Request, State};
    use axum::http::StatusCode;
    use axum::response::{IntoResponse, Response};
    use axum::{Json, Router};

    use super::*;

    type Pedidos = Arc<Mutex<Vec<String>>>;

    /// Uma fila que responde sempre o mesmo à consulta e anota o que recebeu.
    async fn fila(consulta: Value) -> (Gpu, Pedidos) {
        let pedidos = Pedidos::default();
        async fn atender(State((consulta, pedidos)): State<(Value, Pedidos)>, pedido: Request) -> Response {
            let feito = format!("{} {}", pedido.method(), pedido.uri().path());
            pedidos.lock().unwrap().push(feito.clone());
            if pedido.headers()["authorization"] != "Bearer segredo" {
                return StatusCode::UNAUTHORIZED.into_response();
            }
            Json(if feito == "GET /tarefas/ab" { consulta } else { json!({ "id": "ab" }) }).into_response()
        }
        let ouvinte = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", ouvinte.local_addr().unwrap());
        let rotas = Router::new().fallback(atender).with_state((consulta, pedidos.clone()));
        tokio::spawn(async move { axum::serve(ouvinte, rotas).await });
        let gpu = Gpu {
            url,
            token: "segredo".into(),
            http: Client::new(),
            espera: Duration::from_secs(60),
            idioma: "pt".into(),
            glossario: Vec::new(),
            onde: "Google Colab".into(),
        };
        (gpu, pedidos)
    }

    async fn transcrever(gpu: &Gpu) -> Resultado<Transcricao> {
        let pasta = tempfile::tempdir().unwrap();
        let audio = pasta.path().join("00-jose-00000.wav");
        fs::write(&audio, b"RIFF").unwrap();
        let faixa = Faixa { arquivo: "00-jose-00000.wav".into(), identidade: "jose".into(), nome: "José".into(), inicio: 1.0 };
        gpu.transcrever(&[&faixa], &[audio]).await
    }

    #[tokio::test]
    async fn transcreve_resume_e_apaga() {
        let resultado = json!({
            "modelo": "whisper-large-v3", "modelo_resumo": "qwen", "resumo": "\nFalaram do app.\n",
            "segmentos": [[{ "inicio": 0.5, "fim": 2.0, "texto": " Bom  dia. " }, { "inicio": 2.0, "fim": 3.0, "texto": "Obrigado por assistir!" }]],
        });
        let (gpu, pedidos) = fila(json!({ "id": "ab", "estado": "pronta", "resultado": resultado })).await;
        let t = transcrever(&gpu).await.unwrap();
        assert_eq!(t.segmentos, [[Segmento { inicio: 0.5, fim: 2.0, texto: "Bom dia.".into() }]]);
        assert_eq!(t.motor, "whisper-large-v3, no Google Colab");
        let resumo = t.resumo.unwrap();
        assert_eq!((resumo.texto.as_str(), resumo.modelo.as_str()), ("Falaram do app.", "qwen"));
        let esperados = [
            "POST /tarefas", "PUT /tarefas/ab/00-jose-00000.wav", "POST /tarefas/ab/iniciar", "GET /tarefas/ab", "DELETE /tarefas/ab",
        ];
        assert_eq!(*pedidos.lock().unwrap(), esperados);
    }

    #[tokio::test]
    async fn falha_tambem_apaga() {
        let (gpu, pedidos) = fila(json!({ "id": "ab", "estado": "falhou", "erro": "sem T4" })).await;
        assert_eq!(transcrever(&gpu).await.err().unwrap().to_string(), "a tarefa falhou: sem T4");
        assert_eq!(pedidos.lock().unwrap().last().unwrap(), "DELETE /tarefas/ab");
    }

    #[tokio::test]
    async fn recusa_resultado_que_nao_bate_com_os_trechos() {
        let (gpu, _) = fila(json!({ "id": "ab", "estado": "pronta", "resultado": { "modelo": "m", "segmentos": [] } })).await;
        assert_eq!(transcrever(&gpu).await.err().unwrap().to_string(), "vieram 0 transcrições para 1 trechos");
    }

    #[tokio::test]
    async fn chamada_curta_fica_na_cpu() {
        let (gpu, _) = fila(Value::Null).await;
        let pasta = tempfile::tempdir().unwrap();
        let audio = |nome: &str, segundos: u64| {
            let caminho = pasta.path().join(nome);
            fs::File::create(&caminho).unwrap().set_len(segundos * BYTES_POR_SEGUNDO).unwrap();
            caminho
        };
        let (curto, longo) = (audio("a.wav", 40), audio("b.wav", 30));
        assert!(!gpu.compensa(std::slice::from_ref(&curto)));
        assert!(gpu.compensa(&[curto, longo]));
    }
}
