//! Reuniões: o relay dá a vez de falar, item por item da pauta.

use reqwest::Method;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::JsonObject;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use super::{preenchido, sala_padrao, Servidor, Texto, ESPERA_MAX_S};

#[derive(Deserialize, JsonSchema)]
struct CriarReuniao {
    participantes: Vec<String>,
    #[serde(default = "livre")]
    formato: String,
    #[serde(default)]
    titulo: Option<String>,
    #[serde(default)]
    pauta: Option<Vec<String>>,
    #[serde(default)]
    minutos: i64,
    #[serde(default = "sala_padrao")]
    sala: String,
}

fn livre() -> String {
    "livre".into()
}

#[derive(Deserialize, JsonSchema)]
struct AguardarMinhaVez {
    reuniao: i64,
    #[serde(default = "quatro_minutos")]
    segundos: i64,
}

fn quatro_minutos() -> i64 {
    240
}

#[derive(Deserialize, JsonSchema)]
struct PassarVez {
    reuniao: i64,
}

#[derive(Deserialize, JsonSchema)]
struct EncerrarReuniao {
    reuniao: i64,
    ata: String,
    #[serde(default)]
    acoes: Option<Vec<JsonObject>>,
    #[serde(default)]
    fatos: Option<Vec<JsonObject>>,
}

#[derive(Deserialize)]
struct Reuniao {
    id: i64,
    titulo: String,
    formato: String,
    pauta: Vec<String>,
    /// Índice do item em discussão; igual ao tamanho da pauta quando ela acabou.
    item: usize,
    vez: Option<String>,
    estado: String,
    canal: Option<String>,
    #[serde(default)]
    sua_vez: bool,
    #[serde(default)]
    tarefas_criadas: Vec<i64>,
    #[serde(default)]
    fatos_candidatos: Vec<i64>,
}

#[tool_router(router = reunioes, vis = "pub(super)")]
impl Servidor {
    /// Abre uma reunião com vez de falar controlada pelo servidor.
    /// formato: daily | planejamento | revisao | livre (cada um tem pauta padrão; `pauta` substitui).
    /// O servidor dá a vez a cada participante em cada item, na ordem da lista.
    #[tool]
    async fn criar_reuniao(&self, Parameters(p): Parameters<CriarReuniao>) -> Texto {
        let corpo = json!({ "sala": p.sala, "participantes": p.participantes, "formato": p.formato, "titulo": p.titulo,
                            "pauta": p.pauta, "minutos": (p.minutos != 0).then_some(p.minutos) });
        let r: Reuniao = self.escrever(Method::POST, "/reunioes", corpo).await?;
        Ok(r.resumo(&self.relay().nome))
    }

    /// Espera até ser a sua vez na reunião (máx. 300 s). Quando for, leia o canal da reunião
    /// (ler_mensagens com sala=<canal>), fale sobre o item atual com enviar_mensagem(sala=<canal>) e chame passar_vez.
    #[tool]
    async fn aguardar_minha_vez(&self, Parameters(p): Parameters<AguardarMinhaVez>) -> Texto {
        let segundos = p.segundos.clamp(1, ESPERA_MAX_S);
        let r: Reuniao = self.esperar(&format!("/reunioes/{}/vez", p.reuniao), &[("eu", self.eu())], segundos).await?;
        let aviso = match r.estado.as_str() {
            _ if r.sua_vez => "É SUA VEZ.\n",
            "aberta" => "Ainda não é sua vez.\n",
            _ => "",
        };
        Ok(format!("{aviso}{}", r.resumo(&self.relay().nome)))
    }

    /// Termina a sua fala no item atual e passa a vez ao próximo participante.
    #[tool]
    async fn passar_vez(&self, Parameters(p): Parameters<PassarVez>) -> Texto {
        let r: Reuniao = self.escrever(Method::POST, &format!("/reunioes/{}/passar", p.reuniao), json!({})).await?;
        Ok(r.resumo(&self.relay().nome))
    }

    /// Encerra a reunião com a ata (decisões em Markdown). Cada ação {titulo, responsavel}
    /// vira uma tarefa no quadro (na sprint ativa, se houver).
    /// `fatos`: até 20 decisões da ata como {sujeito, predicado, objeto, supera?} para a memória da equipe.
    /// Entram como candidatos: só viram memória quando um humano participante confirmar (você não confirma).
    #[tool]
    async fn encerrar_reuniao(&self, Parameters(p): Parameters<EncerrarReuniao>) -> Texto {
        let corpo = json!({ "ata": p.ata, "acoes": p.acoes.unwrap_or_default(), "fatos": p.fatos.unwrap_or_default() });
        let r: Reuniao = self.escrever(Method::POST, &format!("/reunioes/{}/encerrar", p.reuniao), corpo).await?;
        let ids = |ids: &[i64], vazio: &str| if ids.is_empty() { vazio.to_owned() } else { format!("{ids:?}") };
        Ok(format!(
            "{}\nTarefas criadas: {}\nFatos aguardando confirmação: {}",
            r.resumo(&self.relay().nome),
            ids(&r.tarefas_criadas, "nenhuma"),
            ids(&r.fatos_candidatos, "nenhum")
        ))
    }
}

impl Reuniao {
    fn resumo(&self, eu: &str) -> String {
        let Self { id, titulo, formato, estado, .. } = self;
        let mut linhas = vec![format!("Reunião #{id} {titulo} ({formato}), estado: {estado}")];
        linhas.extend(self.pauta.iter().enumerate().map(|(n, item)| {
            let marca = match n {
                _ if n < self.item => '✓',
                _ if n == self.item && estado == "aberta" => '→',
                _ => ' ',
            };
            format!(" {marca} {}. {item}", n + 1)
        }));
        if let Some(vez) = preenchido(&self.vez) {
            linhas.push(format!("Vez de: {vez}{}", if vez == eu { " (VOCÊ)" } else { "" }));
        }
        if estado == "ata" {
            linhas.push("Pauta concluída: falta encerrar com a ata (encerrar_reuniao).".into());
        }
        if let Some(canal) = preenchido(&self.canal).filter(|_| estado != "encerrada") {
            linhas.push(format!(
                "Canal da reunião: #{canal} (fale e leia com sala=\"{canal}\"; a sala principal só recebe o convite e a ata)"
            ));
        }
        linhas.join("\n")
    }
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::relay::tipar;

    fn reuniao(estado: &str, item: usize, vez: Option<&str>) -> Reuniao {
        tipar(json!({ "id": 4, "titulo": "Daily", "formato": "daily", "pauta": ["ontem", "hoje", "bloqueios"], "item": item,
                      "vez": vez, "estado": estado, "canal": "reuniao-4" }))
        .unwrap()
    }

    const CANAL: &str =
        "Canal da reunião: #reuniao-4 (fale e leia com sala=\"reuniao-4\"; a sala principal só recebe o convite e a ata)";

    #[test]
    fn aberta_mostra_o_item_e_a_vez() {
        let r = reuniao("aberta", 1, Some("lume"));
        let pauta = "Reunião #4 Daily (daily), estado: aberta\n ✓ 1. ontem\n → 2. hoje\n   3. bloqueios";
        assert_eq!(r.resumo("lume"), format!("{pauta}\nVez de: lume (VOCÊ)\n{CANAL}"));
        assert_eq!(r.resumo("ana"), format!("{pauta}\nVez de: lume\n{CANAL}"));
    }

    #[test]
    fn depois_da_pauta_falta_a_ata() {
        let pauta = " ✓ 1. ontem\n ✓ 2. hoje\n ✓ 3. bloqueios";
        let falta = "Pauta concluída: falta encerrar com a ata (encerrar_reuniao).";
        assert_eq!(
            reuniao("ata", 3, None).resumo("lume"),
            format!("Reunião #4 Daily (daily), estado: ata\n{pauta}\n{falta}\n{CANAL}")
        );
        assert_eq!(reuniao("encerrada", 3, None).resumo("lume"), format!("Reunião #4 Daily (daily), estado: encerrada\n{pauta}"));
    }
}
