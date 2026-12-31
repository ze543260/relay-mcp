//! Jira Cloud: ticket, board do sprint ativo e mover ticket de coluna.
//!
//! - `GET /jira`                          → ligado ou não, projetos e site
//! - `GET /jira/tickets/{chave}`          → ticket resumido
//! - `GET /jira/quadro[?atualizar=1]`     → board do sprint ativo
//! - `POST /jira/tickets/{chave}/mover`   `{coluna}` (id do 1º status dela)
//! - `POST /jira/tickets/{chave}/sala`    → abre a sala do ticket (`dev-123`)
//!
//! Credenciais só por ambiente, nunca no repositório:
//! - `RELAY_JIRA_SITE`: ex. `minha-empresa.atlassian.net`
//! - `RELAY_JIRA_EMAIL`: conta dona do token (mover um ticket aparece no Jira como feito por ela)
//! - `RELAY_JIRA_TOKEN`: token de API (id.atlassian.com → Security → API tokens)
//! - `RELAY_JIRA_PROJETOS`: chaves aceitas, separadas por vírgula (padrão: DEV); a primeira dá o board
//! - `RELAY_JIRA_BOARD`: id do board (opcional; sem ele, o primeiro board do primeiro projeto)
//!
//! Sem site, e-mail e token a integração fica desligada: o web mostra só o link e o quadro do relay.

use std::collections::{HashMap, HashSet};
use std::fmt::Display;
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::response::IntoResponse;
use axum::routing::{get, post};
use axum::{Json, Router};
use regex::Regex;
use rusqlite::Connection;
use serde::Serialize;
use serde_json::{json, Value};

use crate::acesso::{self, Escopo};
use crate::comum::{conflito, erro, invalido, mensagem_sistema, nao_encontrado, no_banco, texto, uma, Area, Consulta, Corpo, Rota};
use crate::erro::{ErroHttp, Resultado};
use crate::{tls, Estado};

const TEMPO: Duration = Duration::from_secs(8);
/// Ticket encontrado.
const VALE_TICKET: Duration = Duration::from_secs(300);
/// 404: não existe ou o token não enxerga.
const VALE_AUSENTE: Duration = Duration::from_secs(60);
/// Board do sprint: o web atualiza a cada minuto e logo depois de mover.
const VALE_QUADRO: Duration = Duration::from_secs(30);
/// Colunas do board e nomes dos status quase nunca mudam.
const VALE_BOARD: Duration = Duration::from_secs(3600);
const TICKETS_EM_CACHE: usize = 500;
const TICKETS_NO_QUADRO: usize = 500;
const CAMPOS: &str = "summary,status,issuetype,priority,assignee,updated";

static CHAVE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([A-Z][A-Z0-9_]{1,9})-[1-9][0-9]{0,6}$").expect("regex de chave"));

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new()
        .route("/jira", get(config))
        .route("/jira/quadro", get(quadro))
        .route("/jira/tickets/{chave}", get(ver_ticket))
        .route("/jira/tickets/{chave}/mover", post(mover))
        .route("/jira/tickets/{chave}/sala", post(abrir_sala))
}

// ---------- cliente ----------

/// O Jira não respondeu direito (rede, 401/403, 5xx). Nunca vai para o cache.
fn indisponivel(motivo: impl Display) -> ErroHttp {
    erro(StatusCode::BAD_GATEWAY, "jira_indisponivel", motivo.to_string())
}

/// Pedido válido que o Jira (ou o board) não aceita: coluna inexistente, transição proibida.
fn recusou(motivo: impl Into<String>) -> ErroHttp {
    conflito("jira_recusou", motivo)
}

/// O texto no caminho dado, ou "".
fn em(v: &Value, caminho: &str) -> String {
    texto(v.pointer(caminho))
}

fn lista<'a>(v: &'a Value, campo: &str) -> &'a [Value] {
    v.get(campo).and_then(Value::as_array).map_or(&[], Vec::as_slice)
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Ticket {
    chave: String,
    titulo: String,
    status: String,
    status_id: String,
    /// `new`, `indeterminate` ou `done`: dá a cor do selo sem depender do nome do status, que é traduzido.
    categoria: String,
    tipo: String,
    prioridade: String,
    responsavel: String,
    atualizado: String,
    url: String,
}

struct Coluna {
    /// Id do primeiro status.
    id: String,
    nome: String,
    categoria: String,
    status: Vec<String>,
}

struct Board {
    id: i64,
    nome: String,
    colunas: Vec<Coluna>,
}

/// Valor com prazo.
type Ate<T> = (Instant, T);

fn em_dia<T: Clone>(guardado: Option<&Ate<T>>) -> Option<T> {
    guardado.filter(|(ate, _)| *ate > Instant::now()).map(|(_, v)| v.clone())
}

#[derive(Default)]
struct Cache {
    tickets: HashMap<String, Ate<Option<Ticket>>>,
    board: Option<Ate<Arc<Board>>>,
    quadro: Option<Ate<Value>>,
}

impl Cache {
    fn guardar(&mut self, chave: &str, ticket: Option<Ticket>) {
        let vale = if ticket.is_some() { VALE_TICKET } else { VALE_AUSENTE };
        self.tickets.insert(chave.to_owned(), (Instant::now() + vale, ticket));
        while self.tickets.len() > TICKETS_EM_CACHE {
            let Some(antigo) = self.tickets.iter().min_by_key(|(_, (ate, _))| *ate).map(|(k, _)| k.clone()) else { break };
            self.tickets.remove(&antigo);
        }
    }
}

pub struct Jira {
    site: String,
    email: String,
    token: String,
    projetos: Vec<String>,
    board_fixo: Option<i64>,
    http: reqwest::Client,
    cache: Mutex<Cache>,
}

/// Sempre HTTPS, porque o token vai em cada pedido; `http://` só para um Jira de teste na própria máquina.
fn endereco(site: &str) -> String {
    let site = site.trim().trim_end_matches('/');
    let de_teste = reqwest::Url::parse(site).is_ok_and(|u| u.scheme() == "http" && matches!(u.host_str(), Some("127.0.0.1" | "localhost")));
    if de_teste || site.starts_with("https://") {
        return site.to_owned();
    }
    format!("https://{}", site.strip_prefix("http://").unwrap_or(site))
}

impl Jira {
    pub fn do_ambiente() -> Option<Self> {
        let ler = |nome: &str| std::env::var(format!("RELAY_JIRA_{nome}")).unwrap_or_default().trim().to_owned();
        let (site, email, token) = (ler("SITE"), ler("EMAIL"), ler("TOKEN"));
        if site.is_empty() || email.is_empty() || token.is_empty() {
            return None;
        }
        let projetos = Some(ler("PROJETOS")).filter(|p| !p.is_empty()).unwrap_or_else(|| "DEV".into());
        Some(Self::novo(&site, email, token, &projetos, ler("BOARD").parse().ok()))
    }

    fn novo(site: &str, email: String, token: String, projetos: &str, board_fixo: Option<i64>) -> Self {
        // A ordem importa: o primeiro projeto é o do board.
        let mut vistos = HashSet::new();
        let projetos = projetos.split(',').map(|p| p.trim().to_uppercase()).filter(|p| !p.is_empty() && vistos.insert(p.clone())).collect();
        Self { site: endereco(site), email, token, projetos, board_fixo, http: tls::cliente(TEMPO), cache: Mutex::default() }
    }

    fn cache(&self) -> MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A chave em maiúsculas, se for de um projeto aceito.
    fn chave(&self, bruta: &str) -> Resultado<String> {
        let chave = bruta.trim().to_uppercase();
        let aceita = CHAVE.captures(&chave).is_some_and(|m| self.projetos.contains(&m[1].to_owned()));
        if aceita {
            return Ok(chave);
        }
        Err(invalido("chave_invalida", format!("Chave de ticket inválida ou fora dos projetos: {}.", self.projetos.join(", "))))
    }

    /// `None` = 404.
    async fn pedir(&self, metodo: Method, caminho: &str, corpo: Option<&Value>) -> Resultado<Option<Value>> {
        let inacessivel = |e: reqwest::Error| indisponivel(format!("Jira inacessível: {}", e.without_url()));
        let mut pedido = self
            .http
            .request(metodo, format!("{}{caminho}", self.site))
            .basic_auth(&self.email, Some(&self.token))
            .header(header::ACCEPT, "application/json");
        if let Some(c) = corpo {
            pedido = pedido.json(c);
        }
        let resposta = pedido.send().await.map_err(inacessivel)?;
        let status = resposta.status();
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let recusa = matches!(status, StatusCode::BAD_REQUEST | StatusCode::CONFLICT | StatusCode::UNPROCESSABLE_ENTITY);
        if !status.is_success() && !recusa {
            return Err(indisponivel(format!("Jira respondeu {}", status.as_u16())));
        }
        let bytes = resposta.bytes().await.map_err(inacessivel)?;
        if recusa {
            let v: Value = serde_json::from_slice(&bytes).unwrap_or_default();
            let gerais = lista(&v, "errorMessages").iter();
            let por_campo = v.get("errors").and_then(Value::as_object).into_iter().flat_map(|o| o.values());
            let motivo = gerais.chain(por_campo).map(|m| texto(Some(m))).collect::<Vec<_>>().join("; ");
            return Err(recusou(if motivo.is_empty() { format!("Jira recusou ({}).", status.as_u16()) } else { motivo }));
        }
        if bytes.is_empty() {
            return Ok(Some(json!({})));
        }
        serde_json::from_slice(&bytes).map(Some).map_err(|_| indisponivel("Jira inacessível: resposta que não é JSON"))
    }

    fn resumir(&self, dados: &Value) -> Ticket {
        let chave = em(dados, "/key");
        Ticket {
            titulo: em(dados, "/fields/summary"),
            status: em(dados, "/fields/status/name"),
            status_id: em(dados, "/fields/status/id"),
            categoria: em(dados, "/fields/status/statusCategory/key"),
            tipo: em(dados, "/fields/issuetype/name"),
            prioridade: em(dados, "/fields/priority/name"),
            responsavel: em(dados, "/fields/assignee/displayName"),
            atualizado: em(dados, "/fields/updated"),
            url: format!("{}/browse/{chave}", self.site),
            chave,
        }
    }

    /// `None` = não existe ou o token não enxerga.
    async fn ticket(&self, chave: &str) -> Resultado<Option<Ticket>> {
        if let Some(t) = em_dia(self.cache().tickets.get(chave)) {
            return Ok(t);
        }
        let dados = self.pedir(Method::GET, &format!("/rest/api/3/issue/{chave}?fields={CAMPOS}"), None).await?;
        let ticket = dados.filter(Value::is_object).map(|d| self.resumir(&d));
        self.cache().guardar(chave, ticket.clone());
        Ok(ticket)
    }

    async fn ticket_que_existe(&self, chave: &str) -> Resultado<Ticket> {
        let inexistente = || nao_encontrado("ticket_nao_encontrado", format!("{chave} não existe ou não é visível para o relay."));
        self.ticket(chave).await?.ok_or_else(inexistente)
    }

    /// Id do board, colunas (nome e ids de status) e nome de cada status no idioma da conta.
    async fn board(&self) -> Resultado<Arc<Board>> {
        if let Some(b) = em_dia(self.cache().board.as_ref()) {
            return Ok(b);
        }
        let id = match self.board_fixo {
            Some(id) => id,
            None => {
                let projeto = self.projetos.first().map_or("", String::as_str);
                let r = self.pedir(Method::GET, &format!("/rest/agile/1.0/board?projectKeyOrId={projeto}&maxResults=1"), None).await?;
                r.as_ref()
                    .and_then(|r| lista(r, "values").first()?.get("id")?.as_i64())
                    .ok_or_else(|| recusou(format!("Nenhum board no Jira para o projeto {projeto}.")))?
            }
        };
        let conf = self.pedir(Method::GET, &format!("/rest/agile/1.0/board/{id}/configuration"), None).await?;
        let conf = conf.ok_or_else(|| recusou(format!("Board {id} não existe ou não é visível.")))?;
        let status = self.pedir(Method::GET, "/rest/api/3/status", None).await?.unwrap_or_default();
        let nomes: HashMap<String, (String, String)> = status
            .as_array()
            .into_iter()
            .flatten()
            .map(|s| (em(s, "/id"), (em(s, "/name"), em(s, "/statusCategory/key"))))
            .collect();
        let colunas = conf
            .pointer("/columnConfig/columns")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let status: Vec<String> = lista(c, "statuses").iter().map(|s| em(s, "/id")).filter(|id| !id.is_empty()).collect();
                let id = status.first()?.clone(); // coluna sem status (ex.: "Backlog" de board Kanban) não recebe ticket
                let (nome, categoria) = nomes.get(&id).cloned().unwrap_or_default();
                Some(Coluna { id, nome: if nome.is_empty() { em(c, "/name") } else { nome }, categoria, status })
            })
            .collect();
        let board = Arc::new(Board { id, nome: em(&conf, "/name"), colunas });
        self.cache().board = Some((Instant::now() + VALE_BOARD, board.clone()));
        Ok(board)
    }

    /// Todos os tickets do sprint, página a página, na ordem de rank.
    async fn do_sprint(&self, board: i64, sprint: &str) -> Resultado<Vec<Ticket>> {
        let (mut tickets, mut inicio) = (Vec::new(), 0);
        while tickets.len() < TICKETS_NO_QUADRO {
            let caminho = format!("/rest/agile/1.0/board/{board}/sprint/{sprint}/issue?startAt={inicio}&maxResults=100&fields={CAMPOS}");
            let r = self.pedir(Method::GET, &caminho, None).await?.unwrap_or_default();
            let pagina = lista(&r, "issues");
            tickets.extend(pagina.iter().map(|i| self.resumir(i)));
            inicio += pagina.len();
            let total = r.get("total").and_then(Value::as_u64).unwrap_or(0);
            if pagina.is_empty() || inicio as u64 >= total {
                break;
            }
        }
        Ok(tickets)
    }

    /// Board do sprint ativo: o sprint (ou nulo), as colunas na ordem do board e os tickets na ordem de rank.
    async fn quadro(&self, atualizar: bool) -> Resultado<Value> {
        if !atualizar && let Some(q) = em_dia(self.cache().quadro.as_ref()) {
            return Ok(q);
        }
        let board = self.board().await?;
        let ativos = self.pedir(Method::GET, &format!("/rest/agile/1.0/board/{}/sprint?state=active", board.id), None).await?.unwrap_or_default();
        let sprint = lista(&ativos, "values").first();
        let tickets = match sprint {
            Some(s) => self.do_sprint(board.id, &em(s, "/id")).await?,
            None => Vec::new(),
        };
        // Status fora das colunas do board: o próprio Jira também não mostra.
        let colunas: Vec<Value> = board
            .colunas
            .iter()
            .map(|c| {
                let dela: Vec<&Ticket> = tickets.iter().filter(|t| c.status.contains(&t.status_id)).collect();
                json!({ "id": c.id, "nome": c.nome, "categoria": c.categoria, "tickets": dela })
            })
            .collect();
        let sprint = sprint.map(|s| {
            json!({ "id": s["id"], "nome": em(s, "/name"), "inicio": s["startDate"], "fim": s["endDate"], "objetivo": em(s, "/goal") })
        });
        let quadro = json!({ "board": board.id, "nome": board.nome, "site": self.site, "sprint": sprint, "colunas": colunas });
        let mut cache = self.cache();
        for t in tickets {
            let chave = t.chave.clone();
            cache.guardar(&chave, Some(t));
        }
        cache.quadro = Some((Instant::now() + VALE_QUADRO, quadro.clone()));
        Ok(quadro)
    }

    /// Leva o ticket para a coluna pela transição do fluxo e devolve como ele ficou.
    async fn mover(&self, chave: &str, coluna: &str) -> Resultado<Ticket> {
        let board = self.board().await?;
        let alvo = board.colunas.iter().find(|c| c.id == coluna).ok_or_else(|| recusou("Coluna inexistente no board."))?;
        let caminho = format!("/rest/api/3/issue/{chave}/transitions");
        let r = self.pedir(Method::GET, &caminho, None).await?;
        let r = r.ok_or_else(|| recusou(format!("{chave} não existe ou não é visível.")))?;
        let transicao = lista(&r, "transitions").iter().find(|t| alvo.status.contains(&em(t, "/to/id")));
        let transicao = transicao.ok_or_else(|| recusou(format!("O fluxo do Jira não deixa levar {chave} para “{}” agora.", alvo.nome)))?;
        self.pedir(Method::POST, &caminho, Some(&json!({ "transition": { "id": transicao["id"] } }))).await?;
        {
            let mut cache = self.cache();
            cache.quadro = None;
            cache.tickets.remove(chave);
        }
        self.ticket(chave).await?.ok_or_else(|| recusou(format!("{chave} sumiu depois de mover.")))
    }
}

// ---------- rotas ----------

/// O Jira e o nome de quem pede. O Jira é da equipe dona do servidor: para os outros espaços é como se não existisse.
async fn jira_de(e: &Arc<Estado>, area: Area) -> Resultado<(&Jira, String)> {
    let (daqui, nome) = area
        .rodar(e, |con, quem, p| Ok((acesso::no_padrao(con, p)?, quem.nome.clone().unwrap_or_else(|| "alguém".into()))))
        .await?;
    let jira = e.jira.as_ref().filter(|_| daqui);
    let desligado = || erro(StatusCode::SERVICE_UNAVAILABLE, "jira_desligado", "Integração com o Jira não configurada neste relay.");
    Ok((jira.ok_or_else(desligado)?, nome))
}

async fn config(State(e): State<Arc<Estado>>, h: HeaderMap) -> Resultado<Json<Value>> {
    let daqui = Area::ler(h).escopo(Escopo::Jira).rodar(&e, |con, _, p| acesso::no_padrao(con, p)).await?;
    Ok(Json(match e.jira.as_ref().filter(|_| daqui) {
        Some(j) => json!({ "ligado": true, "projetos": j.projetos, "site": j.site }),
        None => json!({ "ligado": false, "projetos": [], "site": null }),
    }))
}

async fn ver_ticket(State(e): State<Arc<Estado>>, Rota(chave): Rota<String>, h: HeaderMap) -> Resultado<impl IntoResponse> {
    let (jira, _) = jira_de(&e, Area::ler(h).escopo(Escopo::Jira)).await?;
    let ticket = jira.ticket_que_existe(&jira.chave(&chave)?).await?;
    Ok(([(header::CACHE_CONTROL, "private, max-age=60")], Json(ticket)))
}

async fn quadro(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let (jira, _) = jira_de(&e, Area::ler(h).escopo(Escopo::Jira)).await?;
    jira.quadro(q.ligado("atualizar")).await.map(Json)
}

fn sala_existe(con: &Connection, sala: &str) -> Resultado<bool> {
    Ok(uma(con, "SELECT 1 FROM msg WHERE sala=? LIMIT 1", [sala], |_| Ok(()))?.is_some())
}

/// Muda o status no Jira com o token do relay, então lá aparece como a conta dele. Quem moveu fica registrado na sala
/// do ticket, se ela existir.
async fn mover(State(e): State<Arc<Estado>>, Rota(chave): Rota<String>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<Json<Ticket>> {
    let (jira, por) = jira_de(&e, Area::escrever(Method::POST, h.clone()).escopo(Escopo::Jira)).await?;
    let chave = jira.chave(&chave)?;
    let coluna = texto(c.get("coluna")).trim().to_owned();
    if coluna.is_empty() {
        return Err(invalido("coluna_invalida", "Informe a coluna de destino (`coluna`, id do status)."));
    }
    let antes = jira.ticket(&chave).await?;
    let ticket = jira.mover(&chave, &coluna).await?;
    if let Some(antes) = antes.as_ref().filter(|a| a.status != ticket.status) {
        // Mexeu no Jira: fica na execução do agente para quem desfizer saber que isso volta à mão.
        let descricao = format!("moveu {chave} no Jira de {} para {}", antes.status, ticket.status);
        let sala = chave.to_lowercase();
        Area::escrever(Method::POST, h)
            .escopo(Escopo::Jira)
            .rodar(&e, move |con, _, _| crate::execucoes::externo(con, "jira", Some(&sala), &descricao, None))
            .await?;
    }
    if let Some(antes) = antes.filter(|a| a.status != ticket.status) {
        let aviso = format!("🎫 **{por}** moveu {chave}: {} → **{}**", antes.status, ticket.status);
        let sala = chave.to_lowercase();
        no_banco(&e, move |con| if sala_existe(con, &sala)? { mensagem_sistema(con, &sala, &aviso).map(|_| ()) } else { Ok(()) }).await?;
        e.tempo_real.avisar();
    }
    Ok(Json(ticket))
}

/// Sala do ticket (`dev-123`). Só a primeira vez grava o aviso do relay, que é o que faz a sala existir para todos.
async fn abrir_sala(State(e): State<Arc<Estado>>, Rota(chave): Rota<String>, h: HeaderMap) -> Resultado<(StatusCode, Json<Value>)> {
    let (jira, por) = jira_de(&e, Area::escrever(Method::POST, h.clone()).escopo(Escopo::Jira)).await?;
    let ticket = jira.ticket_que_existe(&jira.chave(&chave)?).await?; // fora do banco: pode levar segundos
    let sala = ticket.chave.to_lowercase();
    let aviso = format!("🎫 **{por}** abriu a sala do ticket [{}]({}): {}", ticket.chave, ticket.url, ticket.titulo);
    let nova = sala.clone();
    let criada = Area::escrever(Method::POST, h).escopo(Escopo::Jira)
        .rodar(&e, move |con, _, p| {
            let criar = !sala_existe(con, &nova)?;
            acesso::conferir_sala(con, p, &nova, criar)?;
            if criar {
                mensagem_sistema(con, &nova, &aviso)?;
            }
            Ok(criar)
        })
        .await?;
    let status = if criada { StatusCode::CREATED } else { StatusCode::OK };
    Ok((status, Json(json!({ "sala": sala, "criada": criada, "ticket": ticket }))))
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn site_sempre_https() {
        assert_eq!(endereco(" exemplo.atlassian.net/ "), "https://exemplo.atlassian.net");
        assert_eq!(endereco("http://exemplo.atlassian.net"), "https://exemplo.atlassian.net");
        assert_eq!(endereco("https://exemplo.atlassian.net/"), "https://exemplo.atlassian.net");
        assert_eq!(endereco("http://127.0.0.1:9000"), "http://127.0.0.1:9000");
        assert_eq!(endereco("http://127.0.0.1:9000@fora.com"), "https://127.0.0.1:9000@fora.com");
    }

    #[test]
    fn chaves_so_dos_projetos() {
        let j = Jira::novo("x.atlassian.net", "a@b.c".into(), "t".into(), "dev, OPS,dev", None);
        assert_eq!(j.projetos, ["DEV", "OPS"]);
        assert_eq!(j.chave(" dev-12 ").unwrap(), "DEV-12");
        for errada in ["ABC-1", "DEV-0", "DEV-1/..", "DEV", "D-1", ""] {
            assert_eq!(j.chave(errada).unwrap_err().codigo, "chave_invalida", "{errada}");
        }
    }

    #[test]
    fn cache_tem_teto_e_prazo() {
        let mut c = Cache::default();
        for i in 0..TICKETS_EM_CACHE + 20 {
            c.guardar(&format!("DEV-{i}"), None);
        }
        assert_eq!(c.tickets.len(), TICKETS_EM_CACHE);
        assert!(!c.tickets.contains_key("DEV-0"));
        assert_eq!(em_dia(c.tickets.get("DEV-500")), Some(None));
        assert_eq!(em_dia(Some(&(Instant::now(), 1))), None);
    }
}
