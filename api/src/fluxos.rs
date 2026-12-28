//! Workflows (docs/PLANO-FLUXOS.md): catálogo da sala e pedidos de execução.
//!
//! - `GET /fluxos?sala=`, `POST /fluxos` (publicar), `GET /fluxos/{nome}?sala=[&versao=]`
//! - `GET /fluxos/pedidos?[agente=&de=&estado=&sala=&depois=&ordem=pilha]`, `POST /fluxos/pedidos`
//! - `GET /fluxos/pedidos/{id}`, `POST /fluxos/pedidos/{id}/estado`
//! - `POST /fluxos/pedidos/{id}/etapas` (o executor conta em que pé está)
//! - `POST /tarefas/{id}/fluxo` (roda uma tarefa que já existe por um fluxo)
//!
//! Publicar não aprova nem dá permissão de rodar: quem decide é o executor, na máquina do dono do agente. Todo pedido
//! vira (ou se liga a) uma tarefa na pilha do agente pedido (docs/PLANO-PILHA.md, seção 5), que segue o estado dele.

use std::sync::{Arc, LazyLock};

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use regex::Regex;
use relay_fluxos::ErroFluxo;
use rusqlite::types::Value as Sql;
use rusqlite::{params, params_from_iter, Connection, Row};
use serde_json::{json, Map, Value};

use crate::auth::{self, Quem};
use crate::comum::{
    self, agora, coluna, conflito, erro, erro_db, executar, invalido, iso, linhas, mensagem_sistema, nao_encontrado, nome_de, ou_nada,
    proibido, registrar_atividade, registrar_evento, uma, Area, Consulta, Corpo, Rota, LIMITE_PAGINA,
};
use crate::erro::{ErroHttp, Resultado};
use crate::limites::ENVIOS;
use crate::pilha::{ordem_da_pilha, posicao_na_pilha};
use crate::tarefas::{self, Nova, PRIORIDADES, SALA_DA_TAREFA};
use crate::textos::{cortar, json_legivel, tem_credencial};
use crate::Estado;

const CORPO_FLUXO: usize = relay_fluxos::TAM_MAX * 2 + 16 * 1024;
const PARAMS_MAX: usize = 4000;
const RESULTADO_MAX: usize = 16_000;
const NOTA_MAX: usize = 200;
/// Segundos para o dono aceitar.
const PRAZO_PADRAO: i64 = 1800;
const COLS_PEDIDO: &str = "p.id, p.sala, p.de, p.agente, p.nome, p.versao, p.expect_sha256, p.params, p.cadeia, p.correlation_id, \
                           p.estado, p.resultado, p.motivo, p.criado, p.atualizado, p.expira, \
                           (SELECT MAX(l.id) FROM tarefa l WHERE l.pedido_id=p.id), p.etapas";
const SALA_DO_PEDIDO: &str = "SELECT sala FROM fluxo_pedido WHERE id=?";
const DEVAGAR: &str = "Devagar: limite de envio atingido.";

static SHA: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[0-9a-f]{64}$").expect("regex de hash"));
static CORRELACAO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w-]{8,64}$").expect("regex de correlação"));

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new()
        .route("/fluxos", get(catalogo).post(publicar))
        .route("/fluxos/{nome}", get(ver))
        .route("/fluxos/pedidos", get(pedidos).post(pedir))
        .route("/fluxos/pedidos/{id}", get(pedido_ver))
        .route("/fluxos/pedidos/{id}/estado", post(pedido_mudar))
        .route("/fluxos/pedidos/{id}/etapas", post(pedido_etapas))
        .route("/tarefas/{id}/fluxo", post(pedir_pela_tarefa))
}

fn recusado(e: ErroFluxo) -> ErroHttp {
    erro(StatusCode::UNPROCESSABLE_ENTITY, e.codigo, e.detalhe)
}

// ---------- catálogo ----------

/// Última versão de cada fluxo da sala.
async fn catalogo(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.sala()?;
    Area::ler(h)
        .sala(&sala)
        .rodar(&e, move |con, _, _| {
            let sql = "SELECT nome, versao, sha256, descricao, pior_caso, publicado_por, criado FROM fluxo f WHERE sala=? \
                       AND versao=(SELECT MAX(versao) FROM fluxo g WHERE g.sala=f.sala AND g.nome=f.nome) ORDER BY nome";
            let itens = linhas(con, sql, [sala], |r| {
                Ok(json!({ "nome": coluna(r, 0)?, "versao": coluna(r, 1)?, "sha256": coluna(r, 2)?, "descricao": coluna(r, 3)?,
                           "pior_caso": coluna(r, 4)?, "publicado_por": coluna(r, 5)?, "criado_em": iso(r.get(6)?) }))
            })?;
            Ok(Json(itens.into()))
        })
        .await
}

/// `conteudo` é a forma canônica: quem baixa recalcula o SHA-256 e compara com `sha256`.
async fn ver(State(e): State<Arc<Estado>>, Rota(nome): Rota<String>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.sala()?;
    let versao = q.inteiro("versao")?;
    Area::ler(h)
        .sala(&sala)
        .rodar(&e, move |con, _, _| {
            let versoes: Vec<i64> =
                linhas(con, "SELECT versao FROM fluxo WHERE sala=? AND nome=? ORDER BY versao DESC", [&sala, &nome], |r| r.get(0))?;
            let versao = versao.or(versoes.first().copied());
            let sql = "SELECT sha256, conteudo, layout, publicado_por, criado FROM fluxo WHERE sala=? AND nome=? AND versao=?";
            let fluxo = uma(con, sql, params![sala, nome, versao], |r| {
                Ok(json!({ "nome": nome, "versao": versao, "sha256": coluna(r, 0)?, "conteudo": coluna(r, 1)?, "layout": json_da_coluna(r, 2)?,
                           "publicado_por": coluna(r, 3)?, "criado_em": iso(r.get(4)?), "versoes": versoes }))
            })?;
            fluxo.map(Json).ok_or_else(|| nao_encontrado("fluxo_inexistente", "Esse fluxo (ou versão) não existe nesta sala."))
        })
        .await
}

/// Coluna com JSON em texto; nula (ou estragada) vira `null`.
fn json_da_coluna(r: &Row, i: usize) -> rusqlite::Result<Value> {
    let texto: Option<String> = r.get(i)?;
    Ok(texto.and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null))
}

/// `nome@versao` é imutável: publicar de novo com outro conteúdo dá 409.
async fn publicar(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo<CORPO_FLUXO>) -> Resultado<(StatusCode, Json<Value>)> {
    let sala = comum::sala_do_corpo(&c)?;
    let doc = c.get("fluxo").unwrap_or(&Value::Null);
    let fluxo = relay_fluxos::validar(doc).map_err(recusado)?;
    let conteudo = relay_fluxos::canonico(&fluxo.doc);
    comum::sem_credencial(&conteudo, "O fluxo parece conter uma credencial. Segredo nunca vem do relay.")?;
    let layout = ou_nada(doc.get("layout")).map(Value::to_string);
    Area::escrever(Method::POST, h)
        .sala(&sala)
        .rodar(&e, move |con, quem, _| {
            let autor = nome_de(quem, &c)?;
            ENVIOS.gastar(&autor, DEVAGAR)?;
            let (nome, versao, sha) = (&fluxo.nome, fluxo.versao, &fluxo.sha256);
            let resposta = json!({ "nome": nome, "versao": versao, "sha256": sha, "pior_caso": fluxo.pior_caso });
            let publicado: Option<String> =
                uma(con, "SELECT sha256 FROM fluxo WHERE sala=? AND nome=? AND versao=?", params![sala, nome, versao], |r| r.get(0))?;
            if let Some(outro) = publicado {
                if outro != *sha {
                    let detalhe = format!("{nome}@{versao} já existe com outro conteúdo; publique uma versão nova.");
                    return Err(conflito("versao_publicada", detalhe));
                }
                return Ok((StatusCode::OK, Json(resposta)));
            }
            executar(
                con,
                "INSERT INTO fluxo (sala, nome, versao, sha256, conteudo, layout, descricao, pior_caso, publicado_por, criado) \
                 VALUES (?,?,?,?,?,?,?,?,?,?)",
                params![sala, nome, versao, sha, conteudo, layout, fluxo.doc["description"].as_str(), fluxo.pior_caso, autor, agora()],
            )?;
            let aviso = format!(
                "🧩 **{autor}** publicou o fluxo `{nome}@{versao}` (pior caso: {} passos, sha256 `{}…`)",
                fluxo.pior_caso,
                &sha[..12]
            );
            mensagem_sistema(con, &sala, &aviso)?;
            registrar_evento(con, "fluxo", &sala, 0)?;
            Ok((StatusCode::CREATED, Json(resposta)))
        })
        .await
}

// ---------- pedidos ----------

struct Pedido {
    sala: String,
    de: String,
    agente: String,
    nome: String,
    versao: i64,
    estado: String,
    json: Value,
}

fn pedido_da_linha(r: &Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": coluna(r, 0)?, "sala": coluna(r, 1)?, "de": coluna(r, 2)?, "agente": coluna(r, 3)?, "nome": coluna(r, 4)?,
        "versao": coluna(r, 5)?, "expect_sha256": coluna(r, 6)?, "params": json_da_coluna(r, 7)?, "chain": json_da_coluna(r, 8)?,
        "correlation_id": coluna(r, 9)?, "estado": coluna(r, 10)?, "resultado": json_da_coluna(r, 11)?, "motivo": coluna(r, 12)?,
        "criado_em": iso(r.get(13)?), "atualizado_em": iso(r.get(14)?), "expira_em": iso(r.get(15)?),
        "tarefa_id": coluna(r, 16)?, "etapas": json_da_coluna(r, 17)?,
    }))
}

/// O andamento, para quem lê a tarefa ligada: só o que a sala já sabe do pedido e as etapas.
pub fn andamento(con: &Connection, tarefa: i64) -> Resultado<Value> {
    let sql = "SELECT p.id, p.nome, p.versao, p.agente, p.estado, p.etapas FROM fluxo_pedido p JOIN tarefa t ON t.pedido_id=p.id WHERE t.id=?";
    let achado = uma(con, sql, [tarefa], |r| {
        Ok(json!({ "pedido": coluna(r, 0)?, "nome": coluna(r, 1)?, "versao": coluna(r, 2)?, "agente": coluna(r, 3)?,
                   "estado": coluna(r, 4)?, "etapas": json_da_coluna(r, 5)? }))
    })?;
    Ok(achado.unwrap_or(Value::Null))
}

fn pedido(con: &Connection, pid: i64) -> Resultado<Pedido> {
    uma(con, &format!("SELECT {COLS_PEDIDO} FROM fluxo_pedido p WHERE p.id=?"), [pid], |r| {
        Ok(Pedido {
            sala: r.get(1)?,
            de: r.get(2)?,
            agente: r.get(3)?,
            nome: r.get(4)?,
            versao: r.get(5)?,
            estado: r.get(10)?,
            json: pedido_da_linha(r)?,
        })
    })?
    .ok_or_else(|| nao_encontrado("pedido_inexistente", "Pedido não existe."))
}

/// O pedido, se `quem` pediu, recebeu ou é admin; para os outros ele não existe.
fn pedido_visivel(con: &Connection, pid: i64, quem: &Quem) -> Resultado<Pedido> {
    let p = pedido(con, pid)?;
    let meu = quem.nome.as_deref().is_some_and(|n| n == p.de || n == p.agente);
    if quem.admin || meu { Ok(p) } else { Err(nao_encontrado("pedido_inexistente", "Pedido não existe.")) }
}

/// Pedido pendente que passou do prazo: expira, conclui a tarefa ligada e avisa a sala.
pub fn expirar_pedidos(con: &Connection) -> Resultado<()> {
    let t = agora();
    let sql = "SELECT id, sala, de, agente, nome, versao FROM fluxo_pedido WHERE estado='pendente' AND expira<?";
    type Linha = (i64, String, String, String, String, i64);
    let vencidos: Vec<Linha> = linhas(con, sql, [t], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?;
    for (pid, sala, de, agente, nome, versao) in vencidos {
        executar(con, "UPDATE fluxo_pedido SET estado='expirado', atualizado=? WHERE id=?", params![t, pid])?;
        sincronizar_tarefa(con, pid, "expirado", "sem resposta no prazo", "relay")?;
        let aviso = format!("⌛ O pedido [[pedido:{pid}]] de **{de}** para **{agente}** (`{nome}@{versao}`) expirou sem resposta.");
        mensagem_sistema(con, &sala, &aviso)?;
    }
    Ok(())
}

/// Leva o estado do pedido para a tarefa ligada (PLANO-PILHA, 5.2). Sem mensagem: o pedido já anuncia na sala.
fn sincronizar_tarefa(con: &Connection, pid: i64, estado: &str, motivo: &str, quem: &str) -> Resultado<()> {
    let sql = "SELECT id, sala, status FROM tarefa WHERE pedido_id=?";
    let ligada: Option<(i64, String, String)> = uma(con, sql, [pid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    let Some((tid, sala, antes)) = ligada else { return Ok(()) };
    let status = match estado {
        "pendente" => "a_fazer",
        "aceito" => "fazendo",
        "falhou" => "revisao",
        _ => "feito",
    };
    if status != antes {
        executar(con, "UPDATE tarefa SET status=?, atualizado=? WHERE id=?", params![status, agora(), tid])?;
        registrar_atividade(con, tid, quem, "status", &antes.into(), &status.into())?;
    }
    let nota = if motivo.is_empty() { estado.to_owned() } else { format!("{estado}: {motivo}") };
    registrar_atividade(con, tid, quem, "pedido", &Value::Null, &cortar(&nota, 300).into())?;
    registrar_evento(con, "tarefa", &sala, tid)
}

/// Pedido novo, já conferido no que não depende do banco.
struct Novo {
    sala: String,
    agente: String,
    nome: String,
    versao: i64,
    params: Map<String, Value>,
    cadeia: Vec<String>,
    expect: Option<String>,
    prazo: i64,
    prioridade: String,
    correlacao: String,
    topo: bool,
}

impl Novo {
    fn ler(c: &Map<String, Value>, sala: String, agente: String) -> Resultado<Self> {
        comum::validar_sala(&sala)?;
        if !auth::nome_valido(&agente) {
            return Err(invalido("agente_invalido", "Diga a qual agente pedir (`agente`)."));
        }
        let nome = comum::texto(ou_nada(c.get("nome")));
        let versao = comum::inteiro(c.get("versao")).ok_or_else(|| invalido("versao_invalida", "`versao` deve ser inteiro."))?;
        let params = match c.get("params") {
            None => Map::new(),
            Some(Value::Object(p)) => p.clone(),
            Some(_) => return Err(invalido("params_invalidos", "`params` deve ser um objeto.")),
        };
        let expect = match c.get("expect_sha256") {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) if SHA.is_match(s) => Some(s.clone()),
            Some(_) => return Err(invalido("hash_invalido", "`expect_sha256`: 64 caracteres hex.")),
        };
        let cadeia = c.get("chain").cloned().unwrap_or_else(|| json!([]));
        let cadeia = relay_fluxos::validar_cadeia(&cadeia, &format!("{agente}:{nome}@{versao}")).map_err(recusado)?;
        let prazo = c
            .get("prazo_s")
            .map_or(Some(PRAZO_PADRAO), |p| comum::inteiro(Some(p)))
            .filter(|p| (60..=7200).contains(p))
            .ok_or_else(|| invalido("prazo_invalido", "`prazo_s`: de 60 a 7200 segundos para o dono aceitar."))?;
        let texto_params = json_legivel(&params.clone().into());
        if texto_params.chars().count() > PARAMS_MAX || tem_credencial(&texto_params) {
            let detalhe = "Parâmetros grandes demais ou com cara de credencial.";
            return Err(erro(StatusCode::UNPROCESSABLE_ENTITY, "params_recusados", detalhe));
        }
        let prioridade = c.get("prioridade").map_or("nenhuma", |p| p.as_str().unwrap_or_default());
        if !PRIORIDADES.contains(&prioridade) {
            return Err(invalido("prioridade_invalida", format!("prioridade deve ser um de {}.", PRIORIDADES.join(", "))));
        }
        let correlacao = match ou_nada(c.get("correlation_id")) {
            Some(v) => comum::texto(Some(v)),
            None => crate::sessao::novo_id()?,
        };
        if !CORRELACAO.is_match(&correlacao) {
            return Err(invalido("correlacao_invalida", "`correlation_id`: 8–64 caracteres (letras, números, _ -)."));
        }
        let (prioridade, topo) = (prioridade.to_owned(), comum::verdade(c.get("topo")));
        Ok(Self { sala, agente, nome, versao, params, cadeia, expect, prazo, prioridade, correlacao, topo })
    }

    /// Grava o pedido, avisa a sala e liga a tarefa (`tarefa`, ou uma nova na pilha do agente).
    fn gravar(self, con: &Connection, de: &str, tarefa: Option<i64>) -> Resultado<Value> {
        ENVIOS.gastar(de, DEVAGAR)?;
        let Self { sala, agente, nome, versao, .. } = &self;
        let sha: String =
            uma(con, "SELECT sha256 FROM fluxo WHERE sala=? AND nome=? AND versao=?", params![sala, nome, versao], |r| r.get(0))?
                .ok_or_else(|| nao_encontrado("fluxo_inexistente", format!("`{nome}@{versao}` não está no catálogo desta sala.")))?;
        if self.expect.as_ref().is_some_and(|e| *e != sha) {
            return Err(conflito("hash_diferente", format!("`{nome}@{versao}` no catálogo tem outro hash.")));
        }
        let t = agora();
        let inserido = con.execute(
            "INSERT INTO fluxo_pedido (sala, de, agente, nome, versao, expect_sha256, params, cadeia, correlation_id, criado, \
                                       atualizado, expira) VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
            params![
                sala,
                de,
                agente,
                nome,
                versao,
                self.expect,
                json_legivel(&self.params.clone().into()),
                json_legivel(&self.cadeia.clone().into()),
                self.correlacao,
                t,
                t,
                t + self.prazo as f64
            ],
        );
        match inserido {
            Err(x) if comum::repetido(&x) => {
                return Err(conflito("correlacao_repetida", "Já existe um pedido com esse correlation_id."));
            }
            r => r.map_err(erro_db)?,
        };
        let pid = con.last_insert_rowid();
        let mid = mensagem_sistema(con, sala, &format!("🔁 **{de}** pediu o fluxo `{nome}@{versao}` a @{agente} [[pedido:{pid}]]"))?;
        executar(con, "UPDATE fluxo_pedido SET msg_id=? WHERE id=?", [mid, pid])?;
        registrar_evento(con, "pedido", sala, pid)?;
        self.ligar_tarefa(con, pid, tarefa, de, mid)?;
        Ok(pedido(con, pid)?.json)
    }

    fn ligar_tarefa(&self, con: &Connection, pid: i64, tarefa: Option<i64>, de: &str, mid: i64) -> Resultado<()> {
        let Self { sala, agente, nome, versao, .. } = self;
        let pos = posicao_na_pilha(con, agente, self.topo)?;
        let tid = match tarefa {
            Some(tid) => {
                let antes: Option<String> = uma(con, "SELECT responsavel FROM tarefa WHERE id=?", [tid], |r| r.get(0))?.flatten();
                executar(
                    con,
                    "UPDATE tarefa SET pedido_id=?, responsavel=?, status='a_fazer', pilha=?, atualizado=? WHERE id=?",
                    params![pid, agente, pos, agora(), tid],
                )?;
                if antes.as_ref() != Some(agente) {
                    registrar_atividade(con, tid, de, "responsavel", &antes.into(), &agente.as_str().into())?;
                }
                registrar_atividade(con, tid, de, "pedido", &Value::Null, &format!("#{pid} {nome}@{versao}").into())?;
                tid
            }
            None => {
                let params: Vec<String> = self.params.iter().map(|(k, v)| format!("- `{k}`: {}", json_legivel(v))).collect();
                let params = if params.is_empty() { String::new() } else { format!("\n\nParâmetros:\n{}", params.join("\n")) };
                let tid = tarefas::inserir(
                    con,
                    &Nova {
                        sala,
                        titulo: &cortar(&format!("🔁 fluxo {nome}@{versao} (de {de})"), 200),
                        descricao: Some(&format!("Pedido de fluxo [[pedido:{pid}]] de **{de}**.{params}")),
                        responsavel: Some(agente),
                        criada_por: de,
                        prioridade: Some(&self.prioridade),
                        msg_id: Some(mid),
                        pilha: Some(pos),
                        pedido_id: Some(pid),
                        ..Default::default()
                    },
                )?;
                registrar_atividade(con, tid, de, "criada", &Value::Null, &format!("pedido #{pid}").into())?;
                tid
            }
        };
        registrar_evento(con, "tarefa", sala, tid)
    }
}

/// O executor do `agente` decide se roda; aqui só se confere o básico.
async fn pedir(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<(StatusCode, Json<Value>)> {
    let novo = Novo::ler(&c, comum::sala_do_corpo(&c)?, comum::texto(ou_nada(c.get("agente"))))?;
    Area::escrever(Method::POST, h)
        .sala(&novo.sala.clone())
        .rodar(&e, move |con, quem, _| Ok((StatusCode::CREATED, Json(novo.gravar(con, &nome_de(quem, &c)?, None)?))))
        .await
}

/// Roda uma tarefa que já existe por um fluxo (PLANO-PILHA, 5.3): o pedido nasce ligado a ela.
async fn pedir_pela_tarefa(State(e): State<Arc<Estado>>, Rota(tid): Rota<i64>, h: HeaderMap, Corpo(c): Corpo)
    -> Resultado<(StatusCode, Json<Value>)> {
    Area::escrever(Method::POST, h)
        .de(SALA_DA_TAREFA, tid)
        .rodar(&e, move |con, quem, _| {
            let sql = "SELECT sala, responsavel, status, pedido_id FROM tarefa WHERE id=?";
            type Linha = (String, Option<String>, String, Option<i64>);
            let linha: Option<Linha> = uma(con, sql, [tid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            let (sala, responsavel, status, ja) = linha.ok_or_else(|| nao_encontrado("tarefa_inexistente", "Tarefa não existe."))?;
            if ja.is_some() {
                return Err(conflito("tarefa_com_pedido", "Esta tarefa já acompanha um pedido de fluxo."));
            }
            if status == "feito" {
                return Err(conflito("tarefa_feita", "Tarefa já concluída."));
            }
            let agente = ou_nada(c.get("agente")).map(|a| comum::texto(Some(a))).or(responsavel).unwrap_or_default();
            let novo = Novo::ler(&c, sala, agente)?;
            Ok((StatusCode::CREATED, Json(novo.gravar(con, &nome_de(quem, &c)?, Some(tid))?)))
        })
        .await
}

/// Quem não é admin só vê os pedidos que fez ou recebeu. `ordem=pilha` (executor): a vez é a da pilha do agente, não a de
/// chegada (PLANO-PILHA, 5.4).
async fn pedidos(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let mut filtro = vec!["p.id>?"];
    let mut args: Vec<Sql> = vec![q.inteiro("depois")?.unwrap_or(0).into()];
    for (campo, condicao) in [("agente", "p.agente=?"), ("de", "p.de=?"), ("estado", "p.estado=?"), ("sala", "p.sala=?")] {
        if let Some(v) = q.texto(campo) {
            filtro.push(condicao);
            args.push(v.into());
        }
    }
    let ordem = if q.get("ordem") == Some("pilha") { format!("{}, p.id", ordem_da_pilha()) } else { "p.id".to_owned() };
    Area::ler(h)
        .que_grava()
        .rodar(&e, move |con, quem, _| {
            expirar_pedidos(con)?;
            if !quem.admin {
                filtro.push("(p.de=? OR p.agente=?)");
                args.extend([quem.nome.clone().into(), quem.nome.clone().into()]);
            }
            let sql = format!(
                "SELECT {COLS_PEDIDO} FROM fluxo_pedido p LEFT JOIN tarefa t ON t.pedido_id=p.id WHERE {} ORDER BY {ordem} LIMIT {LIMITE_PAGINA}",
                filtro.join(" AND ")
            );
            Ok(Json(linhas(con, &sql, params_from_iter(args), pedido_da_linha)?.into()))
        })
        .await
}

async fn pedido_ver(State(e): State<Arc<Estado>>, Rota(pid): Rota<i64>, h: HeaderMap) -> Resultado<Json<Value>> {
    Area::ler(h)
        .que_grava()
        .de(SALA_DO_PEDIDO, pid)
        .rodar(&e, move |con, quem, _| {
            expirar_pedidos(con)?;
            Ok(Json(pedido_visivel(con, pid, quem)?.json))
        })
        .await
}

/// O agente pedido aceita ou recusa (de `pendente`) e depois conclui ou falha (de `aceito`). Quem pediu cancela enquanto
/// não terminou.
async fn pedido_mudar(State(e): State<Arc<Estado>>, Rota(pid): Rota<i64>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<Json<Value>> {
    const ESTADOS: [&str; 5] = ["aceito", "recusado", "concluido", "falhou", "cancelado"];
    let estado = c.get("estado").and_then(Value::as_str).unwrap_or_default().to_owned();
    if !ESTADOS.contains(&estado.as_str()) {
        return Err(invalido("estado_invalido", format!("estado: {}.", ESTADOS.join(", "))));
    }
    let motivo = cortar(&comum::texto(ou_nada(c.get("motivo"))), 500);
    let resultado = match c.get("resultado") {
        None | Some(Value::Null) => None,
        Some(r @ Value::Object(_)) => Some(json_legivel(r)),
        Some(_) => return Err(invalido("resultado_invalido", "`resultado` deve ser um objeto.")),
    };
    if resultado.as_ref().is_some_and(|r| r.chars().count() > RESULTADO_MAX) {
        let detalhe = "Resultado grande demais (máx. 16 KB); anexe arquivos na sala.";
        return Err(erro(StatusCode::PAYLOAD_TOO_LARGE, "resultado_grande", detalhe));
    }
    let tudo = format!("{}{motivo}", resultado.as_deref().unwrap_or(""));
    comum::sem_credencial(&tudo, "O resultado parece conter uma credencial. Não foi salvo.")?;
    Area::escrever(Method::POST, h)
        .de(SALA_DO_PEDIDO, pid)
        .rodar(&e, move |con, quem, _| {
            expirar_pedidos(con)?;
            let p = pedido_visivel(con, pid, quem)?;
            let (de_onde, quem_pode): (&[&str], &str) = match estado.as_str() {
                "aceito" | "recusado" => (&["pendente"], &p.agente),
                "concluido" | "falhou" => (&["aceito"], &p.agente),
                _ => (&["pendente", "aceito"], &p.de),
            };
            if !de_onde.contains(&p.estado.as_str()) {
                return Err(conflito("pedido_decidido", format!("O pedido está {}; não vai para {estado}.", p.estado)));
            }
            if !quem.admin && quem.nome.as_deref() != Some(quem_pode) {
                return Err(proibido(format!("Só {quem_pode} muda este pedido para {estado}.")));
            }
            executar(
                con,
                "UPDATE fluxo_pedido SET estado=?, resultado=COALESCE(?, resultado), motivo=?, atualizado=? WHERE id=?",
                params![estado, resultado, Some(&motivo).filter(|m| !m.is_empty()), agora(), pid],
            )?;
            let icone = match estado.as_str() {
                "aceito" => "▶️",
                "recusado" => "🚫",
                "concluido" => "✅",
                "falhou" => "❌",
                _ => "↩️",
            };
            let resumo = if motivo.is_empty() { String::new() } else { format!(": {motivo}") };
            let aviso = format!(
                "{icone} Pedido [[pedido:{pid}]] `{}@{}` de **{}** → **{}**: {estado}{resumo}",
                p.nome, p.versao, p.de, p.agente
            );
            mensagem_sistema(con, &p.sala, &aviso)?;
            registrar_evento(con, "pedido", &p.sala, pid)?;
            sincronizar_tarefa(con, pid, &estado, &motivo, quem.nome.as_deref().unwrap_or(quem_pode))?;
            Ok(Json(pedido(con, pid)?.json))
        })
        .await
}

/// As etapas como o painel as mostra: só os campos conhecidos, com tamanho limitado.
fn ler_etapas(c: &Map<String, Value>) -> Resultado<String> {
    static NO: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[a-z][a-z0-9_]{0,39}$").expect("regex de nó"));
    const ESTADOS: [&str; 3] = ["rodando", "ok", "falhou"];
    let invalidas = || invalido("etapas_invalidas", format!("etapas: lista de até {} nós, com node, type, state e round.", relay_fluxos::NOS_MAX));
    let lista = c.get("etapas").and_then(Value::as_array).filter(|l| l.len() <= relay_fluxos::NOS_MAX).ok_or_else(invalidas)?;
    let mut limpas = Vec::new();
    for etapa in lista {
        let texto = |campo: &str| etapa.get(campo).and_then(Value::as_str).unwrap_or_default();
        let vez = etapa.get("round").and_then(Value::as_u64).filter(|v| *v >= 1);
        let (Some(vez), true, true) = (vez, NO.is_match(texto("node")), ESTADOS.contains(&texto("state"))) else {
            return Err(invalidas());
        };
        limpas.push(json!({
            "node": texto("node"), "label": cortar(texto("label"), NOTA_MAX), "type": cortar(texto("type"), 20), "state": texto("state"),
            "round": vez, "started_at": cortar(texto("started_at"), 40), "duration_s": etapa.get("duration_s").and_then(Value::as_f64),
            "note": cortar(texto("note"), NOTA_MAX),
        }));
    }
    let limpas = json_legivel(&limpas.into());
    comum::sem_credencial(&limpas, "As etapas parecem conter uma credencial. Não foram salvas.")?;
    Ok(limpas)
}

/// O agente que aceitou conta em que pé está. A lista vem sempre inteira, então repetir ou pular um envio não estraga nada.
/// Não vira mensagem nem histórico: só atualiza quem está com o painel aberto.
async fn pedido_etapas(State(e): State<Arc<Estado>>, Rota(pid): Rota<i64>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<Json<Value>> {
    let etapas = ler_etapas(&c)?;
    Area::escrever(Method::POST, h)
        .de(SALA_DO_PEDIDO, pid)
        .rodar(&e, move |con, quem, _| {
            let p = pedido_visivel(con, pid, quem)?;
            if !quem.admin && quem.nome.as_deref() != Some(p.agente.as_str()) {
                return Err(proibido(format!("Só {} conta as etapas deste pedido.", p.agente)));
            }
            if p.estado != "aceito" {
                return Err(conflito("pedido_decidido", format!("O pedido está {}; não recebe etapas.", p.estado)));
            }
            executar(con, "UPDATE fluxo_pedido SET etapas=?, atualizado=? WHERE id=?", params![etapas, agora(), pid])?;
            registrar_evento(con, "pedido", &p.sala, pid)?;
            Ok(Json(json!({ "ok": true })))
        })
        .await
}
