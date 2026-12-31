//! Status da pessoa, no estilo de Discord e Teams: o que ela escolhe (modo, texto, emoji), se está parada e, para agentes,
//! o que está fazendo.
//!
//! - `GET /status/eu`, `PUT /status` `{modo?, texto?, emoji?, dura_s?}`
//! - `PUT /status/ocioso` `{ocioso}` (o cliente avisa que a pessoa parou ou voltou)
//! - `PUT /status/atividade` `{atividade, dura_s?}` (agentes; expira sozinha)

use std::sync::Arc;

use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode};
use axum::routing::{get, put};
use axum::{Json, Router};
use rusqlite::types::Value as Sql;
use rusqlite::{params, params_from_iter, Connection, Row};
use serde_json::{json, Value};

use crate::auth::Quem;
use crate::acesso::Escopo;
use crate::comum::{self, agora, erro, executar, invalido, iso_ou_nulo, ou_nada, param_invalido, uma, Area, Corpo};
use crate::erro::Resultado;
use crate::presenca::ONLINE_S;
use crate::textos::cortar;
use crate::Estado;

const MODOS: [&str; 4] = ["auto", "ausente", "ocupado", "invisivel"];
const ATIVIDADES: [&str; 3] = ["trabalhando", "pensando", "em_reuniao"];
const TEXTO_MAX: usize = 80;
const EMOJI_MAX: usize = 8;
const DURA_MAX_S: f64 = 7.0 * 86_400.0;
pub const COLUNAS: &str = "modo, texto, emoji, expira, ocioso, atividade, atividade_ate";

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new()
        .route("/status", put(definir))
        .route("/status/eu", get(meu))
        .route("/status/ocioso", put(ocioso))
        .route("/status/atividade", put(atividade))
}

/// O que está gravado; quem nunca mexeu fica no `padrao`.
pub struct Status {
    modo: String,
    texto: Option<String>,
    emoji: Option<String>,
    expira: Option<f64>,
    ocioso: bool,
    atividade: Option<String>,
    atividade_ate: Option<f64>,
}

impl Default for Status {
    fn default() -> Self {
        Self { modo: "auto".into(), texto: None, emoji: None, expira: None, ocioso: false, atividade: None, atividade_ate: None }
    }
}

impl Status {
    /// As colunas de `COLUNAS` a partir da `base`.
    pub fn da_linha(r: &Row, base: usize) -> rusqlite::Result<Self> {
        Ok(Self {
            modo: r.get(base)?,
            texto: r.get(base + 1)?,
            emoji: r.get(base + 2)?,
            expira: r.get(base + 3)?,
            ocioso: r.get::<_, Option<bool>>(base + 4)?.unwrap_or(false),
            atividade: r.get(base + 5)?,
            atividade_ate: r.get(base + 6)?,
        })
    }

    pub fn invisivel(&self) -> bool {
        self.modo == "invisivel"
    }

    /// Como os outros veem: `estado` é online, ausente, ocupado ou offline (invisível aparece offline). Para a própria
    /// pessoa (`proprio`), vai também a escolha real em `modo`.
    pub fn publico(&self, visto: Option<f64>, agora: f64, proprio: bool) -> Value {
        let vale = self.expira.is_none_or(|e| e == 0.0 || e > agora);
        let conectado = visto.is_some_and(|v| v != 0.0 && agora - v < ONLINE_S);
        let estado = if !conectado || (self.invisivel() && !proprio) {
            "offline"
        } else if self.modo == "ocupado" {
            "ocupado"
        } else if self.modo == "ausente" || self.ocioso {
            "ausente"
        } else {
            "online"
        };
        let atividade = self.atividade.as_ref().filter(|_| estado != "offline" && self.atividade_ate.is_some_and(|ate| ate > agora));
        let mut s = json!({
            "estado": estado, "texto": self.texto.as_ref().filter(|_| vale), "emoji": self.emoji.as_ref().filter(|_| vale),
            "expira_em": iso_ou_nulo(self.expira.filter(|_| vale)), "atividade": atividade,
        });
        if proprio {
            s["modo"] = self.modo.as_str().into();
        }
        s
    }
}

fn do_banco(con: &Connection, nome: &str) -> Resultado<Status> {
    Ok(uma(con, &format!("SELECT {COLUNAS} FROM status WHERE nome=?"), [nome], |r| Status::da_linha(r, 0))?.unwrap_or_default())
}

/// Status é da própria conta: com token mestre não dá para saber de quem.
fn dono(quem: &Quem) -> Resultado<String> {
    quem.nome
        .clone()
        .filter(|_| !quem.mestre)
        .ok_or_else(|| erro(StatusCode::FORBIDDEN, "sem_nome", "Status é da própria conta: entre com o seu token."))
}

fn gravar(con: &Connection, nome: &str, campos: Vec<(&'static str, Sql)>) -> Resultado<()> {
    executar(con, "INSERT INTO status (nome, quando) VALUES (?, ?) ON CONFLICT(nome) DO NOTHING", params![nome, agora()])?;
    let sets: String = campos.iter().map(|(c, _)| format!("{c}=?, ")).collect();
    let args = campos.into_iter().map(|(_, v)| v).chain([agora().into(), nome.to_owned().into()]);
    executar(con, &format!("UPDATE status SET {sets}quando=? WHERE nome=?"), params_from_iter(args))?;
    Ok(())
}

fn com_nome(nome: String, mut status: Value) -> Json<Value> {
    status["nome"] = nome.into();
    Json(status)
}

async fn meu(State(e): State<Arc<Estado>>, h: HeaderMap) -> Resultado<Json<Value>> {
    Area::ler(h).escopo(Escopo::Perfil)
        .rodar(&e, |con, quem, _| {
            let nome = dono(quem)?;
            let status = do_banco(con, &nome)?.publico(Some(agora()), agora(), true);
            Ok(com_nome(nome, status))
        })
        .await
}

/// Segundos de um campo, com teto e piso; ausente ou zero vira `None`.
fn segundos(v: Option<&Value>, min: f64, max: f64) -> Resultado<Option<f64>> {
    Ok(comum::real(v)?.map(|s| s.trunc().clamp(min, max)))
}

/// A escolha da pessoa. Texto vazio limpa; `dura_s` (até 7 dias) faz texto e emoji expirarem.
async fn definir(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<Json<Value>> {
    let mut campos: Vec<(&'static str, Sql)> = Vec::new();
    if let Some(m) = c.get("modo") {
        let modo = MODOS
            .into_iter()
            .find(|x| m.as_str() == Some(x))
            .ok_or_else(|| invalido("modo_invalido", format!("modo: {}", MODOS.join(", "))))?;
        campos.push(("modo", modo.to_owned().into()));
    }
    if c.contains_key("texto") || c.contains_key("emoji") {
        let texto = Some(cortar(&comum::texto_limpo(c.get("texto")), TEXTO_MAX)).filter(|t| !t.is_empty());
        let emoji = Some(cortar(comum::texto(ou_nada(c.get("emoji"))).trim(), EMOJI_MAX)).filter(|t| !t.is_empty());
        comum::sem_credencial(texto.as_deref().unwrap_or(""), "O status parece conter uma credencial.")?;
        let dura = segundos(c.get("dura_s"), f64::MIN, DURA_MAX_S)?.filter(|_| texto.is_some() || emoji.is_some());
        campos.extend([("texto", texto.into()), ("emoji", emoji.into()), ("expira", dura.map(|d| agora() + d).into())]);
    }
    Area::escrever(Method::PUT, h).escopo(Escopo::Perfil)
        .rodar(&e, move |con, quem, _| {
            let nome = dono(quem)?;
            if !campos.is_empty() {
                gravar(con, &nome, campos)?;
            }
            let status = do_banco(con, &nome)?.publico(Some(agora()), agora(), true);
            Ok(com_nome(nome, status))
        })
        .await
}

async fn ocioso(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<StatusCode> {
    let parado = i64::from(comum::verdade(c.get("ocioso")));
    Area::escrever(Method::PUT, h).escopo(Escopo::Perfil)
        .rodar(&e, move |con, quem, _| {
            gravar(con, &dono(quem)?, vec![("ocioso", parado.into())])?;
            Ok(StatusCode::NO_CONTENT)
        })
        .await
}

async fn atividade(State(e): State<Arc<Estado>>, h: HeaderMap, Corpo(c): Corpo) -> Resultado<StatusCode> {
    let atividade = match c.get("atividade") {
        None | Some(Value::Null) => None,
        Some(a) => Some(
            ATIVIDADES
                .into_iter()
                .find(|x| a.as_str() == Some(x))
                .ok_or_else(|| invalido("atividade_invalida", format!("atividade: {} ou null", ATIVIDADES.join(", "))))?,
        ),
    };
    let dura = segundos(c.get("dura_s"), 10.0, 600.0).map_err(|_| param_invalido())?.unwrap_or(180.0);
    Area::escrever(Method::PUT, h).escopo(Escopo::Perfil)
        .rodar(&e, move |con, quem, _| {
            let ate = atividade.map(|_| agora() + dura);
            let campos = vec![("atividade", atividade.map(str::to_owned).into()), ("atividade_ate", ate.into())];
            gravar(con, &dono(quem)?, campos)?;
            Ok(StatusCode::NO_CONTENT)
        })
        .await
}

#[cfg(test)]
mod testes {
    use super::*;

    const T: f64 = 1_000_000.0;

    fn estado(s: &Status, visto: Option<f64>, proprio: bool) -> String {
        s.publico(visto, T, proprio)["estado"].as_str().unwrap().to_owned()
    }

    #[test]
    fn estado_que_os_outros_veem() {
        let com = |modo: &str, ocioso: bool| Status { modo: modo.into(), ocioso, ..Status::default() };
        assert_eq!(estado(&com("auto", false), Some(T - 10.0), false), "online");
        assert_eq!(estado(&com("auto", false), Some(T - ONLINE_S), false), "offline");
        assert_eq!(estado(&com("auto", false), None, false), "offline");
        assert_eq!(estado(&com("auto", true), Some(T), false), "ausente");
        assert_eq!(estado(&com("ocupado", true), Some(T), false), "ocupado");
        assert_eq!(estado(&com("invisivel", false), Some(T), false), "offline");
        let meu = com("invisivel", false).publico(Some(T), T, true);
        assert_eq!((&meu["estado"], &meu["modo"]), (&json!("online"), &json!("invisivel")));
    }

    #[test]
    fn texto_e_atividade_expiram() {
        let s = Status {
            texto: Some("almoço".into()),
            emoji: Some("🍽".into()),
            expira: Some(T + 1.0),
            atividade: Some("pensando".into()),
            atividade_ate: Some(T + 1.0),
            ..Status::default()
        };
        let antes = s.publico(Some(T), T, false);
        assert_eq!((&antes["texto"], &antes["atividade"]), (&json!("almoço"), &json!("pensando")));
        let depois = s.publico(Some(T), T + 2.0, false);
        assert_eq!((&depois["texto"], &depois["emoji"], &depois["expira_em"], &depois["atividade"]), (&Value::Null, &Value::Null, &Value::Null, &Value::Null));
    }
}
