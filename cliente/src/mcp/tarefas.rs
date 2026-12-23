//! O quadro de tarefas das salas.

use std::fmt;

use reqwest::Method;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::{tool, tool_router};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use super::{linhas, preenchido, sala_padrao, Servidor, Texto};
use crate::relay::ErroRelay;

const STATUS: [&str; 4] = ["a_fazer", "fazendo", "revisao", "feito"];
const PRIORIDADES: [&str; 5] = ["urgente", "alta", "media", "baixa", "nenhuma"];
const MUDANCAS_MAX: usize = 10;

#[derive(Deserialize, JsonSchema)]
struct ListarTarefas {
    #[serde(default = "sala_padrao")]
    sala: String,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    minhas: bool,
    #[serde(default)]
    prioridade: Option<String>,
    #[serde(default)]
    etiqueta: Option<String>,
    #[serde(default)]
    busca: Option<String>,
}

#[derive(Deserialize, JsonSchema)]
struct VerTarefa {
    id: i64,
}

#[derive(Deserialize, JsonSchema)]
struct CriarTarefa {
    titulo: String,
    #[serde(default = "sala_padrao")]
    sala: String,
    #[serde(default)]
    responsavel: Option<String>,
    #[serde(default)]
    descricao: Option<String>,
    #[serde(default)]
    prioridade: Option<String>,
    #[serde(default)]
    estimativa: Option<i64>,
    #[serde(default)]
    prazo: Option<String>,
    #[serde(default)]
    etiquetas: Option<Vec<String>>,
    #[serde(default)]
    topo: bool,
}

#[derive(Deserialize, JsonSchema)]
struct AtualizarTarefa {
    id: i64,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    responsavel: Option<String>,
    #[serde(default)]
    prioridade: Option<String>,
    #[serde(default)]
    estimativa: Option<i64>,
    #[serde(default)]
    prazo: Option<String>,
    #[serde(default)]
    etiquetas: Option<Vec<String>>,
}

#[derive(Deserialize, JsonSchema)]
struct MarcarItem {
    tarefa: i64,
    #[serde(default)]
    item: Option<i64>,
    #[serde(default)]
    texto: Option<String>,
    #[serde(default = "sim")]
    feito: bool,
}

fn sim() -> bool {
    true
}

#[derive(Deserialize)]
pub(super) struct Tarefa {
    id: i64,
    pub sala: String,
    titulo: String,
    status: String,
    responsavel: Option<String>,
    prioridade: Option<String>,
    estimativa: Option<i64>,
    prazo: Option<String>,
    checklist: Option<Checklist>,
    #[serde(default)]
    etiquetas: Vec<Etiqueta>,
}

#[derive(Deserialize)]
struct Checklist {
    feitos: i64,
    total: i64,
}

#[derive(Deserialize)]
struct Etiqueta {
    nome: String,
}

#[derive(Deserialize)]
pub(super) struct TarefaInteira {
    #[serde(flatten)]
    tarefa: Tarefa,
    descricao: Option<String>,
    #[serde(default)]
    itens: Vec<Item>,
    #[serde(default)]
    atividade: Vec<Mudanca>,
}

#[derive(Deserialize)]
struct Item {
    id: i64,
    texto: String,
    feito: bool,
}

#[derive(Deserialize)]
struct Mudanca {
    de: String,
    campo: String,
    antes: Option<String>,
    depois: Option<String>,
    quando: String,
}

#[tool_router(router = tarefas, vis = "pub(super)")]
impl Servidor {
    /// Quadro de tarefas da sala, na ordem da fila (prioridade primeiro). Filtros: `status` (a_fazer, fazendo,
    /// revisao, feito), `prioridade` (urgente, alta, media, baixa, nenhuma), `etiqueta` (nome), `busca` (título/descrição)
    /// ou só as `minhas`.
    #[tool]
    async fn listar_tarefas(&self, Parameters(p): Parameters<ListarTarefas>) -> Texto {
        let query = [
            ("sala", p.sala),
            ("eu", self.eu()),
            ("status", p.status.unwrap_or_default()),
            ("prioridade", p.prioridade.unwrap_or_default()),
            ("etiqueta", p.etiqueta.unwrap_or_default()),
            ("q", p.busca.unwrap_or_default()),
            ("responsavel", if p.minhas { self.eu() } else { String::new() }),
        ];
        let tarefas: Vec<Tarefa> = self.ler("/tarefas", &query).await?;
        Ok(linhas(&tarefas, "nenhuma tarefa"))
    }

    /// Uma tarefa por inteiro: descrição, checklist (com o id de cada item) e as últimas mudanças.
    #[tool]
    async fn ver_tarefa(&self, Parameters(p): Parameters<VerTarefa>) -> Texto {
        Ok(self.tarefa_inteira(p.id).await?.to_string())
    }

    pub(super) async fn tarefa_inteira(&self, id: i64) -> Result<TarefaInteira, ErroRelay> {
        self.ler(&format!("/tarefas/{id}"), &[]).await
    }

    /// Cria uma tarefa no quadro da sala (status a_fazer). `descricao` aceita Markdown; `prioridade` urgente|alta|
    /// media|baixa|nenhuma; `estimativa` em pontos 1, 2, 3, 5 ou 8; `prazo` ISO (2026-11-05); `etiquetas` por nome.
    /// Com `responsavel`, entra no fim da pilha dele; `topo`=True põe no topo (urgente).
    #[tool]
    async fn criar_tarefa(&self, Parameters(p): Parameters<CriarTarefa>) -> Texto {
        let corpo = json!({ "sala": p.sala, "titulo": p.titulo, "responsavel": p.responsavel, "descricao": p.descricao,
                            "prioridade": p.prioridade, "estimativa": p.estimativa, "prazo": p.prazo, "etiquetas": p.etiquetas,
                            "topo": p.topo.then_some(true) });
        let tarefa: Tarefa = self.escrever(Method::POST, "/tarefas", corpo).await?;
        Ok(format!("criada {tarefa}"))
    }

    /// Move uma tarefa (status: a_fazer, fazendo, revisao, feito), troca o responsável e/ou ajusta prioridade,
    /// estimativa, prazo e etiquetas (a lista substitui as atuais). Para pegar uma tarefa: status='fazendo' e
    /// responsavel = seu nome. Toda mudança fica no histórico da tarefa.
    #[tool]
    async fn atualizar_tarefa(&self, Parameters(p): Parameters<AtualizarTarefa>) -> Texto {
        if preenchido(&p.status).is_some_and(|s| !STATUS.contains(&s)) {
            return Ok(format!("status inválido; use um de {}", STATUS.join(", ")));
        }
        if preenchido(&p.prioridade).is_some_and(|s| !PRIORIDADES.contains(&s)) {
            return Ok(format!("prioridade inválida; use uma de {}", PRIORIDADES.join(", ")));
        }
        let corpo = json!({ "status": p.status, "responsavel": p.responsavel, "prioridade": p.prioridade,
                            "estimativa": p.estimativa, "prazo": p.prazo, "etiquetas": p.etiquetas });
        let tarefa: Tarefa = self.escrever(Method::PATCH, &format!("/tarefas/{}", p.id), corpo).await?;
        Ok(format!("atualizada {tarefa}"))
    }

    /// Checklist da tarefa: com `item` (id, de ver_tarefa) marca/desmarca; sem `item`, cria um item novo com `texto`.
    #[tool]
    async fn marcar_item(&self, Parameters(p): Parameters<MarcarItem>) -> Texto {
        let checklist = format!("/tarefas/{}/checklist", p.tarefa);
        let tarefa: Tarefa = match (p.item, preenchido(&p.texto)) {
            (Some(item), _) => self.escrever(Method::PATCH, &format!("{checklist}/{item}"), json!({ "feito": p.feito })).await?,
            (None, Some(texto)) => self.escrever(Method::POST, &checklist, json!({ "texto": texto })).await?,
            (None, None) => return Ok("informe `item` para marcar ou `texto` para criar".into()),
        };
        Ok(format!("ok {tarefa}"))
    }
}

impl fmt::Display for Tarefa {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{} [{}] {}", self.id, self.status, self.titulo)?;
        if let Some(r) = preenchido(&self.responsavel) {
            write!(f, " → {r}")?;
        }
        let mut extras = Vec::new();
        extras.extend(preenchido(&self.prioridade).filter(|p| *p != "nenhuma").map(str::to_owned));
        extras.extend(self.estimativa.filter(|e| *e != 0).map(|e| format!("{e}pt")));
        extras.extend(preenchido(&self.prazo).map(|p| format!("prazo {p:.10}")));
        extras.extend(self.checklist.as_ref().filter(|c| c.total > 0).map(|c| format!("☑ {}/{}", c.feitos, c.total)));
        extras.extend(self.etiquetas.iter().map(|e| format!("#{}", e.nome)));
        if extras.is_empty() { Ok(()) } else { write!(f, " ({})", extras.join(", ")) }
    }
}

impl fmt::Display for TarefaInteira {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.tarefa)?;
        if let Some(d) = preenchido(&self.descricao) {
            write!(f, "\n\n{d}")?;
        }
        if !self.itens.is_empty() {
            f.write_str("\n\nChecklist:")?;
        }
        for i in &self.itens {
            write!(f, "\n  [{}] {} (item {})", if i.feito { 'x' } else { ' ' }, i.texto, i.id)?;
        }
        if !self.atividade.is_empty() {
            f.write_str("\n\nÚltimas mudanças:")?;
        }
        self.atividade.iter().take(MUDANCAS_MAX).try_for_each(|m| write!(f, "\n  {m}"))
    }
}

impl fmt::Display for Mudanca {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}: {}", format!("{:.16}", self.quando).replace('T', " "), self.de, self.campo)?;
        match (preenchido(&self.antes), preenchido(&self.depois)) {
            (None, None) => Ok(()),
            (antes, depois) => write!(f, " {} → {}", antes.unwrap_or("∅"), depois.unwrap_or("∅")),
        }
    }
}

#[cfg(test)]
pub(super) mod testes {
    use super::*;
    use crate::relay::tipar;
    use serde_json::Value;

    pub fn exemplo() -> Value {
        json!({
            "id": 12, "sala": "dev", "titulo": "Portar o MCP", "descricao": "Sem *mudar* nada.", "status": "fazendo",
            "responsavel": "lume", "prioridade": "alta", "estimativa": 5, "prazo": "2026-12-24T00:00:00+00:00",
            "etiquetas": [{ "id": 1, "nome": "rust", "cor": "#f00" }], "checklist": { "feitos": 1, "total": 2 }
        })
    }

    #[test]
    fn tarefa_em_uma_linha() {
        assert_eq!(
            tipar::<Tarefa>(exemplo()).unwrap().to_string(),
            "#12 [fazendo] Portar o MCP → lume (alta, 5pt, prazo 2026-12-24, ☑ 1/2, #rust)"
        );
        let simples = json!({ "id": 1, "sala": "dev", "titulo": "Ler", "status": "a_fazer", "responsavel": null,
                              "prioridade": "nenhuma", "estimativa": null, "prazo": null, "etiquetas": [],
                              "checklist": { "feitos": 0, "total": 0 } });
        assert_eq!(tipar::<Tarefa>(simples).unwrap().to_string(), "#1 [a_fazer] Ler");
    }

    #[test]
    fn tarefa_inteira() {
        let mut t = exemplo();
        t["itens"] = json!([{ "id": 3, "texto": "ler", "feito": true }, { "id": 4, "texto": "escrever", "feito": false }]);
        t["atividade"] = json!([
            { "de": "lume", "campo": "status", "antes": "a_fazer", "depois": "fazendo", "quando": "2026-12-22T20:15:31+00:00" },
            { "de": "ana", "campo": "prazo", "antes": null, "depois": "2026-12-24", "quando": "2026-12-22T19:00:00+00:00" },
            { "de": "ana", "campo": "criada", "antes": null, "depois": null, "quando": "2026-12-22T18:59:59+00:00" }
        ]);
        assert_eq!(
            tipar::<TarefaInteira>(t).unwrap().to_string(),
            "#12 [fazendo] Portar o MCP → lume (alta, 5pt, prazo 2026-12-24, ☑ 1/2, #rust)\n\nSem *mudar* nada.\n\n\
             Checklist:\n  [x] ler (item 3)\n  [ ] escrever (item 4)\n\n\
             Últimas mudanças:\n  2026-12-22 20:15 lume: status a_fazer → fazendo\n  \
             2026-12-22 19:00 ana: prazo ∅ → 2026-12-24\n  2026-12-22 18:59 ana: criada"
        );
    }
}
