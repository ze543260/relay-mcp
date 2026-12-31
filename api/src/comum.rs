//! Peças que todas as rotas usam: relógio e datas, query e corpo com os erros do contrato, acesso ao banco (sempre
//! fora do runtime async), a trava de quem pede (`Area`) e as escritas que várias áreas fazem (evento, atividade,
//! mensagem do relay).

use std::borrow::Cow;
use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{FromRequest, FromRequestParts, Path, Request};
use axum::http::request::Parts;
use axum::http::{header, HeaderMap, Method, StatusCode};
use rusqlite::types::Value as Sql;
use rusqlite::{params, Connection, OptionalExtension, Params, Row, Transaction, TransactionBehavior};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::acesso::{self, Escopo, Perfil};
use crate::auth::{self, Quem};
use crate::erro::{ErroHttp, Resultado};
use crate::{presenca, textos, Estado};

/// Teto de itens por página nas listagens.
pub const LIMITE_PAGINA: i64 = 100;
/// Corpo JSON máximo da maioria das rotas (as que aceitam mais dizem quanto em `Corpo<MAX>`).
pub const TAM_MAX: usize = 64_000;

// ---------- relógio e datas ----------

pub fn agora() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// UTC, milissegundos truncados, sufixo `Z` (ex.: `2026-12-19T03:38:54.123Z`).
pub fn iso(ts: f64) -> String {
    let ms_total = (ts * 1000.0).floor() as i64;
    let (seg, ms) = (ms_total.div_euclid(1000), ms_total.rem_euclid(1000));
    let (dias, resto) = (seg.div_euclid(86_400), seg.rem_euclid(86_400));
    // Dias desde 1970-01-01 -> data civil (algoritmo de Howard Hinnant).
    let z = dias + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let dia = doy - (153 * mp + 2) / 5 + 1;
    let mes = if mp < 10 { mp + 3 } else { mp - 9 };
    let ano = yoe + era * 400 + i64::from(mes <= 2);
    format!("{ano:04}-{mes:02}-{dia:02}T{:02}:{:02}:{:02}.{ms:03}Z", resto / 3600, resto % 3600 / 60, resto % 60)
}

/// `iso` de coluna que pode ser nula (ou zero, que também conta como "sem data").
pub fn iso_ou_nulo(ts: Option<f64>) -> Value {
    ts.filter(|t| *t != 0.0).map_or(Value::Null, |t| iso(t).into())
}

// ---------- erros ----------

pub fn erro(status: StatusCode, codigo: impl Into<Cow<'static, str>>, detalhe: impl Into<String>) -> ErroHttp {
    ErroHttp::novo(status, codigo, detalhe)
}

pub fn invalido(codigo: impl Into<Cow<'static, str>>, detalhe: impl Into<String>) -> ErroHttp {
    erro(StatusCode::BAD_REQUEST, codigo, detalhe)
}

pub fn nao_encontrado(codigo: impl Into<Cow<'static, str>>, detalhe: impl Into<String>) -> ErroHttp {
    erro(StatusCode::NOT_FOUND, codigo, detalhe)
}

pub fn proibido(detalhe: impl Into<String>) -> ErroHttp {
    erro(StatusCode::FORBIDDEN, "proibido", detalhe)
}

pub fn conflito(codigo: impl Into<Cow<'static, str>>, detalhe: impl Into<String>) -> ErroHttp {
    erro(StatusCode::CONFLICT, codigo, detalhe)
}

pub fn param_invalido() -> ErroHttp {
    invalido("parametro_invalido", "Parâmetro numérico inválido.")
}

/// 422 `credencial_detectada` se o texto tem cara de token/chave; `detalhe` diz o que não foi feito.
pub fn sem_credencial(texto: &str, detalhe: &str) -> Resultado<()> {
    if textos::tem_credencial(texto) {
        return Err(erro(StatusCode::UNPROCESSABLE_ENTITY, "credencial_detectada", detalhe));
    }
    Ok(())
}

/// Data ISO 8601 em epoch. Sem fuso (`2026-11-05`, `2026-11-05T18:00`), vale o do servidor.
pub fn data_iso(texto: &str) -> Option<f64> {
    let texto = texto.trim();
    let instante = texto.parse::<jiff::Timestamp>().ok().or_else(|| {
        let local: jiff::civil::DateTime = texto.parse().ok()?;
        Some(local.to_zoned_datetime(jiff::tz::TimeZone::system()).ok()?.timestamp())
    })?;
    Some(instante.as_millisecond() as f64 / 1000.0)
}

pub fn erro_db(e: rusqlite::Error) -> ErroHttp {
    ErroHttp::interno("sqlite", e)
}

// ---------- query ----------

/// Query string: vale o primeiro valor de cada chave, e valor vazio é como se não viesse.
#[derive(Debug, Clone, Default)]
pub struct Consulta(HashMap<String, String>);

impl<S: Send + Sync> FromRequestParts<S> for Consulta {
    type Rejection = Infallible;

    async fn from_request_parts(partes: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(Self::ler(partes.uri.query().unwrap_or("")))
    }
}

impl Consulta {
    pub fn ler(bruta: &str) -> Self {
        let mut m = HashMap::new();
        for (k, v) in form_urlencoded::parse(bruta.as_bytes()).filter(|(_, v)| !v.is_empty()) {
            m.entry(k.into_owned()).or_insert_with(|| v.into_owned());
        }
        Self(m)
    }

    pub fn get(&self, chave: &str) -> Option<&str> {
        self.0.get(chave).map(String::as_str)
    }

    pub fn texto(&self, chave: &str) -> Option<String> {
        self.0.get(chave).cloned()
    }

    /// `?chave=1`
    pub fn ligado(&self, chave: &str) -> bool {
        self.get(chave) == Some("1")
    }

    pub fn inteiro(&self, chave: &str) -> Resultado<Option<i64>> {
        self.get(chave).map(|v| v.trim().parse::<i64>().map_err(|_| param_invalido())).transpose()
    }

    pub fn real(&self, chave: &str) -> Resultado<Option<f64>> {
        self.get(chave)
            .map(|v| v.trim().parse::<f64>().ok().filter(|f| f.is_finite()).ok_or_else(param_invalido))
            .transpose()
    }

    /// `sala` obrigatória e válida.
    pub fn sala(&self) -> Resultado<String> {
        let sala = self.texto("sala").unwrap_or_default();
        validar_sala(&sala)?;
        Ok(sala)
    }
}

// ---------- caminho ----------

pub fn rota_inexistente(metodo: &Method, caminho: &str) -> ErroHttp {
    nao_encontrado("rota", format!("Rota {metodo} {caminho} não existe."))
}

/// Parâmetros do caminho. O que não tem a forma da rota (id que não é número) não é rota: 404.
pub struct Rota<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned + Send> FromRequestParts<S> for Rota<T> {
    type Rejection = ErroHttp;

    async fn from_request_parts(partes: &mut Parts, estado: &S) -> Result<Self, ErroHttp> {
        match Path::<T>::from_request_parts(partes, estado).await {
            Ok(Path(v)) => Ok(Self(v)),
            Err(_) => Err(rota_inexistente(&partes.method, partes.uri.path())),
        }
    }
}

// ---------- corpo ----------

/// Corpo JSON (objeto) de até `MAX` bytes; vazio vale `{}`. Erros do contrato: 413 `mensagem_grande`, 400 `json_invalido`.
pub struct Corpo<const MAX: usize = TAM_MAX>(pub Map<String, Value>);

impl<S: Send + Sync, const MAX: usize> FromRequest<S> for Corpo<MAX> {
    type Rejection = ErroHttp;

    async fn from_request(req: Request, _: &S) -> Result<Self, ErroHttp> {
        let grande = || erro(StatusCode::PAYLOAD_TOO_LARGE, "mensagem_grande", format!("Pedido grande demais (máx. {} KB).", MAX / 1024));
        let declarado = req.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()?.trim().parse::<u64>().ok());
        if declarado.is_some_and(|t| t > MAX as u64) {
            return Err(grande());
        }
        let bytes = axum::body::to_bytes(req.into_body(), MAX).await.map_err(|_| grande())?;
        corpo_json(&bytes).map(Self)
    }
}

/// Corpo JSON como objeto: vazio vale `{}`.
pub fn corpo_json(corpo: &Bytes) -> Resultado<Map<String, Value>> {
    if corpo.is_empty() {
        return Ok(Map::new());
    }
    match serde_json::from_slice::<Value>(corpo) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(invalido("json_invalido", "Esperado um objeto JSON.")),
        Err(_) => Err(invalido("json_invalido", "JSON inválido.")),
    }
}

/// Inteiro de verdade (`true` não é id).
pub fn inteiro(v: Option<&Value>) -> Option<i64> {
    v.filter(|v| v.is_number()).and_then(Value::as_i64)
}

/// "Veio alguma coisa?": nulo, falso, zero e texto/lista/objeto vazio contam como não.
pub fn verdade(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64() != Some(0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// Número de um campo (aceita texto numérico); o que não veio (`ou_nada`) é `None`.
pub fn real(v: Option<&Value>) -> Resultado<Option<f64>> {
    let n = match ou_nada(v) {
        None => return Ok(None),
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        Some(_) => None,
    };
    n.filter(|n: &f64| n.is_finite()).map(Some).ok_or_else(param_invalido)
}

/// `v` se veio alguma coisa (`verdade`).
pub fn ou_nada(v: Option<&Value>) -> Option<&Value> {
    v.filter(|v| verdade(Some(v)))
}

/// O valor como texto; ausente e nulo viram "".
pub fn texto(v: Option<&Value>) -> String {
    match v {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(outro) => outro.to_string(),
    }
}

/// Texto de um campo com os espaços colapsados; o que não veio (`ou_nada`) vira "".
pub fn texto_limpo(v: Option<&Value>) -> String {
    textos::colapsar(&texto(ou_nada(v)))
}

pub fn validar_sala(sala: &str) -> Resultado<()> {
    if auth::sala_valida(sala) {
        Ok(())
    } else {
        Err(invalido("sala_invalida", "Sala deve ter 1–64 caracteres: letras, números, . - _"))
    }
}

/// `sala` do corpo, obrigatória e válida.
pub fn sala_do_corpo(c: &Map<String, Value>) -> Resultado<String> {
    let sala = c.get("sala").and_then(Value::as_str).unwrap_or_default();
    validar_sala(sala)?;
    Ok(sala.to_owned())
}

// ---------- quem ----------

/// Em nome de quem se lê: agente e sessão, o servidor decide; token mestre, o pedido diz (`eu`).
pub fn eu_de(quem: &Quem, declarado: Option<&str>) -> Option<String> {
    match &quem.nome {
        Some(n) if !quem.mestre => Some(n.clone()),
        _ => declarado.map(str::to_owned).or_else(|| quem.nome.clone()),
    }
}

/// Em nome de quem se escreve: agente e sessão, o servidor decide; token mestre direto, o pedido diz (`de` ou `eu`).
pub fn nome_de(quem: &Quem, c: &Map<String, Value>) -> Resultado<String> {
    let declarado = [c.get("de"), c.get("eu")].into_iter().find_map(ou_nada).map(|v| texto(Some(v)));
    nome_ou_declarado(quem, declarado)
}

/// `nome_de` para rotas GET, com `de`/`eu` na query.
pub fn nome_da_query(quem: &Quem, q: &Consulta) -> Resultado<String> {
    nome_ou_declarado(quem, q.texto("de").or_else(|| q.texto("eu")))
}

fn nome_ou_declarado(quem: &Quem, declarado: Option<String>) -> Resultado<String> {
    let nome = if quem.mestre && !quem.via_cookie {
        declarado.or_else(|| quem.nome.clone()).unwrap_or_default().trim().to_owned()
    } else {
        quem.nome.clone().unwrap_or_default()
    };
    if !auth::nome_valido(&nome) {
        return Err(invalido("nome_invalido", "Diga quem é (de/eu) ou use um token de agente."));
    }
    Ok(nome)
}

/// Nome de quem é humano com identidade forte: token (ou sessão dele) de agente do tipo `humano`. Token mestre nunca
/// conta, nem a sessão aberta com ele: ali o nome é escolhido livremente.
pub fn humano_confirmado(con: &Connection, quem: &Quem) -> Resultado<Option<String>> {
    let Some(nome) = quem.nome.as_deref().filter(|_| !quem.mestre) else { return Ok(None) };
    uma(con, "SELECT nome FROM agente WHERE nome=? AND tipo='humano' AND revogado IS NULL", [nome], |r| r.get(0))
}

// ---------- banco ----------

/// Todas as linhas de uma consulta.
pub fn linhas<T, P: Params>(con: &Connection, sql: &str, p: P, f: impl FnMut(&Row) -> rusqlite::Result<T>) -> Resultado<Vec<T>> {
    let mut st = con.prepare(sql).map_err(erro_db)?;
    st.query_map(p, f).map_err(erro_db)?.collect::<rusqlite::Result<_>>().map_err(erro_db)
}

/// A primeira linha, se houver.
pub fn uma<T, P: Params>(con: &Connection, sql: &str, p: P, f: impl FnOnce(&Row) -> rusqlite::Result<T>) -> Resultado<Option<T>> {
    con.query_row(sql, p, f).optional().map_err(erro_db)
}

/// INSERT, UPDATE ou DELETE; devolve quantas linhas mudaram.
pub fn executar<P: Params>(con: &Connection, sql: &str, p: P) -> Resultado<usize> {
    con.execute(sql, p).map_err(erro_db)
}

/// O valor já existe (`UNIQUE`, chave primária)?
pub fn repetido(e: &rusqlite::Error) -> bool {
    matches!(e, rusqlite::Error::SqliteFailure(x, _) if x.code == rusqlite::ErrorCode::ConstraintViolation)
}

pub fn sql_para_json(v: Sql) -> Value {
    match v {
        Sql::Null | Sql::Blob(_) => Value::Null,
        Sql::Integer(i) => i.into(),
        Sql::Real(f) => f.into(),
        Sql::Text(s) => s.into(),
    }
}

/// Coluna `i` como JSON, do tipo que estiver no banco.
pub fn coluna(r: &Row, i: usize) -> rusqlite::Result<Value> {
    r.get::<_, Sql>(i).map(sql_para_json)
}

/// `?,?,?` com `n` marcas, para `IN (...)`.
pub fn marcas(n: usize) -> String {
    vec!["?"; n].join(",")
}

fn abrir(db: &std::path::Path) -> Resultado<Connection> {
    let con = auth::abrir(db).map_err(|e| ErroHttp::interno("sqlite abrir", e))?;
    con.execute_batch("PRAGMA foreign_keys=ON").map_err(erro_db)?;
    Ok(con)
}

/// Só o banco, sem identificar ninguém (laços de espera, que já identificaram no começo, e tarefas de fundo).
pub async fn no_banco<T, F>(estado: &Arc<Estado>, f: F) -> Resultado<T>
where
    T: Send + 'static,
    F: FnOnce(&mut Connection) -> Resultado<T> + Send + 'static,
{
    let db = estado.db.clone();
    tokio::task::spawn_blocking(move || f(&mut abrir(&db)?)).await.map_err(|e| ErroHttp::interno("spawn_blocking", e))?
}

/// Abre o banco, identifica quem pede e roda `f`, tudo numa thread de bloqueio (SQLite não é async).
pub async fn com_banco<T, F>(estado: &Arc<Estado>, headers: HeaderMap, metodo: Method, f: F) -> Resultado<T>
where
    T: Send + 'static,
    F: FnOnce(&mut Connection, Quem) -> Resultado<T> + Send + 'static,
{
    let mestre = estado.token_mestre.clone();
    no_banco(estado, move |con| {
        let quem = auth::identificar(con, &headers, &metodo, &mestre)?;
        f(con, quem)
    })
    .await
}

/// `com_banco` mais presença e aparelho de quem pede. Para as rotas que conferem o canal e o escopo por conta própria
/// (mensagens); as outras usam `Area`.
pub async fn com_quem<T, F>(estado: &Arc<Estado>, headers: HeaderMap, metodo: Method, f: F) -> Resultado<T>
where
    T: Send + 'static,
    F: FnOnce(&mut Connection, Quem, Perfil) -> Resultado<T> + Send + 'static,
{
    let cabecalhos = headers.clone();
    let escreve = metodo != Method::GET;
    com_banco(estado, headers, metodo, move |con, quem| {
        presenca::marcar_visto(con, quem.nome.as_deref())?;
        presenca::registrar_dispositivo(con, &quem, &cabecalhos)?;
        let p = Perfil::carregar(con, &quem)?;
        let execucao = if escreve { crate::execucoes::ligar(con, &quem, &cabecalhos)? } else { None };
        let saida = f(con, quem, p);
        // Erro também fecha: a gravação não pode ficar ligada nesta conexão.
        crate::execucoes::fechar(con, execucao)?;
        saida
    })
    .await
}

enum Onde {
    Sala(String),
    /// `SELECT sala FROM x WHERE id=?`; sem linha, não confere nada e a rota responde o 404 dela.
    De(&'static str, Sql),
}

/// Um pedido às áreas que ainda não têm escopo próprio (tudo menos mensagens, canais, espaços e contas).
///
/// `rodar` identifica quem pede, recusa token de escopo restrito, confere cada sala que o pedido toca (404 se não lê;
/// 403 se só lê e o pedido escreve; sala nova vira canal na primeira escrita), marca presença e aparelho e roda `f`
/// numa transação: erro desfaz tudo. Escrita que deu certo acorda o tempo real.
pub struct Area {
    headers: HeaderMap,
    metodo: Method,
    salas: Vec<Onde>,
    grava: bool,
    escreve_na_sala: bool,
    /// Escopo que o token precisa ter. `None`: área sem escopo próprio, que token restrito não usa.
    escopo: Option<Escopo>,
}

impl Area {
    pub fn ler(headers: HeaderMap) -> Self {
        Self { headers, metodo: Method::GET, salas: Vec::new(), grava: false, escreve_na_sala: false, escopo: None }
    }

    pub fn escrever(metodo: Method, headers: HeaderMap) -> Self {
        Self { headers, metodo, salas: Vec::new(), grava: true, escreve_na_sala: true, escopo: None }
    }

    /// Escopo que o token precisa ter (docs/PLANO-SIGILO.md, seção 3).
    pub fn escopo(mut self, e: Escopo) -> Self {
        self.escopo = Some(e);
        self
    }

    /// Sala do pedido, já validada.
    pub fn sala(mut self, sala: &str) -> Self {
        self.salas.push(Onde::Sala(sala.to_owned()));
        self
    }

    /// Sala do objeto do pedido: `sql` devolve a sala a partir do id.
    pub fn de(mut self, sql: &'static str, id: impl Into<Sql>) -> Self {
        self.salas.push(Onde::De(sql, id.into()));
        self
    }

    /// Leitura que às vezes grava (prazo que venceu): a transação já começa com a trava de escrita.
    pub fn que_grava(mut self) -> Self {
        self.grava = true;
        self
    }

    /// Escrita em que a sala só filtra: basta poder ler o canal.
    pub fn sala_so_filtra(mut self) -> Self {
        self.escreve_na_sala = false;
        self
    }

    pub async fn rodar<T, F>(self, estado: &Arc<Estado>, f: F) -> Resultado<T>
    where
        T: Send + 'static,
        F: FnOnce(&Transaction, &Quem, &Perfil) -> Resultado<T> + Send + 'static,
    {
        let Self { headers, metodo, salas, grava, escreve_na_sala, escopo } = self;
        let escreve = metodo != Method::GET;
        let mestre = estado.token_mestre.clone();
        let (saida, mudou) = no_banco(estado, move |con| {
            let quem = auth::identificar(con, &headers, &metodo, &mestre)?;
            let p = Perfil::carregar(con, &quem)?;
            match escopo {
                Some(e) => p.exigir(e)?,
                None if p.restrito() => {
                    return Err(erro(StatusCode::FORBIDDEN, "escopo_insuficiente", "Esta área não aceita token de escopo restrito."));
                }
                None => {}
            }
            if !grava {
                // Leitura: a presença grava antes, fora da transação, para esta não precisar da trava de escrita.
                presenca::marcar_visto(con, quem.nome.as_deref())?;
                presenca::registrar_dispositivo(con, &quem, &headers)?;
            }
            let trava = if grava { TransactionBehavior::Immediate } else { TransactionBehavior::Deferred };
            let tx = con.transaction_with_behavior(trava).map_err(erro_db)?;
            // Escrita de agente: os passos vão para a execução dele (docs/PLANO-SIGILO.md, seção 5).
            let execucao = if escreve { crate::execucoes::ligar(&tx, &quem, &headers)? } else { None };
            for onde in salas {
                // `De` pode trazer o nível próprio do objeto na segunda coluna (`SELECT sala, nivel ...`).
                let (sala, nivel) = match onde {
                    Onde::Sala(s) => (Some(s), None),
                    Onde::De(sql, id) => uma(&tx, sql, [id], |r| {
                        Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<i64>>(1).ok().flatten()))
                    })?
                    .unwrap_or((None, None)),
                };
                if let Some(s) = sala.filter(|s| !s.is_empty()) {
                    acesso::conferir_sala(&tx, &p, &s, escreve_na_sala)?;
                    acesso::exigir_nivel(&tx, &p, &s, nivel)?;
                }
            }
            if grava {
                presenca::marcar_visto(&tx, quem.nome.as_deref())?;
                presenca::registrar_dispositivo(&tx, &quem, &headers)?;
            }
            let antes = tx.total_changes();
            let saida = f(&tx, &quem, &p)?;
            crate::execucoes::fechar(&tx, execucao)?;
            let mudou = tx.total_changes() != antes;
            tx.commit().map_err(erro_db)?;
            Ok((saida, mudou))
        })
        .await?;
        if escreve || mudou {
            estado.tempo_real.avisar();
        }
        Ok(saida)
    }
}

// ---------- escritas de várias áreas ----------

/// Evento de tempo real: o SSE repassa só o tipo e o id.
pub fn registrar_evento(con: &Connection, tipo: &str, sala: &str, referencia: i64) -> Resultado<()> {
    executar(con, "INSERT INTO evento (tipo, sala, msg_id, quando) VALUES (?,?,?,?)", params![tipo, sala, referencia, agora()])?;
    Ok(())
}

/// Histórico da tarefa: texto como está, o resto em JSON.
pub fn registrar_atividade(con: &Connection, tarefa: i64, de: &str, campo: &str, antes: &Value, depois: &Value) -> Resultado<()> {
    let como_texto = |v: &Value| match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        outro => Some(textos::json_legivel(outro)),
    };
    executar(
        con,
        "INSERT INTO atividade (tarefa_id, de, campo, antes, depois, quando) VALUES (?,?,?,?,?,?)",
        params![tarefa, de, campo, como_texto(antes), como_texto(depois), agora()],
    )?;
    Ok(())
}

/// Mensagem do próprio relay na sala, já na busca.
pub fn mensagem_sistema(con: &Connection, sala: &str, texto: &str) -> Resultado<i64> {
    executar(con, "INSERT INTO msg (sala, de, texto, criado) VALUES (?, 'relay', ?, ?)", params![sala, texto, agora()])?;
    let id = con.last_insert_rowid();
    indexar_mensagem(con, id, texto, None)?;
    Ok(id)
}

/// Mantém `msg_busca` (FTS sem gatilho). `antigo` = texto que estava no índice (edição ou apagamento), tirado antes.
pub fn indexar_mensagem(con: &Connection, id: i64, texto: &str, antigo: Option<&str>) -> Resultado<()> {
    if let Some(a) = antigo {
        executar(con, "INSERT INTO msg_busca(msg_busca, rowid, texto) VALUES('delete', ?, ?)", params![id, a])?;
    }
    if !texto.is_empty() {
        executar(con, "INSERT INTO msg_busca(rowid, texto) VALUES (?, ?)", params![id, texto])?;
    }
    Ok(())
}

/// Tira do banco os anexos que casam com `condicao` (SQL fixo, nunca do pedido) e devolve os ids. O arquivo sai do disco
/// com `apagar_do_disco`, só depois do commit.
pub fn tirar_anexos(con: &Connection, condicao: &str, args: &[Sql]) -> Resultado<Vec<String>> {
    linhas(con, &format!("DELETE FROM arquivo WHERE {condicao} RETURNING id"), rusqlite::params_from_iter(args), |r| r.get(0))
}

pub fn apagar_do_disco(pasta: &std::path::Path, ids: &[String]) {
    for id in ids {
        if let Err(e) = std::fs::remove_file(pasta.join(id))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!("apagar anexo {id}: {e}");
        }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn iso_em_utc_com_milissegundos() {
        assert_eq!(iso(0.0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(1_766_115_534.123_9), "2025-12-19T03:38:54.123Z");
        assert_eq!(iso(951_782_400.5), "2000-02-29T00:00:00.500Z");
    }

    #[test]
    fn data_com_e_sem_fuso() {
        assert_eq!(data_iso("2026-11-05T18:00:00Z"), Some(1_793_901_600.0));
        assert_eq!(data_iso("2026-11-05T18:00:00.250+00:00"), Some(1_793_901_600.25));
        assert_eq!(data_iso("2026-11-05T15:00:00-03:00"), data_iso("2026-11-05T18:00:00Z"));
        assert!(data_iso("2026-11-05").is_some());
        assert!(data_iso("2026-11-05T18:00").is_some());
        assert_eq!(data_iso("2026-11-05T00:00"), data_iso("2026-11-05"));
        for errada in ["", "amanhã", "05/11/2026", "2026-13-01"] {
            assert_eq!(data_iso(errada), None, "{errada}");
        }
    }

    #[test]
    fn o_que_conta_como_veio() {
        assert!(!verdade(None));
        assert!(!verdade(Some(&Value::from(0))));
        assert!(verdade(Some(&Value::from(true))));
        assert!(verdade(Some(&Value::from("x"))));
        assert_eq!(inteiro(Some(&Value::from(true))), None);
        assert_eq!(inteiro(Some(&Value::from(7))), Some(7));
    }

    #[test]
    fn query_primeiro_valor_e_vazio_nao_conta() {
        let q = Consulta::ler("a=1&a=2&b=&c=x%20y+z&todas=1");
        assert_eq!(q.get("a"), Some("1"));
        assert_eq!(q.get("b"), None);
        assert_eq!(q.get("c"), Some("x y z"));
        assert!(q.ligado("todas"));
        assert_eq!(q.inteiro("a").unwrap(), Some(1));
        assert_eq!(q.inteiro("c").unwrap_err().codigo, "parametro_invalido");
    }
}
