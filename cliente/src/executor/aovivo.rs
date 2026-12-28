//! O que a sala vê enquanto o fluxo roda: as etapas do pedido, na tarefa ligada a ele, e o relatório dos perfis que assinam.
//!
//! Nada daqui decide nem atrasa a execução: quem fala com o relay é uma tarefa à parte, e uma falha só vai para o log.

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use jiff::Timestamp;
use relay_fluxos::{tem_credencial, Tipo};
use reqwest::Method;
use serde::Serialize;
use serde_json::{json, Value};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;

use super::comeco;
use super::entrega::uma_linha;
use crate::relay::{ErroRelay, Relay};

/// Etapas curtas em sequência viram um envio só.
const JUNTAR: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 500 });
/// Quanto se espera, no fim, pelo que ainda não foi enviado.
const DESPEDIDA: Duration = Duration::from_secs(20);
const MENSAGEM_MAX: usize = 4_000;

/// Um nó que faz algum trabalho. Desvios e laços só aparecem pelo que fazem os outros repetirem.
#[derive(Debug, Serialize)]
struct Etapa {
    node: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    #[serde(rename = "type")]
    tipo: &'static str,
    state: &'static str,
    /// Quantas vezes já começou, contando esta.
    round: u32,
    started_at: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    duration_s: Option<f64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    note: String,
    #[serde(skip)]
    inicio: Instant,
}

enum Aviso {
    Etapas(Value),
    Relatorio { quem: Box<Relay>, texto: String },
}

pub struct AoVivo {
    etapas: Vec<Etapa>,
    /// Perfil → o agente do relay que assina por ele.
    assinantes: BTreeMap<String, Relay>,
    /// De onde vem o relatório, em Markdown.
    origem: String,
    fila: UnboundedSender<Aviso>,
    carteiro: JoinHandle<()>,
}

impl AoVivo {
    /// `pedido`: sem ele (`relay executor rodar`), não há onde mostrar etapas; só os relatórios saem.
    pub fn novo(relay: &Relay, pedido: Option<i64>, fluxo: &str, sala: &str, assinantes: BTreeMap<String, Relay>) -> Self {
        let (fila, recebe) = unbounded_channel();
        let etapas_em = pedido.map(|id| format!("/fluxos/pedidos/{id}/etapas"));
        let origem = pedido.map_or_else(|| format!("`{fluxo}`"), |id| format!("`{fluxo}`, pedido [[pedido:{id}]]"));
        let carteiro = tokio::spawn(entregar(relay.clone(), etapas_em, sala.to_owned(), recebe));
        Self { etapas: Vec::new(), assinantes, origem, fila, carteiro }
    }

    pub fn comecou(&mut self, nid: &str, rotulo: Option<&str>, tipo: &Tipo) {
        if matches!(tipo, Tipo::If { .. } | Tipo::Switch { .. } | Tipo::ForEach { .. } | Tipo::RepeatUntil { .. } | Tipo::End) {
            return;
        }
        let antes = self.etapas.iter().position(|e| e.node == nid);
        let nova = Etapa {
            node: nid.to_owned(),
            label: rotulo.map(uma_linha),
            tipo: tipo.nome(),
            state: "rodando",
            round: antes.map_or(1, |i| self.etapas[i].round + 1),
            started_at: Timestamp::now().to_string(),
            duration_s: None,
            note: String::new(),
            inicio: Instant::now(),
        };
        match antes {
            Some(i) => self.etapas[i] = nova,
            None => self.etapas.push(nova),
        }
        self.mostrar();
    }

    pub fn terminou(&mut self, nid: &str, ok: bool, nota: &str) {
        let Some(etapa) = self.etapas.iter_mut().find(|e| e.node == nid) else { return };
        etapa.state = if ok { "ok" } else { "falhou" };
        etapa.duration_s = Some((etapa.inicio.elapsed().as_secs_f64() * 10.0).round() / 10.0);
        // Uma nota recusada pelo relay levaria junto todas as etapas.
        etapa.note = if tem_credencial(nota) { String::new() } else { uma_linha(nota) };
        self.mostrar();
    }

    /// O relatório de um passo, na sala, se o perfil assina.
    pub fn relatar(&self, nid: &str, perfil: &str, titulo: &str, relatorio: &str) {
        let Some(quem) = self.assinantes.get(perfil) else { return };
        let vez = self.etapas.iter().find(|e| e.node == nid).map_or(1, |e| e.round);
        let vez = if vez > 1 { format!(", {vez}ª vez") } else { String::new() };
        // Quem escreveu foi uma IA que leu texto de terceiros: uma menção acordaria outros agentes.
        let inteiro = comeco(relatorio, MENSAGEM_MAX).replace('@', "@\u{200b}");
        let corte = if relatorio.chars().count() > MENSAGEM_MAX { "\n\n(cortado; o texto inteiro está na auditoria do dono)" } else { "" };
        let texto = format!("**{}** · {}{vez}\n\n{inteiro}{corte}", uma_linha(titulo), self.origem);
        let _ = self.fila.send(Aviso::Relatorio { quem: Box::new(quem.clone()), texto });
    }

    /// Espera sair o que falta. Vem antes de concluir o pedido, que depois disso não recebe mais etapas.
    pub async fn encerrar(self) {
        drop(self.fila);
        if tokio::time::timeout(DESPEDIDA, self.carteiro).await.is_err() {
            eprintln!("executor: o relay demorou; parte do acompanhamento não foi enviada");
        }
    }

    fn mostrar(&self) {
        let _ = self.fila.send(Aviso::Etapas(json!({ "etapas": self.etapas })));
    }
}

async fn entregar(relay: Relay, mut etapas_em: Option<String>, sala: String, mut fila: UnboundedReceiver<Aviso>) {
    while let Some(primeiro) = fila.recv().await {
        tokio::time::sleep(JUNTAR).await;
        let mut ultimas = None;
        for aviso in std::iter::once(primeiro).chain(std::iter::from_fn(|| fila.try_recv().ok())).collect::<Vec<_>>() {
            match aviso {
                Aviso::Etapas(etapas) => ultimas = Some(etapas),
                Aviso::Relatorio { quem, texto } => {
                    if let Err(e) = quem.enviar(Method::POST, "/mensagens", &json!({ "sala": sala, "texto": texto })).await {
                        eprintln!("executor: o relatório de {} não foi para a sala: {e}", quem.nome);
                    }
                }
            }
        }
        if let (Some(caminho), Some(etapas)) = (&etapas_em, ultimas)
            && let Err(e) = relay.enviar(Method::POST, caminho, &etapas).await
        {
            eprintln!("executor: as etapas não foram para o relay: {e}");
            // Relay antigo, sem esta rota, ou pedido cancelado: insistir não muda nada.
            if matches!(e, ErroRelay::Recusou { status: 404 | 405 | 409, .. }) {
                etapas_em = None;
            }
        }
    }
}
