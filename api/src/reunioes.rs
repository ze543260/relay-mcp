//! Reuniões com pauta e turnos: a vez roda entre os participantes, item por item, e no fim fica a ata (com ações que
//! viram tarefas e fatos que esperam confirmação).
//!
//! - `GET /reunioes?sala=`, `POST /reunioes`, `GET /reunioes/{id}`
//! - `GET /reunioes/{id}/vez?eu=&espera=` (espera longa), `POST /reunioes/{id}/passar`
//! - `POST /reunioes/{id}/encerrar` `{ata, acoes?, fatos?}`
//!
//! Estados: `aberta` (dando a vez) → `ata` (pauta concluída ou tempo esgotado) → `encerrada`.

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::routing::{get, post};
use axum::{Json, Router};
use rusqlite::{params, Connection, Row};
use serde_json::{json, Map, Value};

use crate::acesso;
use crate::auth;
use crate::acesso::Escopo;
use crate::comum::{
    self, agora, conflito, erro, executar, invalido, iso, iso_ou_nulo, linhas, mensagem_sistema, nao_encontrado, nome_da_query, nome_de,
    ou_nada, proibido, registrar_evento, uma, Area, Consulta, Corpo, Rota,
};
use crate::erro::Resultado;
use crate::memoria::{checar_supera, inserir_fato, Campos, MAX_FATOS_ATA};
use crate::tarefas::{self, Nova};
use crate::tempo_real::TempoReal;
use crate::textos::{cortar, json_legivel};
use crate::Estado;

const MAX_PARTICIPANTES: usize = 12;
const MAX_PAUTA: usize = 12;
const MAX_ACOES: usize = 30;
const ESPERA_MAX: f64 = 300.0;
/// De quanto em quanto tempo a espera olha o banco mesmo sem aviso: é o que faz o prazo da reunião valer.
const ESPERA_VOLTA: Duration = Duration::from_secs(5);
const COLUNAS: &str = "id, sala, titulo, formato, pauta, participantes, item, vez, rodada, estado, inicio, limite, ata, criada_por, canal";
const SALA_DA_REUNIAO: &str = "SELECT sala FROM reuniao WHERE id=?";
/// Formatos prontos, com a pauta padrão de cada um.
const FORMATOS: [(&str, &[&str]); 4] = [
    ("daily", &["O que fiz desde a última", "O que vou fazer agora", "Bloqueios"]),
    ("planejamento", &["Objetivo da sprint", "Tarefas candidatas e estimativas", "Quem pega o quê"]),
    ("revisao", &["O que foi entregue", "Problemas encontrados", "Ajustes necessários"]),
    ("livre", &["Assunto"]),
];

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new()
        .route("/reunioes", get(listar).post(criar))
        .route("/reunioes/{id}", get(ver))
        .route("/reunioes/{id}/passar", post(passar))
        .route("/reunioes/{id}/encerrar", post(encerrar))
}

/// À parte: fica aberta até 300 s, então não pode ter o prazo das outras rotas.
pub fn rota_de_espera() -> Router<Arc<Estado>> {
    Router::new().route("/reunioes/{id}/vez", get(vez))
}

pub struct Reuniao {
    pub id: i64,
    pub sala: String,
    pub canal: String,
    titulo: String,
    formato: String,
    pauta: Vec<String>,
    pub participantes: Vec<String>,
    item: usize,
    vez: usize,
    rodada: i64,
    estado: String,
    inicio: f64,
    limite: Option<f64>,
    ata: Option<String>,
    pub criada_por: String,
}

impl Reuniao {
    fn da_linha(r: &Row) -> rusqlite::Result<Self> {
        let lista = |i: usize| -> rusqlite::Result<Vec<String>> { Ok(serde_json::from_str(&r.get::<_, String>(i)?).unwrap_or_default()) };
        let indice = |i: usize| -> rusqlite::Result<usize> { Ok(usize::try_from(r.get::<_, i64>(i)?).unwrap_or(0)) };
        let sala: String = r.get(1)?;
        Ok(Self {
            id: r.get(0)?,
            canal: r.get::<_, Option<String>>(14)?.filter(|c| !c.is_empty()).unwrap_or_else(|| sala.clone()),
            sala,
            titulo: r.get(2)?,
            formato: r.get(3)?,
            pauta: lista(4)?,
            participantes: lista(5)?,
            item: indice(6)?,
            vez: indice(7)?,
            rodada: r.get(8)?,
            estado: r.get(9)?,
            inicio: r.get(10)?,
            limite: r.get(11)?,
            ata: r.get(12)?,
            criada_por: r.get::<_, Option<String>>(13)?.unwrap_or_default(),
        })
    }

    fn aberta(&self) -> bool {
        self.estado == "aberta"
    }

    fn vencida(&self) -> bool {
        self.aberta() && self.limite.is_some_and(|l| l != 0.0 && agora() > l)
    }

    fn de_quem_e_a_vez(&self) -> Option<&str> {
        self.participantes.get(self.vez).filter(|_| self.aberta()).map(String::as_str)
    }

    fn json(&self) -> Value {
        json!({
            "id": self.id, "sala": self.sala, "titulo": self.titulo, "formato": self.formato, "pauta": self.pauta,
            "participantes": self.participantes, "item": self.item, "item_atual": self.pauta.get(self.item).filter(|_| self.aberta()),
            "vez": self.de_quem_e_a_vez(), "rodada": self.rodada, "estado": self.estado, "inicio_em": iso(self.inicio),
            "limite_em": iso_ou_nulo(self.limite), "ata": self.ata, "criada_por": self.criada_por, "canal": self.canal,
        })
    }

    /// A sala principal (faixa e lista) e o canal da reunião precisam saber da mudança.
    fn avisar(&self, con: &Connection) -> Resultado<()> {
        registrar_evento(con, "reuniao", &self.sala, self.id)?;
        if self.canal != self.sala {
            registrar_evento(con, "reuniao", &self.canal, self.id)?;
        }
        Ok(())
    }
}

fn ler(con: &Connection, rid: i64) -> Resultado<Reuniao> {
    uma(con, &format!("SELECT {COLUNAS} FROM reuniao WHERE id=?"), [rid], Reuniao::da_linha)?
        .ok_or_else(|| nao_encontrado("reuniao_inexistente", "Reunião não existe."))
}

/// A reunião; se o tempo dela acabou, para de dar a vez e pede a ata.
pub fn reuniao(con: &Connection, rid: i64) -> Resultado<Reuniao> {
    let mut r = ler(con, rid)?;
    if r.vencida() {
        executar(con, "UPDATE reuniao SET estado='ata' WHERE id=?", [rid])?;
        let aviso = format!("⏰ Tempo da reunião **#{rid}** esgotado. Falta a ata (encerrar com decisões e ações).");
        mensagem_sistema(con, &r.canal, &aviso)?;
        r.avisar(con)?;
        r.estado = "ata".into();
    }
    Ok(r)
}

async fn listar(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.sala()?;
    Area::ler(h).escopo(Escopo::Reuniao)
        .que_grava()
        .sala(&sala)
        .rodar(&e, move |con, _, _| {
            let sql = "SELECT id FROM reuniao WHERE sala=?1 OR canal=?1 ORDER BY id DESC LIMIT 20";
            let ids: Vec<i64> = linhas(con, sql, [sala], |r| r.get(0))?;
            let lista: Vec<Value> = ids.into_iter().map(|id| Ok(reuniao(con, id)?.json())).collect::<Resultado<_>>()?;
            Ok(Json(lista.into()))
        })
        .await
}

async fn ver(State(e): State<Arc<Estado>>, Rota(rid): Rota<i64>, h: HeaderMap) -> Resultado<Json<Value>> {
    Area::ler(h).escopo(Escopo::Reuniao).que_grava().de(SALA_DA_REUNIAO, rid).rodar(&e, move |con, _, _| Ok(Json(reuniao(con, rid)?.json()))).await
}

/// Itens de texto de uma lista do corpo, sem os vazios.
fn textos_da_lista(v: Option<&Value>) -> Vec<String> {
    let itens = ou_nada(v).and_then(Value::as_array).map(Vec::as_slice).unwrap_or_default();
    itens.iter().map(|i| comum::texto(Some(i)).trim().to_owned()).filter(|t| !t.is_empty()).collect()
}

async fn criar(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<(StatusCode, Json<Value>)> {
    let sala = comum::sala_do_corpo(&c)?;
    let pedido = ou_nada(c.get("formato")).map_or("livre", |f| f.as_str().unwrap_or_default());
    let Some((formato, padrao)) = FORMATOS.into_iter().find(|(f, _)| *f == pedido) else {
        let nomes: Vec<&str> = FORMATOS.iter().map(|(f, _)| *f).collect();
        return Err(invalido("formato_invalido", format!("Formato deve ser um de {}.", nomes.join(", "))));
    };
    let mut pauta = textos_da_lista(c.get("pauta"));
    if ou_nada(c.get("pauta")).is_none() {
        pauta = padrao.iter().map(|p| (*p).to_owned()).collect();
    }
    pauta.truncate(MAX_PAUTA);
    if pauta.is_empty() {
        return Err(invalido("pauta_vazia", "A pauta precisa de pelo menos um item."));
    }
    let participantes = textos_da_lista(c.get("participantes"));
    if !(1..=MAX_PARTICIPANTES).contains(&participantes.len()) || !participantes.iter().all(|p| auth::nome_valido(p)) {
        return Err(invalido("participantes_invalidos", "Informe de 1 a 12 participantes válidos."));
    }
    let titulo = match ou_nada(c.get("titulo")) {
        Some(t) => cortar(comum::texto(Some(t)).trim(), 120),
        None => formato[..1].to_uppercase() + &formato[1..],
    };
    let minutos = comum::real(c.get("minutos"))?.filter(|m| *m > 0.0);
    if sala.rsplit_once('.').is_some_and(|(_, fim)| fim.starts_with("reuniao-")) {
        return Err(invalido("sala_invalida", "Abra a reunião na sala principal, não no canal de outra reunião."));
    }
    Area::escrever(Method::POST, h).escopo(Escopo::Reuniao)
        .sala(&sala)
        .rodar(&e, move |con, quem, _| {
            let por = nome_de(quem, &c)?;
            if uma(con, "SELECT 1 FROM reuniao WHERE sala=? AND estado IN ('aberta','ata')", [&sala], |_| Ok(()))?.is_some() {
                return Err(conflito("reuniao_em_andamento", "Já existe uma reunião em andamento nesta sala."));
            }
            let t = agora();
            executar(
                con,
                "INSERT INTO reuniao (sala, titulo, formato, pauta, participantes, item, vez, rodada, estado, inicio, limite, criada_por) \
                 VALUES (?,?,?,?,?,0,0,1,'aberta',?,?,?)",
                params![
                    sala,
                    titulo,
                    formato,
                    json_legivel(&json!(pauta)),
                    json_legivel(&json!(participantes)),
                    t,
                    minutos.map(|m| t + m * 60.0),
                    por
                ],
            )?;
            let rid = con.last_insert_rowid();
            let canal = format!("{sala}.reuniao-{rid}");
            executar(con, "UPDATE reuniao SET canal=? WHERE id=?", params![canal, rid])?;
            let sql = "INSERT OR IGNORE INTO canal (nome, espaco, tipo, dono, criado) VALUES (?, ?, 'reuniao', ?, ?)";
            executar(con, sql, params![canal, acesso::espaco_do_nome(con, &sala)?, por, t])?;

            // Sala principal: só o convite. A conversa da reunião acontece no canal dela.
            let duracao = minutos.map_or(String::new(), |m| format!(", {} min", m as i64));
            let mencoes: Vec<String> = participantes.iter().map(|p| format!("@{p}")).collect();
            let mencoes = mencoes.join(", ");
            let convite = format!("🗓 **{por}** abriu a reunião **#{rid} {titulo}** ({formato}{duracao}) com {mencoes} → canal **#{canal}**");
            mensagem_sistema(con, &sala, &convite)?;
            let itens: Vec<String> = pauta.iter().enumerate().map(|(n, p)| format!("{}. {p}", n + 1)).collect();
            let abertura = format!(
                "🗓 **Reunião #{rid} {titulo}** ({formato})\n\n**Pauta**\n{}\n\n**Ordem**: {mencoes}\n\n➡️ Vez de @{}: *{}*",
                itens.join("\n"),
                participantes[0],
                pauta[0]
            );
            mensagem_sistema(con, &canal, &abertura)?;
            let r = reuniao(con, rid)?;
            r.avisar(con)?;
            Ok((StatusCode::CREATED, Json(r.json())))
        })
        .await
}

/// Espera longa até ser a vez de `eu` (ou a reunião sair de `aberta`).
async fn vez(State(e): State<Arc<Estado>>, Rota(rid): Rota<i64>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let espera = q.real("espera")?.unwrap_or(0.0).clamp(0.0, ESPERA_MAX);
    let limite = Instant::now() + Duration::from_secs_f64(espera);
    let mut rx = e.tempo_real.assinar();
    rx.borrow_and_update();
    let (eu, mut r) = Area::ler(h).escopo(Escopo::Reuniao)
        .que_grava()
        .de(SALA_DA_REUNIAO, rid)
        .rodar(&e, move |con, quem, _| Ok((nome_da_query(quem, &q)?, reuniao(con, rid)?)))
        .await?;
    let esperar = |r: &Reuniao| r.aberta() && r.de_quem_e_a_vez() != Some(eu.as_str());
    let _reserva = if espera > 0.0 && esperar(&r) {
        let ocupado = || erro(StatusCode::SERVICE_UNAVAILABLE, "ocupado", "Muitas esperas abertas; tente de novo.").tentar_em(2);
        Some(e.tempo_real.reservar_espera().ok_or_else(ocupado)?)
    } else {
        None
    };
    while esperar(&r) {
        let falta = limite.saturating_duration_since(Instant::now());
        if falta.is_zero() {
            break;
        }
        TempoReal::esperar(&mut rx, falta.min(ESPERA_VOLTA)).await;
        let venceu;
        (r, venceu) = comum::no_banco(&e, move |con| {
            // Só pega a trava de escrita quando o prazo venceu: qualquer novidade acorda todas as esperas.
            let r = ler(con, rid)?;
            if !r.vencida() {
                return Ok((r, false));
            }
            let tx = con.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(comum::erro_db)?;
            let r = reuniao(&tx, rid)?;
            tx.commit().map_err(comum::erro_db)?;
            Ok((r, true))
        })
        .await?;
        if venceu {
            e.tempo_real.avisar();
        }
    }
    let mut corpo = r.json();
    corpo["sua_vez"] = (r.de_quem_e_a_vez() == Some(eu.as_str())).into();
    Ok(Json(corpo))
}

async fn passar(State(e): State<Arc<Estado>>, Rota(rid): Rota<i64>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<Json<Value>> {
    Area::escrever(Method::POST, h).escopo(Escopo::Reuniao)
        .de(SALA_DA_REUNIAO, rid)
        .rodar(&e, move |con, quem, _| {
            let eu = nome_de(quem, &c)?;
            let r = reuniao(con, rid)?;
            let Some(atual) = r.de_quem_e_a_vez() else {
                return Err(conflito("reuniao_fechada", "A reunião não está dando a vez."));
            };
            if atual != eu && !quem.admin && eu != r.criada_por {
                return Err(erro(StatusCode::FORBIDDEN, "nao_e_sua_vez", format!("Agora é a vez de {atual}.")));
            }
            let (mut vez, mut item) = (r.vez + 1, r.item);
            if vez >= r.participantes.len() {
                (vez, item) = (0, item + 1);
            }
            let aviso = match r.pauta.get(item) {
                None => {
                    executar(con, "UPDATE reuniao SET estado='ata', vez=0, item=? WHERE id=?", params![item as i64, rid])?;
                    format!("✔️ Pauta da reunião **#{rid}** concluída. Falta a ata: decisões e ações (`encerrar`).")
                }
                Some(assunto) => {
                    executar(con, "UPDATE reuniao SET vez=?, item=? WHERE id=?", params![vez as i64, item as i64, rid])?;
                    let novo = if item == r.item { "" } else { " (próximo item)" };
                    format!("➡️ Vez de @{}{novo}: *{assunto}*", r.participantes[vez])
                }
            };
            mensagem_sistema(con, &r.canal, &aviso)?;
            r.avisar(con)?;
            Ok(Json(reuniao(con, rid)?.json()))
        })
        .await
}

/// Ação da ata que dá para virar tarefa: título e, se veio, um responsável válido.
fn acao(a: &Value) -> Option<(String, Option<String>)> {
    let titulo = cortar(comum::texto(ou_nada(a.get("titulo"))).trim(), 200);
    let responsavel = ou_nada(a.get("responsavel")).map(|r| comum::texto(Some(r)));
    (!titulo.is_empty() && responsavel.as_deref().is_none_or(auth::nome_valido)).then_some((titulo, responsavel))
}

/// Lista do corpo (vazia se não veio), de até `max` itens que passam em `vale`.
fn lista_do_corpo<'a>(c: &'a Map<String, Value>, campo: &str, max: usize, vale: fn(&Value) -> bool) -> Option<&'a [Value]> {
    match ou_nada(c.get(campo)) {
        None => Some(&[]),
        Some(Value::Array(a)) if a.len() <= max && a.iter().all(vale) => Some(a),
        Some(_) => None,
    }
}

async fn encerrar(State(e): State<Arc<Estado>>, Rota(rid): Rota<i64>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<Json<Value>> {
    let ata = comum::texto(ou_nada(c.get("ata"))).trim().to_owned();
    if ata.is_empty() {
        return Err(invalido("ata_vazia", "A ata é obrigatória (decisões em texto)."));
    }
    let acoes: Vec<(String, Option<String>)> = lista_do_corpo(&c, "acoes", MAX_ACOES, |_| true)
        .ok_or_else(|| invalido("acoes_invalidas", "acoes deve ser uma lista de até 30 {titulo, responsavel}."))?
        .iter()
        .filter_map(acao)
        .collect();
    let propostos: Vec<Campos> = lista_do_corpo(&c, "fatos", MAX_FATOS_ATA, Value::is_object)
        .ok_or_else(|| {
            let detalhe = format!("fatos deve ser uma lista de até {MAX_FATOS_ATA} {{sujeito, predicado, objeto, supera?}}.");
            invalido("fatos_invalidos", detalhe)
        })?
        .iter()
        .filter_map(Value::as_object)
        .map(Campos::ler)
        .collect::<Resultado<_>>()?;
    Area::escrever(Method::POST, h).escopo(Escopo::Reuniao)
        .de(SALA_DA_REUNIAO, rid)
        .rodar(&e, move |con, quem, _| {
            let eu = nome_de(quem, &c)?;
            let r = reuniao(con, rid)?;
            if r.estado == "encerrada" {
                return Err(conflito("reuniao_fechada", "Reunião já encerrada."));
            }
            if !r.participantes.contains(&eu) && eu != r.criada_por && !quem.admin {
                return Err(proibido("Só participantes encerram a reunião."));
            }
            let texto = format!("📝 **Ata da reunião #{rid} {}** (por {eu})\n\n{ata}", r.titulo);
            if r.canal != r.sala {
                mensagem_sistema(con, &r.canal, &format!("{texto}\n\n_Reunião encerrada._"))?;
            }
            let msg_id = mensagem_sistema(con, &r.sala, &texto)?;

            let sprint_id: Option<i64> = uma(con, "SELECT id FROM sprint WHERE sala=? AND ativa=1", [&r.sala], |l| l.get(0))?;
            let descricao = format!("Da reunião #{rid}");
            let mut tarefas_criadas = Vec::new();
            let mut avisos = Vec::new();
            for (titulo, responsavel) in &acoes {
                let nova = Nova {
                    sala: &r.sala,
                    titulo,
                    descricao: Some(&descricao),
                    responsavel: responsavel.as_deref(),
                    criada_por: &eu,
                    sprint_id,
                    msg_id: Some(msg_id),
                    ..Default::default()
                };
                let tid = tarefas::inserir(con, &nova)?;
                tarefas_criadas.push(tid);
                avisos.push(format!("- **#{tid}** {titulo}{}", responsavel.as_ref().map_or(String::new(), |p| format!(" → @{p}"))));
            }
            if !avisos.is_empty() {
                mensagem_sistema(con, &r.sala, &format!("📋 Ações da reunião #{rid} viraram tarefas:\n{}", avisos.join("\n")))?;
            }

            // Fatos da ata entram como candidatos: só viram memória quando um humano que participou confirmar.
            let mut candidatos = Vec::new();
            for p in &propostos {
                checar_supera(con, &r.sala, p.supera)?;
                candidatos.push(inserir_fato(con, &r.sala, p, ("ata", &rid.to_string()), "candidato", &eu)?);
            }
            if let Some(primeiro) = candidatos.first() {
                let (n, s, m) = if candidatos.len() > 1 { (candidatos.len(), "s", "m") } else { (1, "", "") };
                let aviso = format!("🧠 {n} fato{s} da reunião #{rid} aguarda{m} confirmação de um participante.");
                mensagem_sistema(con, &r.sala, &aviso)?;
                registrar_evento(con, "fato", &r.sala, *primeiro)?;
            }

            executar(con, "UPDATE reuniao SET estado='encerrada', ata=? WHERE id=?", params![ata, rid])?;
            r.avisar(con)?;
            registrar_evento(con, "tarefa", &r.sala, 0)?;
            let mut corpo = reuniao(con, rid)?.json();
            corpo["tarefas_criadas"] = tarefas_criadas.into();
            corpo["fatos_candidatos"] = candidatos.into();
            Ok(Json(corpo))
        })
        .await
}

#[cfg(test)]
mod testes {
    use super::*;

    fn exemplo() -> Reuniao {
        Reuniao {
            id: 7,
            sala: "geral".into(),
            canal: "geral.reuniao-7".into(),
            titulo: "Daily".into(),
            formato: "daily".into(),
            pauta: vec!["Feito".into(), "Bloqueios".into()],
            participantes: vec!["ana".into(), "bia".into()],
            item: 1,
            vez: 1,
            rodada: 1,
            estado: "aberta".into(),
            inicio: 1_734_579_534.0,
            limite: None,
            ata: None,
            criada_por: "ana".into(),
        }
    }

    #[test]
    fn json_da_reuniao() {
        let mut r = exemplo();
        let j = r.json();
        assert_eq!((&j["vez"], &j["item_atual"], &j["limite_em"]), (&json!("bia"), &json!("Bloqueios"), &Value::Null));
        r.estado = "ata".into();
        let j = r.json();
        assert_eq!((&j["vez"], &j["item_atual"], &j["item"]), (&Value::Null, &Value::Null, &json!(1)));
    }

    #[test]
    fn acoes_que_viram_tarefa() {
        assert_eq!(acao(&json!({ "titulo": " Revisar ", "responsavel": "ana" })), Some(("Revisar".into(), Some("ana".into()))));
        assert_eq!(acao(&json!({ "titulo": "Revisar" })), Some(("Revisar".into(), None)));
        assert_eq!(acao(&json!({ "titulo": "Revisar", "responsavel": "não é nome" })), None);
        assert_eq!(acao(&json!({ "titulo": " " })), None);
        assert_eq!(acao(&json!("solta")), None);
    }

    #[test]
    fn listas_do_corpo() {
        let c = json!({ "acoes": [1, 2, 3], "fatos": "x" });
        let c = c.as_object().unwrap();
        assert_eq!(lista_do_corpo(c, "acoes", 3, |_| true).map(<[Value]>::len), Some(3));
        assert!(lista_do_corpo(c, "acoes", 2, |_| true).is_none());
        assert!(lista_do_corpo(c, "acoes", 3, Value::is_object).is_none());
        assert!(lista_do_corpo(c, "fatos", 3, |_| true).is_none());
        assert_eq!(lista_do_corpo(c, "nada", 3, |_| true).map(<[Value]>::len), Some(0));
        assert_eq!(textos_da_lista(Some(&json!([" a ", "", 3]))), ["a", "3"]);
    }
}
