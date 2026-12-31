//! Memória da sala (docs/PLANO.md): fatos com origem e versões, os nomes que valem pela mesma coisa e o grafo.
//!
//! - `GET /fatos?sala=[&q=][&sujeito=][&historico=1][&limite=]`, `POST /fatos`
//! - `GET /fatos/candidatos?sala=`, `GET /fatos/{id}` (com a cadeia de versões)
//! - `POST /fatos/{id}/confirmar|rejeitar` (humano que participou da reunião)
//! - `GET|POST|DELETE /memoria/aliases`, `POST /memoria/aliases/decidir`, `GET /memoria/aliases/sugestoes`
//! - `GET /memoria/grafo?sala=&sujeito=X | centro=agente:NOME [&profundidade=2]`

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::{Arc, LazyLock};

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use regex::Regex;
use rusqlite::types::Value as Sql;
use rusqlite::{params, params_from_iter, Connection, Row};
use serde_json::{json, Map, Value};

use crate::auth;
use crate::acesso::{self, Escopo};
use crate::comum::{
    self, agora, coluna, conflito, erro, erro_db, executar, humano_confirmado, invalido, iso, linhas, marcas, mensagem_sistema, nao_encontrado,
    nome_de, ou_nada, proibido, registrar_evento, uma, Area, Consulta, Corpo, Rota,
};
use crate::erro::{ErroHttp, Resultado};
use crate::limites::FATOS;
use crate::reunioes::reuniao;
use crate::textos::{consulta_fts, normalizar, titulo_seguro};
use crate::Estado;

const LIMITE_MAX: i64 = 500;
/// Fatos propostos numa ata.
pub const MAX_FATOS_ATA: usize = 20;
const ORIGENS: [&str; 4] = ["msg", "ata", "tarefa", "arquivo"];
const ALIAS_MAX_SALA: i64 = 200;
/// Agente juntando nomes num nó com tantos fatos (ou mais) vira candidato: juntar errado contamina o grafo.
const ALIAS_TRAVA_FATOS: i64 = 20;
const GRAFO_MAX_ARESTAS: usize = 50;
const SUGESTOES_MAX: usize = 50;
const ARTIGOS: [&str; 6] = ["o", "a", "os", "as", "um", "uma"];
const COLUNAS: &str = "f.id, f.sala, f.sujeito, f.predicado, f.objeto, f.origem_tipo, f.origem_id, f.estado, f.superado_por, f.autor, \
                       f.confirmado_por, f.criado, f.supera, f.nivel";
const SALA_DO_FATO: &str = "SELECT sala, nivel FROM fato WHERE id=?";

static SUFIXO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[-_ ](mcp|app|web|server|servidor)$").expect("regex de sufixo"));
static SEPARADOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[-_\s]+").expect("regex de separador"));

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new()
        .route("/fatos", get(listar).post(registrar))
        .route("/fatos/candidatos", get(candidatos))
        .route("/fatos/{id}", get(ver))
        .route("/fatos/{id}/confirmar", post(confirmar))
        .route("/fatos/{id}/rejeitar", post(rejeitar))
        .route("/memoria/aliases", get(aliases).post(alias_criar).delete(alias_apagar))
        .route("/memoria/aliases/decidir", post(alias_decidir))
        .route("/memoria/aliases/sugestoes", get(sugestoes))
        .route("/memoria/grafo", get(grafo))
}

fn requer_humano(detalhe: &str) -> ErroHttp {
    erro(StatusCode::FORBIDDEN, "requer_humano", detalhe)
}

// ---------- fatos ----------

fn fato_da_linha(r: &Row) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": coluna(r, 0)?, "sala": coluna(r, 1)?, "sujeito": coluna(r, 2)?, "predicado": coluna(r, 3)?, "objeto": coluna(r, 4)?,
        "origem": { "tipo": coluna(r, 5)?, "id": coluna(r, 6)? }, "estado": coluna(r, 7)?, "superado_por": coluna(r, 8)?,
        "autor": coluna(r, 9)?, "confirmado_por": coluna(r, 10)?, "criado_em": iso(r.get(11)?), "supera": coluna(r, 12)?, "nivel": coluna(r, 13)?,
    }))
}

fn fato(con: &Connection, fid: i64) -> Resultado<Value> {
    uma(con, &format!("SELECT {COLUNAS} FROM fato f WHERE f.id=?"), [fid], fato_da_linha)?
        .ok_or_else(|| nao_encontrado("fato_inexistente", "Fato não existe."))
}

/// O que se afirma, já conferido (tamanho e credencial).
pub struct Campos {
    pub sujeito: String,
    pub predicado: String,
    pub objeto: String,
    /// Fato da mesma sala que este substitui.
    pub supera: Option<i64>,
}

impl Campos {
    pub fn ler(c: &Map<String, Value>) -> Resultado<Self> {
        let campo = |nome: &str, maximo: usize| {
            let v = comum::texto_limpo(c.get(nome));
            if !(1..=maximo).contains(&v.chars().count()) {
                return Err(invalido(format!("{nome}_invalido"), format!("{nome}: 1–{maximo} caracteres.")));
            }
            comum::sem_credencial(&v, "O fato parece conter uma credencial. Não foi registrado.")?;
            Ok(v)
        };
        let (sujeito, predicado, objeto) = (campo("sujeito", 120)?, campo("predicado", 120)?, campo("objeto", 500)?);
        let supera = match c.get("supera") {
            None | Some(Value::Null) => None,
            v => Some(comum::inteiro(v).ok_or_else(|| invalido("supera_invalido", "supera deve ser o id de um fato."))?),
        };
        Ok(Self { sujeito, predicado, objeto, supera })
    }
}

/// Só se supera a versão vigente de um fato da mesma sala.
pub fn checar_supera(con: &Connection, sala: &str, supera: Option<i64>) -> Resultado<()> {
    let Some(id) = supera else { return Ok(()) };
    let antigo: Option<(String, String)> = uma(con, "SELECT sala, estado FROM fato WHERE id=?", [id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    match antigo {
        Some((s, estado)) if s == sala => {
            if estado == "vigente" {
                return Ok(());
            }
            Err(conflito("fato_nao_vigente", "Esse fato já foi superado; supere a versão vigente."))
        }
        _ => Err(invalido("supera_inexistente", "O fato a superar não existe nesta sala.")),
    }
}

/// Grava o fato já na busca. `origem`: tipo e id de onde ele saiu.
pub fn inserir_fato(con: &Connection, sala: &str, c: &Campos, origem: (&str, &str), estado: &str, autor: &str) -> Resultado<i64> {
    executar(
        con,
        "INSERT INTO fato (sala, sujeito, predicado, objeto, origem_tipo, origem_id, estado, autor, criado, supera, sujeito_norm, objeto_norm) \
         VALUES (?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            sala,
            c.sujeito,
            c.predicado,
            c.objeto,
            origem.0,
            origem.1,
            estado,
            autor,
            agora(),
            c.supera,
            normalizar(&c.sujeito),
            normalizar(&c.objeto)
        ],
    )?;
    let fid = con.last_insert_rowid();
    let sql = "INSERT INTO fato_busca (rowid, sujeito, predicado, objeto) VALUES (?,?,?,?)";
    executar(con, sql, params![fid, c.sujeito, c.predicado, c.objeto])?;
    Ok(fid)
}

/// Marca `supera` como superado por `novo`. Se outro pedido fez isso no meio, 409 e nada fica gravado.
pub fn superar(con: &Connection, novo: i64, supera: Option<i64>) -> Resultado<()> {
    let Some(antigo) = supera else { return Ok(()) };
    let sql = "UPDATE fato SET estado='superado', superado_por=? WHERE id=? AND estado='vigente'";
    if executar(con, sql, [novo, antigo])? == 0 {
        return Err(conflito("fato_nao_vigente", "Esse fato acabou de ser superado; supere a versão vigente."));
    }
    Ok(())
}

/// Busca nos fatos da sala: `q` (texto livre), `sujeito` (todos os nomes do mesmo nó) e `historico=1` (inclui superados).
async fn listar(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.sala()?;
    let limite = q.inteiro("limite")?.filter(|l| *l != 0).unwrap_or(10).clamp(1, LIMITE_MAX);
    Area::ler(h).escopo(Escopo::MemoriaLer)
        .sala(&sala)
        .rodar(&e, move |con, _, p| {
            let hab = acesso::habilitacao_na_sala(con, p, &sala)?;
            let livre = q.get("q").unwrap_or("");
            let termo = consulta_fts(livre);
            if !livre.trim().is_empty() && termo.is_empty() {
                return Ok(Json(json!([]))); // só símbolos: nada a buscar, em vez de listar tudo
            }
            let mut filtro = vec!["f.sala=?".to_owned(), format!("COALESCE(f.nivel,0) <= {hab}")];
            let mut args: Vec<Sql> = vec![sala.clone().into()];
            if !q.ligado("historico") {
                filtro.push("f.estado='vigente'".into());
            }
            if let Some(sujeito) = q.get("sujeito") {
                let norm = normalizar(sujeito);
                let raiz = Aliases::da_sala(con, &sala)?.raiz(&norm).to_owned();
                let nomes = nomes_do_no(con, &sala, &raiz)?;
                filtro.push(format!("f.sujeito_norm IN ({})", marcas(nomes.len())));
                args.extend(nomes.into_iter().map(Sql::from));
            }
            let filtro = filtro.join(" AND ");
            let sql = if termo.is_empty() {
                format!("SELECT {COLUNAS} FROM fato f WHERE {filtro} ORDER BY f.criado DESC LIMIT ?")
            } else {
                args.insert(0, termo.into());
                format!(
                    "SELECT {COLUNAS} FROM fato_busca JOIN fato f ON f.id=fato_busca.rowid WHERE fato_busca MATCH ? AND {filtro} \
                     ORDER BY bm25(fato_busca), f.criado DESC LIMIT ?"
                )
            };
            args.push(limite.into());
            Ok(Json(linhas(con, &sql, params_from_iter(args), fato_da_linha)?.into()))
        })
        .await
}

/// Fatos propostos em atas que ainda esperam um humano.
async fn candidatos(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.sala()?;
    Area::ler(h).escopo(Escopo::MemoriaLer)
        .sala(&sala)
        .rodar(&e, move |con, _, p| {
            let hab = acesso::habilitacao_na_sala(con, p, &sala)?;
            let sql = format!(
                "SELECT {COLUNAS} FROM fato f WHERE f.sala=? AND f.estado='candidato' AND COALESCE(f.nivel,0) <= {hab} ORDER BY f.id"
            );
            Ok(Json(linhas(con, &sql, [sala], fato_da_linha)?.into()))
        })
        .await
}

/// O fato, as versões que ele superou e as que o superaram.
async fn ver(State(e): State<Arc<Estado>>, Rota(fid): Rota<i64>, h: HeaderMap) -> Resultado<Json<Value>> {
    Area::ler(h).escopo(Escopo::MemoriaLer)
        .de(SALA_DO_FATO, fid)
        .rodar(&e, move |con, _, _| {
            let mut f = fato(con, fid)?;
            let mut vistos = HashSet::from([fid]);
            let anterior = |id: i64| uma(con, &format!("SELECT {COLUNAS} FROM fato f WHERE f.superado_por=?"), [id], fato_da_linha);
            let (mut antes, mut atual) = (Vec::new(), fid);
            while let Some(v) = anterior(atual)? {
                atual = v["id"].as_i64().unwrap_or_default();
                if !vistos.insert(atual) {
                    break;
                }
                antes.push(v);
            }
            let (mut depois, mut proximo) = (Vec::new(), f["superado_por"].as_i64());
            while let Some(id) = proximo.filter(|id| vistos.insert(*id)) {
                let Some(v) = uma(con, &format!("SELECT {COLUNAS} FROM fato f WHERE f.id=?"), [id], fato_da_linha)? else { break };
                proximo = v["superado_por"].as_i64();
                depois.push(v);
            }
            f["versoes_anteriores"] = antes.into();
            f["versoes_seguintes"] = depois.into();
            Ok(Json(f))
        })
        .await
}

/// A origem existe, é desta sala e é pública (mensagem privada não vira fato da sala).
fn validar_origem(con: &Connection, sala: &str, tipo: &str, oid: &str) -> Resultado<()> {
    type Linha = (Option<String>, Option<String>);
    let ler = |r: &Row| Ok((r.get(0)?, r.get(1)?));
    let linha: Option<Linha> = if tipo == "arquivo" {
        uma(con, "SELECT m.sala, m.para FROM arquivo a JOIN msg m ON m.id=a.msg_id WHERE a.id=?", [oid], ler)?
    } else {
        let id = Some(oid)
            .filter(|o| o.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|o| o.parse::<i64>().ok())
            .ok_or_else(|| invalido("origem_invalida", "origem_id deve ser o id numérico da origem."))?;
        let sql = match tipo {
            "msg" => "SELECT sala, para FROM msg WHERE id=?",
            "ata" => "SELECT sala, NULL FROM reuniao WHERE id=? AND estado='encerrada'",
            _ => "SELECT sala, NULL FROM tarefa WHERE id=?",
        };
        uma(con, sql, [id], ler)?
    };
    let Some((onde, para)) = linha else {
        let detalhe = format!("Origem {tipo} {oid} não existe (ata: só de reunião encerrada).");
        return Err(invalido("origem_inexistente", detalhe));
    };
    if onde.as_deref() != Some(sala) {
        return Err(invalido("origem_outra_sala", "A origem é de outra sala."));
    }
    if para.is_some() {
        return Err(invalido("origem_privada", "Mensagem privada não pode ser origem de fato da sala."));
    }
    Ok(())
}

async fn registrar(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<(StatusCode, Json<Value>)> {
    let sala = comum::sala_do_corpo(&c)?;
    let campos = Campos::ler(&c)?;
    let tipo = c.get("origem_tipo").and_then(Value::as_str).unwrap_or_default().to_owned();
    let oid = comum::texto(ou_nada(c.get("origem_id"))).trim().to_owned();
    if !ORIGENS.contains(&tipo.as_str()) || oid.is_empty() {
        let detalhe = format!("Todo fato precisa de origem: origem_tipo ({}) e origem_id.", ORIGENS.join(", "));
        return Err(invalido("origem_obrigatoria", detalhe));
    }
    Area::escrever(Method::POST, h).escopo(Escopo::MemoriaEscrever)
        .sala(&sala)
        .rodar(&e, move |con, quem, _| {
            let autor = nome_de(quem, &c)?;
            FATOS.gastar(&autor, "Devagar: limite de fatos atingido.")?;
            validar_origem(con, &sala, &tipo, &oid)?;
            checar_supera(con, &sala, campos.supera)?;
            let fid = inserir_fato(con, &sala, &campos, (&tipo, &oid), "vigente", &autor)?;
            superar(con, fid, campos.supera)?;
            registrar_evento(con, "fato", &sala, fid)?;
            Ok((StatusCode::CREATED, Json(fato(con, fid)?)))
        })
        .await
}

async fn confirmar(State(e): State<Arc<Estado>>, Rota(fid): Rota<i64>, h: HeaderMap) -> Resultado<Json<Value>> {
    decidir(&e, fid, h, true).await
}

async fn rejeitar(State(e): State<Arc<Estado>>, Rota(fid): Rota<i64>, h: HeaderMap) -> Resultado<Json<Value>> {
    decidir(&e, fid, h, false).await
}

/// Candidato vira memória (ou não). Só humano com identidade forte que participou da reunião de origem.
async fn decidir(e: &Arc<Estado>, fid: i64, h: HeaderMap, confirma: bool) -> Resultado<Json<Value>> {
    Area::escrever(Method::POST, h).escopo(Escopo::MemoriaEscrever)
        .de(SALA_DO_FATO, fid)
        .rodar(e, move |con, quem, _| {
            let eu = humano_confirmado(con, quem)?.ok_or_else(|| {
                requer_humano("Só um humano com token próprio (tipo humano) confirma fatos; token de admin não conta.")
            })?;
            let f = fato(con, fid)?;
            let estado = comum::texto(f.get("estado"));
            if estado != "candidato" {
                return Err(conflito("fato_decidido", format!("Esse fato já está {estado}.")));
            }
            let rid = comum::texto(f["origem"].get("id")).parse().map_err(|_| nao_encontrado("reuniao_inexistente", "Reunião não existe."))?;
            let r = reuniao(con, rid)?;
            if !r.participantes.contains(&eu) && r.criada_por != eu {
                return Err(proibido("Só participantes da reunião de origem decidem os fatos dela."));
            }
            let (sala, supera) = (comum::texto(f.get("sala")), f["supera"].as_i64());
            if confirma {
                checar_supera(con, &sala, supera)?;
            }
            let novo = if confirma { "vigente" } else { "rejeitado" };
            executar(con, "UPDATE fato SET estado=?, confirmado_por=? WHERE id=?", params![novo, eu, fid])?;
            if confirma {
                superar(con, fid, supera)?;
            }
            registrar_evento(con, "fato", &sala, fid)?;
            Ok(Json(fato(con, fid)?))
        })
        .await
}

// ---------- aliases ----------

/// `nome normalizado → nó` dos aliases vigentes da sala. O nó já é sempre a raiz (não há cadeia).
struct Aliases(HashMap<String, String>);

impl Aliases {
    fn da_sala(con: &Connection, sala: &str) -> Resultado<Self> {
        let sql = "SELECT nome_norm, canonico_norm FROM alias WHERE sala=? AND estado='vigente'";
        Ok(Self(linhas(con, sql, [sala], |r| Ok((r.get(0)?, r.get(1)?)))?.into_iter().collect()))
    }

    fn raiz<'a>(&'a self, norm: &'a str) -> &'a str {
        self.0.get(norm).map_or(norm, String::as_str)
    }

    fn e_no(&self, norm: &str) -> bool {
        self.0.values().any(|v| v == norm)
    }
}

/// Os nomes normalizados que caem no mesmo nó: a raiz e os aliases vigentes dela.
fn nomes_do_no(con: &Connection, sala: &str, raiz: &str) -> Resultado<Vec<String>> {
    let sql = "SELECT nome_norm FROM alias WHERE sala=? AND canonico_norm=? AND estado='vigente'";
    let mut nomes = vec![raiz.to_owned()];
    nomes.extend(linhas(con, sql, [sala, raiz], |r| r.get::<_, String>(0))?);
    Ok(nomes)
}

/// Aliases da sala (vigentes e candidatos), com quantos fatos cada nome junta.
async fn aliases(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.sala()?;
    Area::ler(h).escopo(Escopo::MemoriaLer)
        .sala(&sala)
        .rodar(&e, move |con, _, p| {
            let hab = acesso::habilitacao_na_sala(con, p, &sala)?;
            let sql = format!(
                "SELECT a.nome, a.canonico, a.estado, a.criado_por, a.confirmado_por, a.origem_tipo, a.origem_id, a.criado, \
                   (SELECT COUNT(*) FROM fato f WHERE f.sala=a.sala AND f.estado='vigente' AND COALESCE(f.nivel,0) <= {hab} \
                       AND (f.sujeito_norm=a.nome_norm OR f.objeto_norm=a.nome_norm)) \
                 FROM alias a WHERE a.sala=? ORDER BY a.canonico_norm, a.nome_norm"
            );
            let itens = linhas(con, &sql, [sala], |r| {
                let tipo = coluna(r, 5)?;
                let origem = if tipo.is_null() { Value::Null } else { json!({ "tipo": tipo, "id": coluna(r, 6)? }) };
                Ok(json!({ "nome": coluna(r, 0)?, "canonico": coluna(r, 1)?, "estado": coluna(r, 2)?, "criado_por": coluna(r, 3)?,
                           "confirmado_por": coluna(r, 4)?, "origem": origem, "criado_em": iso(r.get(7)?), "fatos": coluna(r, 8)? }))
            })?;
            Ok(Json(itens.into()))
        })
        .await
}

/// Junta `nome` ao nó `canonico`. De humano vale na hora; de agente vira candidato quando o nó é grande ou quando o
/// próprio `nome` já tem fatos.
async fn alias_criar(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<(StatusCode, Json<Value>)> {
    let sala = comum::sala_do_corpo(&c)?;
    let (nome, pedido) = (comum::texto_limpo(c.get("nome")), comum::texto_limpo(c.get("canonico")));
    if ![&nome, &pedido].into_iter().all(|n| (1..=120).contains(&n.chars().count())) {
        return Err(invalido("alias_invalido", "nome e canonico: 1–120 caracteres."));
    }
    let tipo = match c.get("origem_tipo") {
        None | Some(Value::Null) => None,
        Some(Value::String(t)) if ORIGENS.contains(&t.as_str()) => Some(t.clone()),
        Some(_) => return Err(invalido("origem_invalida", format!("origem_tipo deve ser um de {}.", ORIGENS.join(", ")))),
    };
    let oid = c.get("origem_id").filter(|o| !o.is_null()).map(|o| comum::texto(Some(o)));
    Area::escrever(Method::POST, h).escopo(Escopo::MemoriaEscrever)
        .sala(&sala)
        .rodar(&e, move |con, quem, _| {
            let autor = nome_de(quem, &c)?;
            if let (Some(t), Some(o)) = (&tipo, oid.as_ref().filter(|o| !o.is_empty())) {
                validar_origem(con, &sala, t, o)?;
            }
            let (norm, pedido_norm) = (normalizar(&nome), normalizar(&pedido));
            let vigentes = Aliases::da_sala(con, &sala)?;
            // Nunca grava cadeia: se o canônico pedido já é alias, vale o nó dele.
            let raiz = vigentes.raiz(&pedido_norm).to_owned();
            let canonico = if raiz == pedido_norm {
                pedido
            } else {
                let sql = "SELECT canonico FROM alias WHERE sala=? AND nome_norm=?";
                uma(con, sql, [&sala, &pedido_norm], |r| r.get(0))?.unwrap_or(pedido)
            };
            if norm == raiz {
                return Err(invalido("alias_igual", "Esse nome já é o próprio nó (depois de normalizar)."));
            }
            if vigentes.e_no(&norm) {
                return Err(conflito("alias_e_canonico", format!("\"{nome}\" já é o nó de outros aliases; junte ao contrário.")));
            }
            if uma(con, "SELECT 1 FROM alias WHERE sala=? AND nome_norm=?", [&sala, &norm], |_| Ok(()))?.is_some() {
                return Err(conflito("alias_existe", format!("\"{nome}\" já tem alias nesta sala; apague antes de trocar.")));
            }
            let total: i64 = con.query_row("SELECT COUNT(*) FROM alias WHERE sala=?", [&sala], |r| r.get(0)).map_err(erro_db)?;
            if total >= ALIAS_MAX_SALA {
                return Err(conflito("aliases_demais", format!("Até {ALIAS_MAX_SALA} aliases por sala.")));
            }
            let humano = humano_confirmado(con, quem)?;
            let direto = humano.is_some() || !contamina(con, &sala, &raiz, &norm)?;
            let estado = if direto { "vigente" } else { "candidato" };
            executar(
                con,
                "INSERT INTO alias (sala, nome, nome_norm, canonico, canonico_norm, estado, criado_por, confirmado_por, origem_tipo, \
                                    origem_id, criado) VALUES (?,?,?,?,?,?,?,?,?,?,?)",
                params![sala, nome, norm, canonico, raiz, estado, autor, humano, tipo, oid, agora()],
            )?;
            if !direto {
                let aviso = format!(
                    "🔗 **{autor}** propôs juntar \"{}\" a \"{}\" na memória; um humano da sala confirma.",
                    titulo_seguro(&nome),
                    titulo_seguro(&canonico)
                );
                mensagem_sistema(con, &sala, &aviso)?;
            }
            registrar_evento(con, "fato", &sala, 0)?;
            Ok((StatusCode::CREATED, Json(json!({ "nome": nome, "canonico": canonico, "estado": estado, "criado_por": autor }))))
        })
        .await
}

/// Juntar `norm` ao nó `raiz` mexeria com muita coisa já registrada?
fn contamina(con: &Connection, sala: &str, raiz: &str, norm: &str) -> Resultado<bool> {
    let nomes = nomes_do_no(con, sala, raiz)?;
    let m = marcas(nomes.len());
    let sql = format!("SELECT COUNT(*) FROM fato WHERE sala=? AND estado='vigente' AND (sujeito_norm IN ({m}) OR objeto_norm IN ({m}))");
    let args = std::iter::once(sala).chain(nomes.iter().map(String::as_str)).chain(nomes.iter().map(String::as_str));
    let no_no: i64 = con.query_row(&sql, params_from_iter(args), |r| r.get(0)).map_err(erro_db)?;
    let sql = "SELECT 1 FROM fato WHERE sala=? AND estado='vigente' AND sujeito_norm=? LIMIT 1";
    Ok(no_no >= ALIAS_TRAVA_FATOS || uma(con, sql, [sala, norm], |_| Ok(()))?.is_some())
}

/// Humano confirma ou recusa um alias candidato.
async fn alias_decidir(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<StatusCode> {
    let sala = comum::sala_do_corpo(&c)?;
    let norm = normalizar(&comum::texto(ou_nada(c.get("nome"))));
    let confirma = match c.get("acao").and_then(Value::as_str) {
        Some("confirmar") => true,
        Some("rejeitar") => false,
        _ => return Err(invalido("acao_invalida", "acao: confirmar ou rejeitar.")),
    };
    Area::escrever(Method::POST, h).escopo(Escopo::MemoriaEscrever)
        .sala(&sala)
        .rodar(&e, move |con, quem, _| {
            let eu = humano_confirmado(con, quem)?
                .ok_or_else(|| requer_humano("Só um humano com token próprio decide aliases candidatos."))?;
            let feito = if confirma {
                let sql = "UPDATE alias SET estado='vigente', confirmado_por=? WHERE sala=? AND nome_norm=? AND estado='candidato'";
                executar(con, sql, [&eu, &sala, &norm])?
            } else {
                executar(con, "DELETE FROM alias WHERE sala=? AND nome_norm=? AND estado='candidato'", [&sala, &norm])?
            };
            if feito == 0 {
                return Err(nao_encontrado("alias_inexistente", "Não há alias candidato com esse nome nesta sala."));
            }
            registrar_evento(con, "fato", &sala, 0)?;
            Ok(StatusCode::NO_CONTENT)
        })
        .await
}

/// Desfaz um alias (os fatos continuam lá; o nó volta a se separar). Quem criou, ou um humano.
async fn alias_apagar(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<StatusCode> {
    let sala = q.sala()?;
    let norm = normalizar(q.get("nome").unwrap_or(""));
    Area::escrever(Method::DELETE, h).escopo(Escopo::MemoriaEscrever)
        .sala(&sala)
        .rodar(&e, move |con, quem, _| {
            let criador: Option<Option<String>> =
                uma(con, "SELECT criado_por FROM alias WHERE sala=? AND nome_norm=?", [&sala, &norm], |r| r.get(0))?;
            let criador = criador.ok_or_else(|| nao_encontrado("alias_inexistente", "Esse alias não existe nesta sala."))?;
            let meu = quem.nome.is_some() && quem.nome == criador;
            if !quem.admin && !meu && humano_confirmado(con, quem)?.is_none() {
                return Err(proibido("Só quem criou o alias ou um humano da sala desfaz."));
            }
            executar(con, "DELETE FROM alias WHERE sala=? AND nome_norm=?", [&sala, &norm])?;
            registrar_evento(con, "fato", &sala, 0)?;
            Ok(StatusCode::NO_CONTENT)
        })
        .await
}

/// Chave só para sugerir aliases (nunca junta sozinha): sem artigo inicial, sufixos comuns, hífens e plural.
fn chave_forte(norm: &str) -> String {
    let sem_artigo = match norm.split_once(' ') {
        Some((primeira, resto)) if ARTIGOS.contains(&primeira) => resto,
        _ => norm,
    };
    let k = SEPARADOR.replace_all(&SUFIXO.replace(sem_artigo, ""), "").into_owned();
    match k.strip_suffix('s') {
        Some(singular) if k.chars().count() > 3 => singular.to_owned(),
        _ => k,
    }
}

/// Nomes diferentes que provavelmente são a mesma coisa. Só sugere: juntar é sempre uma ação explícita.
async fn sugestoes(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.sala()?;
    Area::ler(h).escopo(Escopo::MemoriaLer)
        .sala(&sala)
        .rodar(&e, move |con, _, p| {
            let hab = acesso::habilitacao_na_sala(con, p, &sala)?;
            let vigentes = Aliases::da_sala(con, &sala)?;
            let com_alias: HashSet<String> =
                linhas(con, "SELECT nome_norm FROM alias WHERE sala=?", [&sala], |r| r.get(0))?.into_iter().collect();
            let sql =
                format!("SELECT sujeito, sujeito_norm FROM fato WHERE sala=? AND estado='vigente' AND COALESCE(nivel,0) <= {hab} ORDER BY id");
            let sujeitos: Vec<(String, String)> = linhas(con, &sql, [&sala], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok(Json(sugerir(&sujeitos, &vigentes, &com_alias).into()))
        })
        .await
}

/// `sujeitos`: (como foi escrito, normalizado) de cada fato vigente, do mais antigo.
fn sugerir(sujeitos: &[(String, String)], vigentes: &Aliases, com_alias: &HashSet<String>) -> Vec<Value> {
    struct No<'a> {
        raiz: &'a str,
        rotulo: &'a str,
        fatos: usize,
    }
    let mut nos: Vec<No> = Vec::new();
    let mut onde: HashMap<&str, usize> = HashMap::new();
    for (rotulo, norm) in sujeitos {
        let raiz = vigentes.raiz(norm);
        let i = *onde.entry(raiz).or_insert_with(|| {
            nos.push(No { raiz, rotulo, fatos: 0 });
            nos.len() - 1
        });
        nos[i].fatos += 1;
    }
    let mut grupos: BTreeMap<String, Vec<&No>> = BTreeMap::new();
    for no in &nos {
        grupos.entry(chave_forte(no.raiz)).or_default().push(no);
    }
    let mut saida: Vec<(&No, &No)> = Vec::new();
    for grupo in grupos.values() {
        // O nome mais usado vira o canônico sugerido; no empate, o mais curto e depois o mais antigo.
        let Some(alvo) = grupo.iter().rev().max_by_key(|n| (n.fatos, std::cmp::Reverse(n.raiz.chars().count()))) else { continue };
        saida.extend(grupo.iter().filter(|n| n.raiz != alvo.raiz && !com_alias.contains(n.raiz)).map(|n| (*n, *alvo)));
    }
    saida.sort_by_key(|(n, _)| std::cmp::Reverse(n.fatos));
    saida.truncate(SUGESTOES_MAX);
    saida.iter().map(|(n, alvo)| json!({ "nome": n.rotulo, "canonico": alvo.rotulo, "fatos": n.fatos })).collect()
}

// ---------- grafo ----------

/// Vizinhança na memória: `sujeito=X` (resolve alias) ou `centro=agente:NOME` (fatos sobre o agente e os que ele
/// registrou). `profundidade` 1 ou 2; `cortado` se passar do teto de arestas.
async fn grafo(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.sala()?;
    let profundidade = if q.get("profundidade") == Some("2") { 2 } else { 1 };
    let centro = q.get("centro").unwrap_or("");
    let autor = centro.strip_prefix("agente:").map(str::to_owned);
    if autor.as_deref().is_some_and(|a| !auth::nome_valido(a)) {
        return Err(invalido("nome_invalido", "Agente inválido."));
    }
    let nome = autor.clone().or_else(|| q.texto("sujeito")).unwrap_or_else(|| centro.to_owned());
    if nome.trim().is_empty() {
        return Err(invalido("sujeito_obrigatorio", "Informe `sujeito` ou `centro=agente:NOME`."));
    }
    Area::ler(h).escopo(Escopo::MemoriaLer)
        .sala(&sala)
        .rodar(&e, move |con, _, p| {
            let hab = acesso::habilitacao_na_sala(con, p, &sala)?;
            let aliases = Aliases::da_sala(con, &sala)?;
            let mut centros = BTreeSet::from([aliases.raiz(&normalizar(&nome)).to_owned()]);
            if let Some(a) = &autor {
                // O agente também é conhecido pelo apelido de exibição.
                let apelido: Option<String> = uma(con, "SELECT apelido FROM apelido WHERE nome=?", [a], |r| r.get(0))?;
                centros.extend(apelido.map(|n| aliases.raiz(&normalizar(&n)).to_owned()));
            }
            let sql = format!(
                "SELECT id, sujeito, predicado, objeto, sujeito_norm, objeto_norm, origem_tipo, origem_id, autor FROM fato \
                 WHERE sala=? AND estado='vigente' AND COALESCE(nivel,0) <= {hab} ORDER BY criado DESC"
            );
            let fatos = linhas(con, &sql, [&sala], |r| {
                let (sujeito_norm, objeto_norm): (Option<String>, Option<String>) = (r.get(4)?, r.get(5)?);
                Ok(FatoNoGrafo {
                    id: r.get(0)?,
                    sujeito: r.get(1)?,
                    predicado: r.get(2)?,
                    objeto: r.get(3)?,
                    de: aliases.raiz(&sujeito_norm.unwrap_or_default()).to_owned(),
                    para: aliases.raiz(&objeto_norm.unwrap_or_default()).to_owned(),
                    origem: json!({ "tipo": coluna(r, 6)?, "id": coluna(r, 7)? }),
                    autor: r.get(8)?,
                })
            })?;
            Ok(Json(montar_grafo(&fatos, &aliases, &centros, autor.as_deref(), profundidade)))
        })
        .await
}

struct FatoNoGrafo {
    id: i64,
    sujeito: String,
    predicado: String,
    objeto: String,
    /// Os nós (raízes) do sujeito e do objeto.
    de: String,
    para: String,
    origem: Value,
    autor: Option<String>,
}

/// Busca em largura nos fatos vigentes (do mais novo), nos dois sentidos, a partir de `centros`. Com `autor`, os fatos
/// que ele registrou também entram no primeiro nível.
fn montar_grafo(fatos: &[FatoNoGrafo], aliases: &Aliases, centros: &BTreeSet<String>, autor: Option<&str>, profundidade: usize) -> Value {
    // O que nunca foi sujeito, nem é nó de alias, nem é o centro, é só um valor: folha.
    let nos: HashSet<&str> =
        fatos.iter().map(|f| f.de.as_str()).chain(aliases.0.values().map(String::as_str)).chain(centros.iter().map(String::as_str)).collect();
    let mut arestas = Vec::new();
    let mut usados: BTreeSet<&str> = centros.iter().map(String::as_str).collect();
    let mut vistos: HashSet<i64> = HashSet::new();
    let mut fronteira: HashSet<&str> = usados.iter().copied().collect();
    let mut visitados = fronteira.clone();
    let mut cortado = false;
    'niveis: for nivel in 0..profundidade {
        let mut proxima = HashSet::new();
        for f in fatos {
            let (de, para) = (f.de.as_str(), f.para.as_str());
            let do_autor = nivel == 0 && autor.is_some() && f.autor.as_deref() == autor;
            if vistos.contains(&f.id) || !(fronteira.contains(de) || fronteira.contains(para) || do_autor) {
                continue;
            }
            if arestas.len() >= GRAFO_MAX_ARESTAS {
                cortado = true;
                break 'niveis;
            }
            vistos.insert(f.id);
            let folha = !nos.contains(para);
            arestas.push(json!({ "fato": f.id, "de": de, "predicado": f.predicado, "para": if folha { &f.objeto } else { &f.para },
                                 "folha": folha, "origem": f.origem, "autor": f.autor }));
            for n in std::iter::once(de).chain((!folha).then_some(para)) {
                usados.insert(n);
                if !visitados.contains(n) {
                    proxima.insert(n);
                }
            }
        }
        visitados.extend(&proxima);
        fronteira = proxima;
    }

    // Rótulo do nó: o primeiro texto registrado como sujeito.
    let mut rotulos: HashMap<&str, &str> = HashMap::new();
    let mut contagem: HashMap<&str, usize> = HashMap::new();
    for f in fatos.iter().rev() {
        rotulos.entry(&f.de).or_insert(&f.sujeito);
        *contagem.entry(&f.de).or_default() += 1;
        if f.para != f.de {
            *contagem.entry(&f.para).or_default() += 1;
        }
    }
    let nos: Vec<Value> = usados
        .iter()
        .map(|n| {
            let mut nomes: Vec<&String> = aliases.0.iter().filter(|(_, no)| no == n).map(|(nome, _)| nome).collect();
            nomes.sort();
            json!({ "nome": n, "rotulo": rotulos.get(n).unwrap_or(n), "aliases": nomes, "fatos": contagem.get(n).copied().unwrap_or(0) })
        })
        .collect();
    json!({ "centro": centros.first(), "centros": centros, "nos": nos, "arestas": arestas, "cortado": cortado })
}

#[cfg(test)]
mod testes {
    use super::*;

    fn aliases(pares: &[(&str, &str)]) -> Aliases {
        Aliases(pares.iter().map(|(a, b)| ((*a).to_owned(), (*b).to_owned())).collect())
    }

    fn f(id: i64, a: &Aliases, sujeito: &str, objeto: &str, autor: &str) -> FatoNoGrafo {
        FatoNoGrafo {
            id,
            sujeito: sujeito.into(),
            predicado: "usa".into(),
            objeto: objeto.into(),
            de: a.raiz(&normalizar(sujeito)).to_owned(),
            para: a.raiz(&normalizar(objeto)).to_owned(),
            origem: Value::Null,
            autor: Some(autor.into()),
        }
    }

    #[test]
    fn chave_para_sugerir() {
        assert_eq!(chave_forte("o relay"), chave_forte("relay-mcp"));
        assert_eq!(chave_forte("sprints"), chave_forte("sprint"));
        assert_eq!(chave_forte("ticket board"), chave_forte("ticket-board"));
        assert_eq!(chave_forte("gas"), "gas");
        assert_eq!(chave_forte("a"), "a");
    }

    #[test]
    fn sugere_o_nome_mais_usado() {
        let par = |t: &str| (t.to_owned(), normalizar(t));
        let sujeitos = [par("relay-mcp"), par("Relay"), par("Relay"), par("Outra coisa")];
        let s = sugerir(&sujeitos, &aliases(&[]), &HashSet::new());
        assert_eq!(s, [json!({ "nome": "relay-mcp", "canonico": "Relay", "fatos": 1 })]);
        assert!(sugerir(&sujeitos, &aliases(&[]), &HashSet::from(["relay-mcp".to_owned()])).is_empty());
    }

    #[test]
    fn grafo_em_niveis_com_folhas_e_aliases() {
        let a = aliases(&[("relay-mcp", "relay")]);
        let fatos = [f(3, &a, "SQLite", "arquivo único", "ana"), f(2, &a, "relay-mcp", "SQLite", "bia"), f(1, &a, "Relay", "Caddy", "ana")];
        let centro = BTreeSet::from(["relay".to_owned()]);
        let g = montar_grafo(&fatos, &a, &centro, None, 1);
        assert_eq!(g["centro"], "relay");
        assert_eq!(g["arestas"].as_array().unwrap().len(), 2);
        assert_eq!((&g["arestas"][0]["para"], &g["arestas"][0]["folha"]), (&json!("sqlite"), &json!(false)));
        assert_eq!((&g["arestas"][1]["para"], &g["arestas"][1]["folha"]), (&json!("Caddy"), &json!(true)));
        assert_eq!(g["nos"][0], json!({ "nome": "relay", "rotulo": "Relay", "aliases": ["relay-mcp"], "fatos": 2 }));
        assert_eq!(montar_grafo(&fatos, &a, &centro, None, 2)["arestas"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn grafo_do_agente_e_corte() {
        let a = aliases(&[]);
        let fatos: Vec<_> = (0..60).map(|i| f(i, &a, &format!("coisa {i}"), "x", "ana")).collect();
        let g = montar_grafo(&fatos, &a, &BTreeSet::from(["ana".to_owned()]), Some("ana"), 1);
        assert_eq!((g["arestas"].as_array().unwrap().len(), &g["cortado"]), (GRAFO_MAX_ARESTAS, &json!(true)));
        let g = montar_grafo(&fatos, &a, &BTreeSet::from(["bia".to_owned()]), Some("bia"), 1);
        assert_eq!((g["arestas"].as_array().unwrap().len(), g["nos"].as_array().unwrap().len()), (0, 1));
    }
}
