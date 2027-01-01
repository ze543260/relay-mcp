//! Anexos: subir, baixar e listar.
//!
//! - `POST /arquivos` (bytes no corpo; nome em `X-Nome`, com %-encoding, ou `?nome=`): fica solto até ir numa mensagem
//! - `GET /arquivos/{id}[?baixar=1]` → o conteúdo
//! - `GET /arquivos/{id}/info`      → metadados, sem o conteúdo
//! - `GET /arquivos?sala=X[&q=][&limite=]` → anexos públicos da sala, do mais novo
//!
//! Os bytes ficam em `RELAY_ARQUIVOS/<id>`; o nome original só existe no banco.

use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use axum::body::Body;
use axum::extract::State;
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use percent_encoding::{percent_decode_str, utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use regex::Regex;
use rusqlite::types::Value as Sql;
use rusqlite::{params, params_from_iter, Connection};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio_stream::StreamExt;
use tokio_util::io::ReaderStream;

use crate::acesso::{self, Perfil, Escopo};
use crate::auth::Quem;
use crate::comum::{self, agora, coluna, erro, executar, invalido, iso, linhas, nao_encontrado, nome_da_query, uma, Area, Consulta, Rota};
use crate::erro::{ErroHttp, Resultado};
use crate::limites::ENVIOS;
use crate::textos::cortar;
use crate::Estado;

/// Só estes abrem no navegador; o resto sempre baixa (HTML e SVG nunca são servidos como página).
const EXIBIVEIS: [&str; 15] = [
    "image/png", "image/jpeg", "image/gif", "image/webp", "image/avif", "application/pdf",
    "audio/mpeg", "audio/ogg", "audio/wav", "audio/webm", "audio/mp4", "audio/aac",
    "video/mp4", "video/webm", "text/plain",
];
const NOME_MAX: usize = 120;
/// Tempo máximo sem chegar nenhum byte no meio de um envio.
const ENVIO_PARADO: Duration = Duration::from_secs(60);
const NO_NOME: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~').remove(b'/');

static TIPO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[\w.+-]+/[\w.+-]+$").expect("regex de tipo"));
static PROIBIDO_NO_NOME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"[\x00-\x1f/\\:*?"<>|]"#).expect("regex de nome"));

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new().route("/arquivos", get(da_sala)).route("/arquivos/{id}/info", get(info))
}

/// À parte: um arquivo grande numa rede lenta passa do prazo das outras rotas.
pub fn rotas_de_conteudo() -> Router<Arc<Estado>> {
    Router::new().route("/arquivos", axum::routing::post(subir)).route("/arquivos/{id}", get(baixar))
}

fn inexistente() -> ErroHttp {
    nao_encontrado("arquivo_inexistente", "Arquivo não existe.")
}

/// `[\w-]{16,64}`: o id vira nome de arquivo, então nada de `/` nem `.`.
fn id_valido(id: &str) -> bool {
    (16..=64).contains(&id.chars().count()) && id.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

struct Anexo {
    nome: String,
    tipo: String,
    tamanho: i64,
    de: Option<String>,
    criado: f64,
    msg_id: Option<i64>,
    sala: Option<String>,
    duracao_ms: Option<i64>,
    waveform: Option<String>,
}

/// Adiciona `duracao_ms` e `waveform` num objeto JSON de anexo quando presentes.
pub fn inserir_campos_audio(obj: &mut Map<String, Value>, duracao_ms: Option<i64>, waveform: Option<&str>) {
    if let Some(ms) = duracao_ms {
        obj.insert("duracao_ms".into(), json!(ms));
    }
    if let Some(onda) = waveform.and_then(|w| serde_json::from_str::<Vec<u8>>(w).ok()).filter(|v| !v.is_empty()) {
        obj.insert("waveform".into(), json!(onda));
    }
}

/// `X-Audio-Duracao-Ms`: inteiro de 0 a 24 h; inválido é ignorado.
fn ler_duracao_ms(h: &HeaderMap) -> Option<i64> {
    let bruto = h.get("x-audio-duracao-ms")?.to_str().ok()?.trim();
    let v: i64 = bruto.parse().ok()?;
    (0..=86_400_000).contains(&v).then_some(v)
}

/// `X-Audio-Onda`: 1 a 64 inteiros 0–100 separados por vírgula; inválido é ignorado.
fn ler_waveform(h: &HeaderMap) -> Option<Vec<u8>> {
    let bruto = h.get("x-audio-onda")?.to_str().ok()?.trim();
    if bruto.is_empty() {
        return None;
    }
    let valores: Vec<u8> = bruto
        .split(',')
        .map(|p| p.trim().parse::<u16>().ok().filter(|&n| n <= 100).map(|n| n as u8))
        .collect::<Option<Vec<_>>>()?;
    (1..=64).contains(&valores.len()).then_some(valores)
}

/// O anexo, se quem pede pode vê-lo. Some (404) o de canal que a pessoa não lê; o de mensagem privada segue a regra dela:
/// só quem mandou, quem recebeu e o admin.
fn visivel(con: &Connection, quem: &Quem, p: &Perfil, id: &str) -> Resultado<Anexo> {
    let sql = "SELECT a.nome, a.tipo, a.tamanho, a.de, a.criado, a.msg_id, m.sala, m.para, m.de, a.duracao_ms, a.waveform FROM arquivo a \
               LEFT JOIN msg m ON m.id = a.msg_id WHERE a.id=?";
    let (anexo, para, autor): (Anexo, Option<String>, Option<String>) = uma(con, sql, [id], |r| {
        let anexo = Anexo {
            nome: r.get(0)?,
            tipo: r.get(1)?,
            tamanho: r.get(2)?,
            de: r.get(3)?,
            criado: r.get(4)?,
            msg_id: r.get(5)?,
            sala: r.get(6)?,
            duracao_ms: r.get(9)?,
            waveform: r.get(10)?,
        };
        Ok((anexo, r.get(7)?, r.get(8)?))
    })?
    .ok_or_else(inexistente)?;
    if let Some(sala) = &anexo.sala {
        acesso::conferir_sala(con, p, sala, false).map_err(|_| inexistente())?;
    }
    let privada_alheia = para.is_some_and(|para| !para.is_empty() && quem.nome.as_ref() != Some(&para) && quem.nome != autor);
    if privada_alheia && !quem.admin { Err(inexistente()) } else { Ok(anexo) }
}

async fn info(State(e): State<Arc<Estado>>, Rota(id): Rota<String>, h: HeaderMap) -> Resultado<Json<Value>> {
    if !id_valido(&id) {
        return Err(inexistente());
    }
    Area::ler(h).escopo(Escopo::ArquivoLer)
        .rodar(&e, move |con, quem, p| {
            let a = visivel(con, quem, p, &id)?;
            let mut obj = Map::new();
            obj.insert("id".into(), json!(id));
            obj.insert("nome".into(), json!(a.nome));
            obj.insert("tipo".into(), json!(a.tipo));
            obj.insert("tamanho".into(), json!(a.tamanho));
            obj.insert("de".into(), json!(a.de));
            obj.insert("criado_em".into(), json!(iso(a.criado)));
            obj.insert("msg_id".into(), json!(a.msg_id));
            obj.insert("sala".into(), json!(a.sala));
            obj.insert("url".into(), json!(format!("/arquivos/{id}")));
            inserir_campos_audio(&mut obj, a.duracao_ms, a.waveform.as_deref());
            Ok(Json(Value::Object(obj)))
        })
        .await
}

async fn da_sala(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta) -> Resultado<Json<Value>> {
    let sala = q.sala()?;
    let limite = q.inteiro("limite").map_err(|_| invalido("limite_invalido", "`limite` deve ser um número."))?.unwrap_or(50).clamp(1, 200);
    let termo = cortar(&q.get("q").unwrap_or("").trim().to_lowercase(), 200);
    Area::ler(h).escopo(Escopo::ArquivoLer)
        .sala(&sala)
        .rodar(&e, move |con, _, _| {
            let mut filtro = vec!["m.sala=?", "m.para IS NULL"];
            let mut args: Vec<Sql> = vec![sala.into()];
            if !termo.is_empty() {
                filtro.push("instr(lower(a.nome), ?) > 0");
                args.push(termo.into());
            }
            args.push(limite.into());
            let sql = format!(
                "SELECT a.id, a.nome, a.tipo, a.tamanho, a.de, a.criado, a.msg_id, a.duracao_ms, a.waveform FROM arquivo a JOIN msg m ON m.id = a.msg_id \
                 WHERE {} ORDER BY a.criado DESC LIMIT ?",
                filtro.join(" AND ")
            );
            let itens = linhas(con, &sql, params_from_iter(args), |r| {
                let id: String = r.get(0)?;
                let mut obj = Map::new();
                obj.insert("nome".into(), coluna(r, 1)?);
                obj.insert("tipo".into(), coluna(r, 2)?);
                obj.insert("tamanho".into(), coluna(r, 3)?);
                obj.insert("de".into(), coluna(r, 4)?);
                obj.insert("criado_em".into(), json!(iso(r.get(5)?)));
                obj.insert("msg_id".into(), coluna(r, 6)?);
                obj.insert("url".into(), json!(format!("/arquivos/{id}")));
                obj.insert("id".into(), json!(id));
                inserir_campos_audio(&mut obj, r.get(7)?, r.get::<_, Option<String>>(8)?.as_deref());
                Ok(Value::Object(obj))
            })?;
            Ok(Json(itens.into()))
        })
        .await
}

// ---------- subir ----------

/// Nome do arquivo sem caminho nem caractere que um sistema de arquivos recuse.
fn nome_limpo(bruto: &str) -> String {
    let base = bruto.rsplit('/').next().unwrap_or_default();
    let nome = cortar(PROIBIDO_NO_NOME.replace_all(base, "_").trim(), NOME_MAX);
    if nome.is_empty() { "arquivo".into() } else { nome }
}

/// O tipo que o cliente mandou, se tem forma de tipo; senão, pelo nome.
fn tipo_do_envio(declarado: &str, nome: &str) -> String {
    let tipo = declarado.split(';').next().unwrap_or_default().trim().to_lowercase();
    if TIPO.is_match(&tipo) { tipo } else { mime_guess::from_path(nome).first_or_octet_stream().essence_str().to_owned() }
}

/// O arquivo enquanto chega (`<id>.parcial`): sai do disco se o envio não terminar, inclusive quando o cliente desiste e o
/// pedido é cancelado no meio.
struct Parcial {
    caminho: PathBuf,
    pronto: bool,
}

impl Drop for Parcial {
    fn drop(&mut self) {
        if !self.pronto {
            let _ = std::fs::remove_file(&self.caminho);
        }
    }
}

/// Grava os `tamanho` bytes do corpo em `destino` e devolve o SHA-256.
async fn receber(corpo: Body, tamanho: u64, destino: &Path) -> Resultado<String> {
    let disco = |e: std::io::Error| ErroHttp::interno("gravar anexo", e);
    let incompleto = || invalido("upload_incompleto", "Upload interrompido.");
    let mut parcial = Parcial { caminho: destino.with_extension("parcial"), pronto: false };
    let mut arquivo = tokio::fs::File::create(&parcial.caminho).await.map_err(disco)?;
    let mut blocos = corpo.into_data_stream();
    let (mut hash, mut recebido) = (Sha256::new(), 0);
    while recebido < tamanho {
        let bloco = tokio::time::timeout(ENVIO_PARADO, blocos.next()).await.map_err(|_| incompleto())?;
        let bloco = bloco.ok_or_else(incompleto)?.map_err(|_| incompleto())?;
        recebido += bloco.len() as u64;
        hash.update(&bloco);
        arquivo.write_all(&bloco).await.map_err(disco)?;
    }
    if recebido != tamanho {
        return Err(incompleto());
    }
    arquivo.flush().await.map_err(disco)?;
    tokio::fs::rename(&parcial.caminho, destino).await.map_err(disco)?;
    parcial.pronto = true;
    Ok(hex::encode(hash.finalize()))
}

async fn subir(State(e): State<Arc<Estado>>, h: HeaderMap, q: Consulta, corpo: Body) -> Resultado<(StatusCode, Json<Value>)> {
    let cabecalho = |nome: &str| h.get(nome).and_then(|v| v.to_str().ok()).unwrap_or_default().to_owned();
    if !h.contains_key(header::CONTENT_LENGTH) {
        return Err(erro(StatusCode::LENGTH_REQUIRED, "tamanho_obrigatorio", "Content-Length obrigatório."));
    }
    let tamanho: u64 = cabecalho("content-length").trim().parse().map_err(|_| comum::param_invalido())?;
    if tamanho == 0 {
        return Err(invalido("arquivo_vazio", "Arquivo vazio."));
    }
    if tamanho > e.arquivo_max {
        let detalhe = format!("Arquivo grande demais (máx. {} MB).", e.arquivo_max / 1024 / 1024);
        return Err(erro(StatusCode::PAYLOAD_TOO_LARGE, "arquivo_grande", detalhe));
    }
    let bruto = Some(cabecalho("x-nome")).filter(|n| !n.is_empty()).or_else(|| q.texto("nome")).unwrap_or_default();
    let nome = nome_limpo(&percent_decode_str(&bruto).decode_utf8_lossy());
    let tipo = tipo_do_envio(&cabecalho("content-type"), &nome);
    let duracao_ms = ler_duracao_ms(&h);
    let waveform = ler_waveform(&h);
    let waveform_json = waveform.as_ref().and_then(|v| serde_json::to_string(v).ok());
    let de = Area::escrever(Method::POST, h).escopo(Escopo::ArquivoEscrever)
        .rodar(&e, move |_, quem, _| {
            let de = nome_da_query(quem, &q)?;
            ENVIOS.gastar(&de, "Devagar: limite de envio atingido.")?;
            Ok(de)
        })
        .await?;

    tokio::fs::create_dir_all(&e.pasta_arquivos).await.map_err(|x| ErroHttp::interno("pasta de anexos", x))?;
    let id = crate::sessao::novo_id()?;
    let destino = e.pasta_arquivos.join(&id);
    let sha256 = receber(corpo, tamanho, &destino).await?;
    let mut obj = Map::new();
    obj.insert("id".into(), json!(id));
    obj.insert("nome".into(), json!(nome));
    obj.insert("tipo".into(), json!(tipo));
    obj.insert("tamanho".into(), json!(tamanho));
    obj.insert("url".into(), json!(format!("/arquivos/{id}")));
    inserir_campos_audio(&mut obj, duracao_ms, waveform_json.as_deref());
    let resposta = Value::Object(obj);
    let gravado = comum::no_banco(&e, move |con| {
        let sql = "INSERT INTO arquivo (id, nome, tipo, tamanho, sha256, de, criado, duracao_ms, waveform) VALUES (?,?,?,?,?,?,?,?,?)";
        executar(con, sql, params![id, nome, tipo, tamanho as i64, sha256, de, agora(), duracao_ms, waveform_json])
    })
    .await;
    if let Err(x) = gravado {
        let _ = tokio::fs::remove_file(&destino).await; // sem a linha no banco, ninguém mais acharia o arquivo
        return Err(x);
    }
    Ok((StatusCode::CREATED, Json(resposta)))
}

// ---------- baixar ----------

/// Interpreta um único intervalo `Range: bytes=inicio-fim | inicio- | -sufixo` (RFC 9110).
/// `None` = cabeçalho ausente ou multi-range (serve 200 completo); `Some(Err(()))` = 416.
fn parse_range(cabecalho: Option<&str>, tamanho: u64) -> Option<Result<(u64, u64), ()>> {
    let bruto = cabecalho?.trim();
    let spec = bruto.strip_prefix("bytes=").or_else(|| bruto.strip_prefix("BYTES="))?.trim();
    if spec.contains(',') {
        return None;
    }
    let Some((ini_s, fim_s)) = spec.split_once('-') else { return Some(Err(())) };
    let (ini_s, fim_s) = (ini_s.trim(), fim_s.trim());
    if tamanho == 0 {
        return Some(Err(()));
    }
    if ini_s.is_empty() {
        let Ok(sufixo) = fim_s.parse::<u64>() else { return Some(Err(())) };
        if sufixo == 0 {
            return Some(Err(()));
        }
        let inicio = tamanho.saturating_sub(sufixo);
        return Some(Ok((inicio, tamanho - 1)));
    }
    let Ok(inicio) = ini_s.parse::<u64>() else { return Some(Err(())) };
    if inicio >= tamanho {
        return Some(Err(()));
    }
    let fim = if fim_s.is_empty() {
        tamanho - 1
    } else {
        let Ok(f) = fim_s.parse::<u64>() else { return Some(Err(())) };
        if f < inicio {
            return Some(Err(()));
        }
        f.min(tamanho - 1)
    };
    Some(Ok((inicio, fim)))
}

async fn baixar(State(e): State<Arc<Estado>>, Rota(id): Rota<String>, h: HeaderMap, q: Consulta) -> Resultado<Response> {
    if !id_valido(&id) {
        return Err(inexistente());
    }
    let caminho = e.pasta_arquivos.join(&id);
    let range_cab = h.get(header::RANGE).and_then(|v| v.to_str().ok()).map(str::to_owned);
    let anexo = Area::ler(h).escopo(Escopo::ArquivoLer).rodar(&e, move |con, quem, p| visivel(con, quem, p, &id)).await?;
    let mut arquivo = tokio::fs::File::open(&caminho).await.map_err(|_| inexistente())?;
    let tamanho = arquivo.metadata().await.map_err(|x| ErroHttp::interno("ler anexo", x))?.len();

    let exibir = EXIBIVEIS.contains(&anexo.tipo.as_str()) && !q.ligado("baixar");
    let (tipo, modo) = if exibir { (anexo.tipo.as_str(), "inline") } else { ("application/octet-stream", "attachment") };
    let disposicao = format!("{modo}; filename*=UTF-8''{}", utf8_percent_encode(&anexo.nome, NO_NOME));

    let intervalo = match parse_range(range_cab.as_deref(), tamanho) {
        Some(Err(())) => {
            let mut r = StatusCode::RANGE_NOT_SATISFIABLE.into_response();
            let hs = r.headers_mut();
            hs.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
            hs.insert(
                header::CONTENT_RANGE,
                HeaderValue::from_str(&format!("bytes */{tamanho}")).map_err(|x| ErroHttp::interno("cabeçalho do anexo", x))?,
            );
            return Ok(r);
        }
        Some(Ok(par)) => Some(par),
        None => None,
    };

    let (mut r, len_resp) = match intervalo {
        Some((inicio, fim)) => {
            let len = fim - inicio + 1;
            arquivo.seek(SeekFrom::Start(inicio)).await.map_err(|x| ErroHttp::interno("seek anexo", x))?;
            let corpo = Body::from_stream(ReaderStream::with_capacity(arquivo.take(len), 64 * 1024));
            let mut resp = (StatusCode::PARTIAL_CONTENT, corpo).into_response();
            let cr = format!("bytes {inicio}-{fim}/{tamanho}");
            resp.headers_mut()
                .insert(header::CONTENT_RANGE, HeaderValue::from_str(&cr).map_err(|x| ErroHttp::interno("cabeçalho do anexo", x))?);
            (resp, len)
        }
        None => (Body::from_stream(ReaderStream::with_capacity(arquivo, 64 * 1024)).into_response(), tamanho),
    };

    let cabecalhos = r.headers_mut();
    for (nome, valor) in [
        (header::CONTENT_TYPE, tipo),
        (header::CONTENT_DISPOSITION, disposicao.as_str()),
        (header::CONTENT_SECURITY_POLICY, "sandbox; default-src 'none'; img-src 'self'; media-src 'self'; style-src 'unsafe-inline'"),
        (header::CACHE_CONTROL, "private, max-age=31536000, immutable"),
        (header::ACCEPT_RANGES, "bytes"),
    ] {
        cabecalhos.insert(nome, HeaderValue::from_str(valor).map_err(|x| ErroHttp::interno("cabeçalho do anexo", x))?);
    }
    cabecalhos.insert(header::CONTENT_LENGTH, HeaderValue::from(len_resp));
    Ok(r)
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn nomes_e_tipos() {
        assert_eq!(nome_limpo("../../etc/passwd"), "passwd");
        assert_eq!(nome_limpo("relatório: final?.pdf"), "relatório_ final_.pdf");
        assert_eq!(nome_limpo("pasta/"), "arquivo");
        assert_eq!(nome_limpo(&"é".repeat(200)).chars().count(), NOME_MAX);
        assert_eq!(tipo_do_envio("Image/PNG; charset=x", "a.txt"), "image/png");
        assert_eq!(tipo_do_envio("lixo", "a.pdf"), "application/pdf");
        assert_eq!(tipo_do_envio("", "sem-extensao"), "application/octet-stream");
    }

    #[test]
    fn id_que_vira_arquivo() {
        assert!(id_valido("abcDEF123_-xyz4567"));
        assert!(!id_valido("curto"));
        assert!(!id_valido("../../../etc/passwd"));
        assert!(!id_valido("abcDEF123.xyz456789"));
    }

    #[tokio::test]
    async fn envio_que_falha_nao_deixa_resto() {
        let pasta = std::env::temp_dir().join(format!("relay-envio-{}", std::process::id()));
        std::fs::create_dir_all(&pasta).unwrap();
        let destino = pasta.join("anexo");
        assert_eq!(receber(Body::from("abc"), 5, &destino).await.unwrap_err().codigo, "upload_incompleto");
        assert_eq!(receber(Body::from("abcdef"), 5, &destino).await.unwrap_err().codigo, "upload_incompleto");
        assert_eq!(std::fs::read_dir(&pasta).unwrap().count(), 0);
        let sha = receber(Body::from("abc"), 3, &destino).await.unwrap();
        assert_eq!(sha, "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(std::fs::read(&destino).unwrap(), b"abc");
        std::fs::remove_dir_all(&pasta).unwrap();
    }
}
