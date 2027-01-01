//! Transcrição de áudios curtos (`POST /transcrever`) e transcrição em segundo plano de mensagens de áudio.
//!
//! - `POST /transcrever`: multipart (`audio` + `sala`) → `{ "transcricao": "...", "duracao_ms": 0 }`.
//!   Valida acesso/sigilo da sala, rate limit (`limites::AUDIOS`), tamanho (10 MB) e magic bytes, envia ao escriba
//!   local com `--prompt` dinâmico (nomes/apelidos do espaço + glossário) e normaliza menções a agentes.
//! - `transcrever_mensagem`: chamado em segundo plano por `POST /mensagens` quando um anexo `audio/*` vai com texto vazio.
//!   Ao concluir, atualiza `msg.texto`, `transcrevendo=0`, FTS, cria pedidos `tipo='audio'` se houver menção a agente
//!   e emite SSE `editada`.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, HeaderMap, Method, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use percent_encoding::{utf8_percent_encode, NON_ALPHANUMERIC};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};
use tokio_stream::StreamExt;

use crate::acesso;
use crate::comum::{self, com_quem, erro, erro_db, invalido, no_banco};
use crate::erro::{ErroHttp, Resultado};
use crate::limites::AUDIOS;
use crate::textos::normalizar;
use crate::Estado;

/// Tamanho máximo de áudio aceito para transcrição (10 MB).
pub const AUDIO_MAX_BYTES: usize = 10 * 1024 * 1024;
/// Limite do corpo multipart (áudio + folga de cabeçalhos/campos).
const LIMITE_CORPO: usize = AUDIO_MAX_BYTES + 256 * 1024;
/// Duração máxima para transcrição automática (3 min); acima disso segue como anexo comum.
pub const AUDIO_MAX_MS: i64 = 180_000;
/// Glossário padrão injetado no `--prompt` do Whisper.
const GLOSSARIO_PADRAO: &str = "relay, MCP, Kanban, workflow, PR, deploy, React, Kotlin, VPS";

/// Palavras comuns em português que nunca devem virar menção por distância 1.
const PALAVRAS_COMUNS: &[&str] = &[
    "como", "para", "pelo", "pela", "mais", "muito", "tudo", "isso", "aqui", "hoje", "nome", "casa", "fala", "fale",
    "pode", "fazer", "essa", "esse", "esta", "este", "aqui", "logo", "toda", "todo", "cada", "onde", "hora", "lado",
    "modo", "tipo", "novo", "nova", "base", "item", "menu", "link", "tela", "erro", "dado", "fila", "sala", "tema",
    "time", "povo", "nota", "vida", "obra", "lixo", "peso", "caso", "meio", "jeito", "parte", "ponto", "texto",
    "audio", "video", "plano", "teste", "build", "merge", "lista", "linha", "pasta", "porta", "chave", "valor",
];

/// Palavras que precedem um vocativo ou destinatário na fala em pt-BR (usado para fuzzy distância 1 sem `@`).
const PRE_DESTINO: &[&str] = &[
    "oi", "ola", "opa", "ei", "fala", "salve", "pro", "pra", "para", "ao", "com", "do", "da", "e", "o", "a",
    "manda", "passa", "pede", "avisa", "chama", "pergunta",
];

pub fn rotas() -> Router<Arc<Estado>> {
    Router::new()
        .route("/transcrever", post(transcrever))
        .layer(DefaultBodyLimit::disable())
}

/// Magic bytes dos contêineres/codecs de áudio suportados (WebM/MKV, Ogg, WAV, MP4/M4A, FLAC, MP3/AAC, AMR).
pub fn magic_valido(b: &[u8]) -> bool {
    if b.len() < 4 {
        return false;
    }
    b.starts_with(&[0x1A, 0x45, 0xDF, 0xA3])
        || b.starts_with(b"OggS")
        || (b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WAVE")
        || (b.len() >= 12 && &b[4..8] == b"ftyp")
        || b.starts_with(b"fLaC")
        || b.starts_with(b"ID3")
        || b.starts_with(b"#!AMR")
        || (b[0] == 0xFF && (b[1] & 0xE0) == 0xE0)
}

// ---------- multipart ----------

fn boundary_de(ct: &str) -> Option<String> {
    if !ct.to_ascii_lowercase().starts_with("multipart/form-data") {
        return None;
    }
    for parte in ct.split(';').skip(1) {
        if let Some((k, v)) = parte.trim().split_once('=')
            && k.trim().eq_ignore_ascii_case("boundary")
        {
            let b = v.trim().trim_matches('"');
            if !b.is_empty() {
                return Some(b.to_owned());
            }
        }
    }
    None
}

fn nome_campo(cabecalhos: &str) -> Option<String> {
    for linha in cabecalhos.lines() {
        let Some((k, v)) = linha.split_once(':') else { continue };
        if !k.trim().eq_ignore_ascii_case("content-disposition") {
            continue;
        }
        for param in v.split(';').skip(1) {
            if let Some((pk, pv)) = param.trim().split_once('=')
                && pk.trim().eq_ignore_ascii_case("name")
            {
                return Some(pv.trim().trim_matches('"').to_owned());
            }
        }
    }
    None
}

fn achar(palheiro: &[u8], agulha: &[u8]) -> Option<usize> {
    palheiro.windows(agulha.len()).position(|w| w == agulha)
}

struct EntradaMultipart {
    sala: String,
    audio: Vec<u8>,
    de: Option<String>,
}

fn parse_multipart(corpo: &[u8], boundary: &str) -> Resultado<EntradaMultipart> {
    let inval = || invalido("multipart_invalido", "Corpo multipart inválido.");
    let delim = format!("--{boundary}").into_bytes();
    let mut pos = achar(corpo, &delim).ok_or_else(inval)?;
    let mut sala: Option<String> = None;
    let mut audio: Option<Vec<u8>> = None;
    let mut de: Option<String> = None;

    while pos < corpo.len() {
        pos += delim.len();
        if corpo[pos..].starts_with(b"--") {
            break;
        }
        if corpo[pos..].starts_with(b"\r\n") {
            pos += 2;
        } else if corpo[pos..].starts_with(b"\n") {
            pos += 1;
        } else {
            return Err(inval());
        }
        let resto = &corpo[pos..];
        let (fim_cab, pulo) = match achar(resto, b"\r\n\r\n") {
            Some(i) => (i, 4),
            None => match achar(resto, b"\n\n") {
                Some(i) => (i, 2),
                None => return Err(inval()),
            },
        };
        let cab_str = String::from_utf8_lossy(&resto[..fim_cab]);
        let inicio_dados = pos + fim_cab + pulo;
        let prox = achar(&corpo[inicio_dados..], &delim).ok_or_else(inval)?;
        let mut fim_dados = inicio_dados + prox;
        if fim_dados >= inicio_dados + 2 && &corpo[fim_dados - 2..fim_dados] == b"\r\n" {
            fim_dados -= 2;
        } else if fim_dados >= inicio_dados + 1 && corpo[fim_dados - 1] == b'\n' {
            fim_dados -= 1;
        }
        let dados = &corpo[inicio_dados..fim_dados];
        if let Some(campo) = nome_campo(&cab_str) {
            match campo.as_str() {
                "sala" => sala = Some(String::from_utf8_lossy(dados).trim().to_owned()),
                "audio" => audio = Some(dados.to_vec()),
                "de" => de = Some(String::from_utf8_lossy(dados).trim().to_owned()).filter(|s| !s.is_empty()),
                _ => {}
            }
        }
        pos = inicio_dados + prox;
    }

    let sala = sala.filter(|s| !s.is_empty()).ok_or_else(|| invalido("sala_obrigatoria", "Informe a sala no multipart."))?;
    let audio = audio.ok_or_else(|| invalido("audio_ausente", "Envie o campo `audio` no multipart."))?;
    Ok(EntradaMultipart { sala, audio, de })
}

async fn ler_corpo_limitado(h: &HeaderMap, corpo: Body) -> Resultado<Vec<u8>> {
    if let Some(cl) = h.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|s| s.trim().parse::<usize>().ok())
        && cl > LIMITE_CORPO
    {
        return Err(erro(StatusCode::PAYLOAD_TOO_LARGE, "audio_grande", "Áudio grande demais (máx. 10 MB)."));
    }
    let mut dados = Vec::new();
    let mut blocos = corpo.into_data_stream();
    while let Some(bloco) = blocos.next().await {
        let bloco = bloco.map_err(|_| invalido("upload_incompleto", "Envio de áudio interrompido."))?;
        if dados.len() + bloco.len() > LIMITE_CORPO {
            return Err(erro(StatusCode::PAYLOAD_TOO_LARGE, "audio_grande", "Áudio grande demais (máx. 10 MB)."));
        }
        dados.extend_from_slice(&bloco);
    }
    Ok(dados)
}

// ---------- prompt e normalização de menções ----------

/// Espaço do canal (existente ou deduzido do prefixo).
fn espaco_da_sala(con: &Connection, sala: &str) -> Resultado<String> {
    if let Some(esp) = con
        .query_row("SELECT espaco FROM canal WHERE nome=?", [sala], |r| r.get::<_, String>(0))
        .optional()
        .map_err(erro_db)?
    {
        return Ok(esp);
    }
    acesso::espaco_do_nome(con, sala)
}

/// Monta o `--prompt` inicial para o Whisper: nomes e apelidos dos participantes do espaço + glossário técnico.
pub fn montar_prompt(con: &Connection, sala: &str) -> Resultado<String> {
    let espaco = espaco_da_sala(con, sala)?;
    let mut st = con
        .prepare(
            "SELECT a.nome, ap.apelido
               FROM espaco_membro em
               JOIN agente a ON a.nome = em.nome AND a.revogado IS NULL
               LEFT JOIN apelido ap ON ap.nome = a.nome
              WHERE em.espaco = ?
              ORDER BY (a.tipo = 'ia') DESC, a.nome",
        )
        .map_err(erro_db)?;
    let mut itens: Vec<String> = Vec::new();
    let mut vistos: HashSet<String> = HashSet::new();
    let mut adicionar = |s: &str| {
        let limpo = s.trim();
        if !limpo.is_empty() && vistos.insert(limpo.to_lowercase()) {
            itens.push(limpo.to_owned());
        }
    };
    let linhas = st
        .query_map([&espaco], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))
        .map_err(erro_db)?;
    for l in linhas {
        let (nome, apelido) = l.map_err(erro_db)?;
        if let Some(ap) = apelido {
            adicionar(&ap);
        }
        adicionar(&nome);
    }
    let glossario = std::env::var("RELAY_AUDIO_GLOSSARIO")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| GLOSSARIO_PADRAO.to_owned());
    for termo in glossario.split(',') {
        adicionar(termo);
    }
    Ok(itens.join(", ").chars().take(500).collect())
}

#[derive(Clone, Debug)]
struct AgenteAlvo {
    /// Handle usado após `@` (o apelido, se houver e sem espaços; senão o nome canônico).
    handle: String,
    /// Versões normalizadas (minúsculas, sem acento) que apontam para este agente.
    chaves: Vec<String>,
}

fn carregar_agentes_sala(con: &Connection, sala: &str) -> Resultado<Vec<AgenteAlvo>> {
    let espaco = espaco_da_sala(con, sala)?;
    let mut st = con
        .prepare(
            "SELECT a.nome, ap.apelido
               FROM espaco_membro em
               JOIN agente a ON a.nome = em.nome AND a.tipo = 'ia' AND a.revogado IS NULL
               LEFT JOIN apelido ap ON ap.nome = a.nome
              WHERE em.espaco = ?
              ORDER BY a.nome",
        )
        .map_err(erro_db)?;
    let mut alvos = Vec::new();
    let linhas = st
        .query_map([&espaco], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))
        .map_err(erro_db)?;
    for l in linhas {
        let (nome, apelido) = l.map_err(erro_db)?;
        let handle = apelido
            .as_deref()
            .filter(|a| !a.is_empty() && !a.chars().any(char::is_whitespace))
            .map(str::to_owned)
            .unwrap_or_else(|| nome.clone());
        let mut chaves = vec![normalizar(&nome)];
        if let Some(ap) = apelido {
            let n = normalizar(&ap);
            if !n.is_empty() && !chaves.contains(&n) {
                chaves.push(n);
            }
        }
        alvos.push(AgenteAlvo { handle, chaves });
    }
    Ok(alvos)
}

/// Distância de Levenshtein (edit distance) para palavras curtas.
fn levenshtein(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.len().abs_diff(b.len()) > 1 {
        return a.len().abs_diff(b.len());
    }
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    let mut curr = vec![0; b.len() + 1];
    for (i, &ca) in a.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b.iter().enumerate() {
            let custo = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + custo);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b.len()]
}

fn char_token(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-')
}

/// Normaliza menções faladas a agentes IA (ex.: `"Prisma, ..."` → `"@prisma, ..."`, `"Cláudio"` → `"@claudio"`,
/// `"Lumi, ..."` → `"@lume, ..."`).
pub fn normalizar_mencoes(con: &Connection, sala: &str, texto: &str) -> Resultado<String> {
    if texto.trim().is_empty() {
        return Ok(texto.to_owned());
    }
    let alvos = carregar_agentes_sala(con, sala)?;
    Ok(normalizar_mencoes_com_alvos(texto, &alvos))
}

fn normalizar_mencoes_com_alvos(texto: &str, alvos: &[AgenteAlvo]) -> String {
    if alvos.is_empty() {
        return texto.to_owned();
    }
    let mut exatos: HashMap<&str, &str> = HashMap::new();
    for a in alvos {
        for c in &a.chaves {
            if !c.contains(' ') {
                exatos.insert(c.as_str(), a.handle.as_str());
            }
        }
    }

    let mut out = String::with_capacity(texto.len() + 16);
    let mut idx = 0;
    let mut inicio_clausula = true;
    let mut palavra_anterior = String::new();

    while idx < texto.len() {
        let resto = &texto[idx..];
        let mut chars = resto.chars();
        let Some(c) = chars.next() else { break };

        // Token `@palavra` (não precedido por caractere de palavra, para não pegar e-mails).
        let prev_eh_palavra = out.chars().last().is_some_and(char_token);
        if c == '@' && !prev_eh_palavra {
            let mut fim = c.len_utf8();
            for ch in resto[fim..].chars() {
                if char_token(ch) || ch == '.' {
                    fim += ch.len_utf8();
                } else {
                    break;
                }
            }
            // Retira ponto final que fecha a frase (`@prisma.`).
            while fim > 1 && resto.as_bytes()[fim - 1] == b'.' {
                fim -= 1;
            }
            let bruto = &resto[1..fim];
            if !bruto.is_empty() {
                let norm = normalizar(bruto);
                if let Some(handle) = resolver_handle(&norm, true, &exatos, alvos) {
                    out.push('@');
                    out.push_str(handle);
                } else {
                    out.push_str(&resto[..fim]);
                }
                idx += fim;
                inicio_clausula = false;
                palavra_anterior = norm;
                continue;
            }
        }

        if char_token(c) {
            let mut fim = c.len_utf8();
            for ch in resto[fim..].chars() {
                if char_token(ch) {
                    fim += ch.len_utf8();
                } else {
                    break;
                }
            }
            let palavra = &resto[..fim];
            let norm = normalizar(palavra);
            let prev_bloqueia = out.chars().last().is_some_and(|ch| char_token(ch) || matches!(ch, '@' | '.' | '/'));
            let contexto_vocativo = inicio_clausula || PRE_DESTINO.contains(&palavra_anterior.as_str());
            if !prev_bloqueia && let Some(handle) = resolver_handle(&norm, contexto_vocativo, &exatos, alvos) {
                out.push('@');
                out.push_str(handle);
            } else {
                out.push_str(palavra);
            }
            idx += fim;
            inicio_clausula = false;
            palavra_anterior = norm;
            continue;
        }

        out.push(c);
        idx += c.len_utf8();
        if matches!(c, '.' | '!' | '?' | '\n' | ';' | ':') {
            inicio_clausula = true;
            palavra_anterior.clear();
        } else if !c.is_whitespace() && c != ',' {
            inicio_clausula = false;
        }
    }
    out
}

fn resolver_handle<'a>(
    norm: &str,
    permitir_fuzzy: bool,
    exatos: &HashMap<&str, &'a str>,
    alvos: &'a [AgenteAlvo],
) -> Option<&'a str> {
    if let Some(&h) = exatos.get(norm) {
        return Some(h);
    }
    if !permitir_fuzzy || norm.chars().count() < 4 || PALAVRAS_COMUNS.contains(&norm) {
        return None;
    }
    let primeira = norm.chars().next()?;
    let mut achado: Option<&str> = None;
    for a in alvos {
        for c in &a.chaves {
            if c.contains(' ') || c.chars().count() < 4 || c.chars().next() != Some(primeira) {
                continue;
            }
            if levenshtein(norm, c) == 1 {
                if let Some(ja) = achado
                    && ja != a.handle
                {
                    return None; // ambíguo
                }
                achado = Some(a.handle.as_str());
            }
        }
    }
    achado
}

// ---------- cliente do escriba ----------

#[derive(Deserialize)]
struct RespostaEscriba {
    #[serde(default)]
    transcricao: String,
    #[serde(default)]
    duracao_ms: u64,
}

#[derive(Deserialize)]
struct ErroEscriba {
    #[serde(default)]
    erro: String,
}

async fn chamar_escriba(e: &Estado, audio: Vec<u8>, prompt: &str) -> Resultado<(String, u64)> {
    let Some(base) = &e.escriba else {
        return Err(ErroHttp::novo(
            StatusCode::SERVICE_UNAVAILABLE,
            "transcricao_indisponivel",
            "Serviço de transcrição não configurado.",
        ));
    };
    let mut req = e
        .http_escriba
        .post(format!("{base}/transcrever"))
        .bearer_auth(&e.token_mestre)
        .header(header::CONTENT_TYPE, "application/octet-stream")
        .body(audio);
    if !prompt.is_empty() {
        let codificado = utf8_percent_encode(prompt, NON_ALPHANUMERIC).to_string();
        req = req.header("X-Prompt", codificado);
    }
    let resp = req.send().await.map_err(|err| {
        tracing::warn!("escriba /transcrever: {err}");
        ErroHttp::novo(
            StatusCode::SERVICE_UNAVAILABLE,
            "transcricao_indisponivel",
            "O serviço de transcrição não respondeu.",
        )
    })?;
    let status = resp.status();
    let corpo = resp.bytes().await.unwrap_or_default();
    if status.is_success() {
        let ok: RespostaEscriba = serde_json::from_slice(&corpo)
            .map_err(|err| ErroHttp::interno("resposta do escriba inválida", err))?;
        return Ok((ok.transcricao, ok.duracao_ms));
    }
    let codigo = serde_json::from_slice::<ErroEscriba>(&corpo).map(|x| x.erro).unwrap_or_default();
    match (status, codigo.as_str()) {
        (StatusCode::BAD_REQUEST, "audio_longo") => Err(invalido("audio_longo", "Áudio longo demais (máx. 3 min).")),
        (StatusCode::BAD_REQUEST, "arquivo_vazio") => Err(invalido("arquivo_vazio", "Áudio vazio.")),
        (StatusCode::BAD_REQUEST, _) => Err(invalido("audio_invalido", "Formato de áudio inválido.")),
        (StatusCode::PAYLOAD_TOO_LARGE, _) => {
            Err(erro(StatusCode::PAYLOAD_TOO_LARGE, "audio_grande", "Áudio grande demais (máx. 10 MB)."))
        }
        (StatusCode::SERVICE_UNAVAILABLE, "ocupado") => Err(ErroHttp::novo(
            StatusCode::SERVICE_UNAVAILABLE,
            "ocupado",
            "Transcrição ocupada; tente de novo em instantes.",
        )
        .tentar_em(3)),
        _ => {
            tracing::warn!("escriba /transcrever respondeu {status}: {}", String::from_utf8_lossy(&corpo));
            Err(ErroHttp::novo(
                StatusCode::SERVICE_UNAVAILABLE,
                "transcricao_indisponivel",
                "Não foi possível transcrever o áudio agora.",
            ))
        }
    }
}

// ---------- rotas HTTP ----------

/// `POST /transcrever` (modo "Inserir como texto"): valida sala/sigilo e limites, transcreve no escriba e devolve
/// `{ "transcricao": "...", "duracao_ms": 0 }` sem postar na sala.
async fn transcrever(State(e): State<Arc<Estado>>, h: HeaderMap, corpo: Body) -> Resultado<Json<Value>> {
    let ct = h.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    let boundary = boundary_de(&ct).ok_or_else(|| invalido("multipart_invalido", "Envie multipart/form-data com `sala` e `audio`."))?;
    let bruto = ler_corpo_limitado(&h, corpo).await?;
    let entrada = parse_multipart(&bruto, &boundary)?;
    comum::validar_sala(&entrada.sala)?;
    if entrada.audio.is_empty() {
        return Err(invalido("arquivo_vazio", "Áudio vazio."));
    }
    if entrada.audio.len() > AUDIO_MAX_BYTES {
        return Err(erro(StatusCode::PAYLOAD_TOO_LARGE, "audio_grande", "Áudio grande demais (máx. 10 MB)."));
    }
    if !magic_valido(&entrada.audio) {
        return Err(invalido("audio_invalido", "Formato de áudio inválido."));
    }

    let sala = entrada.sala.clone();
    let de_campo = entrada.de.clone();
    let prompt = com_quem(&e, h, Method::POST, move |con, quem, p| {
        acesso::conferir_sala(con, &p, &sala, true)?;
        let chave = if quem.mestre && !quem.via_cookie {
            de_campo.or_else(|| quem.nome.clone()).unwrap_or_else(|| "mestre".into())
        } else {
            quem.nome.clone().unwrap_or_else(|| "anonimo".into())
        };
        AUDIOS.gastar(&chave, "Devagar: limite de transcrições atingido (máx. 10/min).")?;
        montar_prompt(con, &sala)
    })
    .await?;

    let (bruta, duracao_ms) = chamar_escriba(&e, entrada.audio, &prompt).await?;
    let transcricao = if bruta.trim().is_empty() {
        String::new()
    } else {
        let sala = entrada.sala;
        no_banco(&e, move |con| normalizar_mencoes(con, &sala, &bruta)).await?
    };
    Ok(Json(json!({ "transcricao": transcricao, "duracao_ms": duracao_ms })))
}

// ---------- transcrição em segundo plano ----------

/// Transcreve um anexo de áudio em segundo plano e atualiza a mensagem + FTS + pedidos `tipo='audio'` + SSE `editada`.
pub async fn transcrever_mensagem(
    e: Arc<Estado>,
    sala: String,
    msg_id: i64,
    de: String,
    para: Option<String>,
    arquivo_id: String,
) {
    let caminho = e.pasta_arquivos.join(&arquivo_id);
    let resultado = async {
        let bytes = tokio::fs::read(&caminho).await.map_err(|err| format!("ler anexo {arquivo_id}: {err}"))?;
        if bytes.is_empty() || bytes.len() > AUDIO_MAX_BYTES || !magic_valido(&bytes) {
            return Err("áudio inválido ou acima do limite".to_owned());
        }
        let s_prompt = sala.clone();
        let prompt = no_banco(&e, move |con| montar_prompt(con, &s_prompt))
            .await
            .map_err(|err| err.detalhe)?;
        chamar_escriba(&e, bytes, &prompt).await.map_err(|err| err.detalhe)
    }
    .await;

    let transcricao = match resultado {
        Ok((texto, _)) => Some(texto),
        Err(motivo) => {
            tracing::warn!("transcrição da msg #{msg_id} falhou: {motivo}");
            None
        }
    };

    let s_fim = sala.clone();
    let gravado = no_banco(&e, move |con| {
        let tx = con.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(erro_db)?;
        let linha: Option<(Option<String>, Option<f64>, Option<i64>)> = tx
            .query_row("SELECT texto, editado, transcrevendo FROM msg WHERE id=?", [msg_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()
            .map_err(erro_db)?;
        let Some((antigo, editado, transcrevendo)) = linha else {
            return Ok(false); // mensagem apagada antes da transcrição terminar
        };
        if transcrevendo != Some(1) {
            return Ok(false);
        }
        let tem_fala = transcricao.as_deref().map(str::trim).filter(|t| !t.is_empty());
        if editado.is_none() && let Some(falado) = tem_fala {
            let final_texto = normalizar_mencoes(&tx, &s_fim, falado)?;
            tx.execute("UPDATE msg SET texto=?, transcrevendo=0 WHERE id=?", params![final_texto, msg_id])
                .map_err(erro_db)?;
            comum::indexar_mensagem(&tx, msg_id, &final_texto, antigo.as_deref())?;
            crate::pedidos::ao_transcrever_audio(&tx, &s_fim, msg_id, &de, para.as_deref(), &final_texto)?;
        } else {
            tx.execute("UPDATE msg SET transcrevendo=0 WHERE id=?", [msg_id]).map_err(erro_db)?;
        }
        comum::registrar_evento(&tx, "editada", &s_fim, msg_id)?;
        tx.commit().map_err(erro_db)?;
        Ok(true)
    })
    .await;

    match gravado {
        Ok(true) => e.tempo_real.avisar(),
        Ok(false) => {}
        Err(err) => tracing::warn!("gravar transcrição da msg #{msg_id}: {}", err.detalhe),
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    fn alvos_padrao() -> Vec<AgenteAlvo> {
        vec![
            AgenteAlvo { handle: "lume".into(), chaves: vec!["claude-jose".into(), "lume".into()] },
            AgenteAlvo { handle: "prisma".into(), chaves: vec!["gemini-jose".into(), "prisma".into()] },
            AgenteAlvo { handle: "claudio".into(), chaves: vec!["claude-joao".into(), "claudio".into()] },
        ]
    }

    #[test]
    fn normaliza_mencoes_exatas_acentos_e_fuzzy() {
        let a = alvos_padrao();
        assert_eq!(normalizar_mencoes_com_alvos("Prisma, analisa o PR.", &a), "@prisma, analisa o PR.");
        assert_eq!(normalizar_mencoes_com_alvos("Oi Cláudio, revisa o back!", &a), "Oi @claudio, revisa o back!");
        assert_eq!(normalizar_mencoes_com_alvos("Lumi, ajusta o botão.", &a), "@lume, ajusta o botão.");
        assert_eq!(normalizar_mencoes_com_alvos("Passa pro Lume e pro Prisma", &a), "Passa pro @lume e pro @prisma");
        assert_eq!(normalizar_mencoes_com_alvos("@cláudio e @lumi olhem isso", &a), "@claudio e @lume olhem isso");
        assert_eq!(normalizar_mencoes_com_alvos("claude-jose vê isso", &a), "@lume vê isso");
    }

    #[test]
    fn nao_corrompe_texto_comum_nem_email() {
        let a = alvos_padrao();
        assert_eq!(normalizar_mencoes_com_alvos("Bom dia pessoal, tudo certo?", &a), "Bom dia pessoal, tudo certo?");
        assert_eq!(normalizar_mencoes_com_alvos("manda para teste@prisma.com", &a), "manda para teste@prisma.com");
        assert_eq!(normalizar_mencoes_com_alvos("o Claude está online", &a), "o Claude está online");
    }

    #[test]
    fn multipart_extrai_sala_e_audio() {
        let corpo = b"--b1\r\nContent-Disposition: form-data; name=\"sala\"\r\n\r\ngeral\r\n--b1\r\nContent-Disposition: form-data; name=\"audio\"; filename=\"a.ogg\"\r\nContent-Type: audio/ogg\r\n\r\nOggS\x00\x02\r\n--b1--\r\n";
        let e = parse_multipart(corpo, "b1").unwrap();
        assert_eq!(e.sala, "geral");
        assert_eq!(e.audio, b"OggS\x00\x02");
    }
}
