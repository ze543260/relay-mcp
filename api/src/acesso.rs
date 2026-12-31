//! Quem pode ler e escrever em qual canal, e o que cada token pode fazer (docs/PLANO-FASE0.md, seções 4.3 e 4.4).
//!
//! A regra mora em `decidir` (pura, sem banco) para ser a mesma em toda rota; o resto só busca os fatos no banco.
//! A visibilidade de mensagem privada (`para`) continua por cima disto, nas rotas de mensagem.
//! Tudo aqui é bloqueante (SQLite): chamar dentro de `comum::bloqueante`/`spawn_blocking`.

use std::collections::HashSet;

use axum::http::StatusCode;
use rusqlite::{params, Connection, OptionalExtension};

use crate::auth::Quem;
use crate::comum::erro_db;
use crate::erro::{ErroHttp, Resultado};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Escopo {
    CanalLer,
    CanalEscrever,
    CanalGerir,
    EspacoGerir,
    TarefaLer,
    TarefaEscrever,
    MemoriaLer,
    MemoriaEscrever,
    ArtefatoLer,
    ArtefatoEscrever,
    ArquivoLer,
    ArquivoEscrever,
    FluxoLer,
    FluxoPedir,
    Reuniao,
    Jira,
    Perfil,
    AgenteGerir,
    ExecucaoLer,
}

impl Escopo {
    pub fn nome(self) -> &'static str {
        match self {
            Escopo::CanalLer => "canal:ler",
            Escopo::CanalEscrever => "canal:escrever",
            Escopo::CanalGerir => "canal:gerir",
            Escopo::EspacoGerir => "espaco:gerir",
            Escopo::TarefaLer => "tarefa:ler",
            Escopo::TarefaEscrever => "tarefa:escrever",
            Escopo::MemoriaLer => "memoria:ler",
            Escopo::MemoriaEscrever => "memoria:escrever",
            Escopo::ArtefatoLer => "artefato:ler",
            Escopo::ArtefatoEscrever => "artefato:escrever",
            Escopo::ArquivoLer => "arquivo:ler",
            Escopo::ArquivoEscrever => "arquivo:escrever",
            Escopo::FluxoLer => "fluxo:ler",
            Escopo::FluxoPedir => "fluxo:pedir",
            Escopo::Reuniao => "reuniao",
            Escopo::Jira => "jira",
            Escopo::Perfil => "perfil",
            Escopo::AgenteGerir => "agente:gerir",
            Escopo::ExecucaoLer => "execucao:ler",
        }
    }

    pub fn todos() -> [Escopo; 19] {
        use Escopo::*;
        [
            CanalLer, CanalEscrever, CanalGerir, EspacoGerir, TarefaLer, TarefaEscrever, MemoriaLer, MemoriaEscrever,
            ArtefatoLer, ArtefatoEscrever, ArquivoLer, ArquivoEscrever, FluxoLer, FluxoPedir, Reuniao, Jira, Perfil,
            AgenteGerir, ExecucaoLer,
        ]
    }

    pub fn do_nome(nome: &str) -> Option<Escopo> {
        Escopo::todos().into_iter().find(|e| e.nome() == nome)
    }
}

/// Lista de escopos válida para gravar em `agente.escopos`: só nomes conhecidos ou `*`.
pub fn validar_escopos(lista: &[String]) -> Result<(), String> {
    for e in lista {
        if e != "*" && !Escopo::todos().iter().any(|c| c.nome() == e) {
            return Err(format!("Escopo desconhecido: {e}"));
        }
    }
    Ok(())
}

/// Identidade já resolvida mais as restrições do token.
#[derive(Debug, Clone)]
pub struct Perfil {
    pub nome: Option<String>,
    /// Token mestre ou sessão aberta com ele: passa por tudo (emergência).
    pub mestre: bool,
    /// `None` = sem restrição. Só tokens de agente têm restrição; sessão de navegador nunca.
    escopos: Option<HashSet<String>>,
    /// `None` = todos os espaços de que é membro.
    espacos: Option<HashSet<String>>,
    /// Teto de sigilo do token (agente ou OAuth). `None` = sem teto próprio.
    nivel_max: Option<i64>,
    /// Dono do agente: a habilitação dele no espaço também corta a do agente.
    dono: Option<String>,
}

/// Níveis de sigilo (docs/PLANO-SIGILO.md, seção 4.1): 0 público, 1 interno, 2 restrito, 3 sigiloso.
pub const NIVEL_MAX: i64 = 3;

pub fn nivel_valido(n: i64) -> bool {
    (0..=NIVEL_MAX).contains(&n)
}

/// Habilitação de uma linha de `espaco_membro` (alias `t`), com o padrão do papel quando é NULL.
fn hab_linha(t: &str) -> String {
    format!("COALESCE({t}.habilitacao, CASE {t}.papel WHEN 'convidado' THEN 1 ELSE {NIVEL_MAX} END)")
}

fn lista_json(bruto: Option<String>) -> Option<HashSet<String>> {
    let v: Vec<String> = serde_json::from_str(bruto.as_deref()?).ok()?;
    if v.iter().any(|e| e == "*") {
        return None;
    }
    Some(v.into_iter().collect())
}

impl Perfil {
    pub fn carregar(con: &Connection, quem: &Quem) -> Resultado<Perfil> {
        let Some(nome) = quem.nome.clone().filter(|_| !quem.mestre) else {
            return Ok(Perfil { nome: quem.nome.clone(), mestre: true, escopos: None, espacos: None, nivel_max: None, dono: None });
        };
        let (escopos, espacos, nivel_max, dono): (Option<String>, Option<String>, Option<i64>, Option<String>) = con
            .query_row("SELECT escopos, espacos, nivel_max, dono FROM agente WHERE nome=?", [&nome], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()
            .map_err(erro_db)?
            .unwrap_or((None, None, None, None));
        let dono = dono.filter(|d| !d.is_empty() && *d != nome);
        // O teto do agente vale também na sessão do navegador dele; a pessoa (sem dono) não tem teto próprio.
        let base = |escopos, espacos| Perfil { nome: Some(nome.clone()), mestre: false, escopos, espacos, nivel_max, dono: dono.clone() };
        // JSON quebrado em `escopos` vira "nada": falhar fechado é melhor que liberar tudo.
        let escopos = if quem.via_cookie {
            None
        } else {
            match escopos {
                None => None,
                Some(b) => match serde_json::from_str::<Vec<String>>(&b) {
                    Ok(v) if v.iter().any(|e| e == "*") => None,
                    Ok(v) => Some(v.into_iter().collect()),
                    Err(_) => Some(HashSet::new()),
                },
            }
        };
        let espacos = lista_json(espacos);
        // Token OAuth: só o que a pessoa escolheu no consentimento, e nunca além do que o agente já pode.
        let Some(t) = &quem.oauth else { return Ok(base(escopos, espacos)) };
        let do_token: HashSet<String> = t.escopos.iter().cloned().collect();
        let escopos = Some(match escopos {
            Some(do_agente) => do_agente.intersection(&do_token).cloned().collect(),
            None => do_token,
        });
        let espacos = Some(match espacos {
            Some(do_agente) => do_agente.into_iter().filter(|e| t.espacos.contains(e)).collect(),
            None => t.espacos.iter().cloned().collect(),
        });
        let mut p = base(escopos, espacos);
        p.nivel_max = Some(p.nivel_max.map_or(t.nivel_max, |n| n.min(t.nivel_max)));
        Ok(p)
    }

    /// Teto vindo do token (`NIVEL_MAX` se não houver).
    fn teto(&self) -> i64 {
        self.nivel_max.unwrap_or(NIVEL_MAX).clamp(-1, NIVEL_MAX)
    }

    pub fn dono(&self) -> Option<&str> {
        self.dono.as_deref()
    }

    /// Habilitação efetiva num espaço: a da pessoa, cortada pela do dono (se for agente) e pelo teto do token.
    /// Quem não é membro fica com -1 (não lê nem o público).
    pub fn habilitacao(&self, con: &Connection, espaco: &str) -> Resultado<i64> {
        if self.mestre {
            return Ok(NIVEL_MAX);
        }
        let Some(nome) = self.nome.as_deref() else { return Ok(-1) };
        let de = |quem: &str| -> Resultado<Option<i64>> {
            con.query_row(
                &format!("SELECT {} FROM espaco_membro t WHERE t.espaco=? AND t.nome=?", hab_linha("t")),
                params![espaco, quem],
                |r| r.get(0),
            )
            .optional()
            .map_err(erro_db)
        };
        let mut h = de(nome)?.unwrap_or(-1);
        if let Some(d) = self.dono.as_deref()
            && let Some(hd) = de(d)?
        {
            h = h.min(hd);
        }
        Ok(h.min(self.teto()))
    }

    /// Expressão SQL da habilitação efetiva, para quem tem a linha de `espaco_membro` em `em` e o espaço em `col_espaco`.
    /// Devolve o argumento do `?` (o dono; `''` quando não há).
    fn hab_sql(&self, em: &str, col_espaco: &str) -> (String, String) {
        let teto = self.teto();
        (
            format!(
                "MIN({}, COALESCE((SELECT {} FROM espaco_membro d WHERE d.espaco={col_espaco} AND d.nome=?), {NIVEL_MAX}), {teto})",
                hab_linha(em),
                hab_linha("d")
            ),
            self.dono.clone().unwrap_or_default(),
        )
    }

    pub fn tem(&self, e: Escopo) -> bool {
        self.mestre || self.escopos.as_ref().is_none_or(|s| s.contains(e.nome()))
    }

    /// Token com escopo restrito: as áreas que ainda não têm escopo próprio não o aceitam (seção 4.4).
    pub fn restrito(&self) -> bool {
        !self.mestre && self.escopos.is_some()
    }

    pub fn exigir(&self, e: Escopo) -> Resultado<()> {
        if self.tem(e) {
            Ok(())
        } else {
            Err(ErroHttp::novo(
                StatusCode::FORBIDDEN,
                "escopo_insuficiente",
                format!("Este token não tem o escopo {}.", e.nome()),
            ))
        }
    }

    fn espaco_liberado(&self, espaco: &str) -> bool {
        self.espacos.as_ref().is_none_or(|s| s.contains(espaco))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Acesso {
    Nenhum,
    Ler,
    Escrever,
}

/// Fatos sobre um canal e a relação de alguém com ele.
#[derive(Debug, Clone, Default)]
pub struct Fatos<'a> {
    pub tipo: &'a str,
    pub arquivado: bool,
    /// Papel no espaço do canal (`admin`, `membro`, `convidado`), se for membro.
    pub papel_espaco: Option<&'a str>,
    /// Papel no canal (`dono`, `membro`, `leitor`), se estiver em `canal_membro`.
    pub papel_canal: Option<&'a str>,
}

/// A regra inteira. Mestre não passa por aqui (acessa tudo).
pub fn decidir(f: &Fatos, espaco_liberado: bool) -> Acesso {
    let Some(papel_espaco) = f.papel_espaco.filter(|_| espaco_liberado) else { return Acesso::Nenhum };
    let le = match f.tipo {
        // Privado: só quem está no canal. Admin do espaço não lê (decisão 8.2); só lista e arquiva.
        "privado" => f.papel_canal.is_some(),
        // Público e reunião: membro e admin do espaço leem; convidado só se foi posto no canal.
        _ => papel_espaco != "convidado" || f.papel_canal.is_some(),
    };
    if !le {
        return Acesso::Nenhum;
    }
    if f.arquivado || f.papel_canal == Some("leitor") {
        Acesso::Ler
    } else {
        Acesso::Escrever
    }
}

/// Sala de origem de um canal de reunião. O acesso é o da origem: reunião de canal privado é privada.
fn sala_da_reuniao(con: &Connection, canal: &str) -> Resultado<Option<String>> {
    if !canal.contains(".reuniao-") {
        return Ok(None);
    }
    con.query_row("SELECT sala FROM reuniao WHERE canal=? AND sala!=canal LIMIT 1", [canal], |r| r.get(0)).optional().map_err(erro_db)
}

/// Acesso efetivo, já cortado pelos escopos do token.
pub fn acesso_canal(con: &Connection, p: &Perfil, canal: &str) -> Resultado<Acesso> {
    if let Some(origem) = sala_da_reuniao(con, canal)? {
        return acesso_canal(con, p, &origem);
    }
    let linha: Option<(String, String, bool, i64)> = con
        .query_row("SELECT espaco, tipo, arquivado IS NOT NULL, nivel FROM canal WHERE nome=?", [canal], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()
        .map_err(erro_db)?;
    let Some((espaco, tipo, arquivado, nivel)) = linha else { return Ok(Acesso::Nenhum) };
    if nivel > p.habilitacao(con, &espaco)? {
        return Ok(Acesso::Nenhum);
    }
    let bruto = if p.mestre {
        if arquivado { Acesso::Ler } else { Acesso::Escrever }
    } else {
        let Some(nome) = p.nome.as_deref() else { return Ok(Acesso::Nenhum) };
        let papel_espaco: Option<String> = con
            .query_row("SELECT papel FROM espaco_membro WHERE espaco=? AND nome=?", params![espaco, nome], |r| r.get(0))
            .optional()
            .map_err(erro_db)?;
        let papel_canal: Option<String> = con
            .query_row("SELECT papel FROM canal_membro WHERE canal=? AND nome=?", params![canal, nome], |r| r.get(0))
            .optional()
            .map_err(erro_db)?;
        let f = Fatos {
            tipo: &tipo,
            arquivado,
            papel_espaco: papel_espaco.as_deref(),
            papel_canal: papel_canal.as_deref(),
        };
        decidir(&f, p.espaco_liberado(&espaco))
    };
    Ok(match bruto {
        Acesso::Escrever if p.tem(Escopo::CanalEscrever) && p.tem(Escopo::CanalLer) => Acesso::Escrever,
        Acesso::Escrever | Acesso::Ler if p.tem(Escopo::CanalLer) => Acesso::Ler,
        _ => Acesso::Nenhum,
    })
}

/// 404 quando não pode ler (não revela que o canal privado existe); 403 quando lê mas não pode escrever.
pub fn exigir_canal(con: &Connection, p: &Perfil, canal: &str, escrever: bool) -> Resultado<()> {
    match (acesso_canal(con, p, canal)?, escrever) {
        (Acesso::Nenhum, _) => Err(ErroHttp::novo(StatusCode::NOT_FOUND, "canal_inexistente", "Canal não encontrado.")),
        (Acesso::Ler, true) => Err(ErroHttp::novo(
            StatusCode::FORBIDDEN,
            "somente_leitura",
            "Você só pode ler este canal (arquivado, papel de leitor ou token sem canal:escrever).",
        )),
        _ => Ok(()),
    }
}

// Usada pelas rotas de mensagem (PR 4); por enquanto só nos testes, como referência do filtro SQL.
#[cfg_attr(not(test), allow(dead_code))]
/// Canais que a pessoa lê, opcionalmente de um espaço só. Uma consulta, para listagens e filtros `sala IN (...)`.
pub fn canais_legiveis(con: &Connection, p: &Perfil, espaco: Option<&str>) -> Resultado<Vec<String>> {
    if !p.tem(Escopo::CanalLer) {
        return Ok(Vec::new());
    }
    let mut st = con
        .prepare(
            "SELECT c.nome, c.espaco, c.tipo, c.arquivado IS NOT NULL, em.papel, cm.papel
               FROM canal c
               LEFT JOIN espaco_membro em ON em.espaco = c.espaco AND em.nome = ?1
               LEFT JOIN canal_membro cm ON cm.canal = c.nome AND cm.nome = ?1
              WHERE (?2 IS NULL OR c.espaco = ?2)
              ORDER BY c.nome",
        )
        .map_err(erro_db)?;
    let nome = p.nome.as_deref().unwrap_or("");
    let linhas = st
        .query_map(params![nome, espaco], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, bool>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })
        .map_err(erro_db)?;
    let todos: Vec<_> = linhas.collect::<Result<_, _>>().map_err(erro_db)?;
    drop(st);
    let mut habs = std::collections::HashMap::new();
    let mut saida = Vec::new();
    for (canal, esp, tipo, arquivado, pe, pc) in todos {
        let pode = p.mestre || {
            let f = Fatos { tipo: &tipo, arquivado, papel_espaco: pe.as_deref(), papel_canal: pc.as_deref() };
            decidir(&f, p.espaco_liberado(&esp)) != Acesso::Nenhum
        };
        if !pode {
            continue;
        }
        let nivel: i64 = con.query_row("SELECT nivel FROM canal WHERE nome=?", [&canal], |r| r.get(0)).map_err(erro_db)?;
        let hab = match habs.get(&esp) {
            Some(h) => *h,
            None => {
                let h = p.habilitacao(con, &esp)?;
                habs.insert(esp.clone(), h);
                h
            }
        };
        if nivel <= hab {
            saida.push(canal);
        }
    }
    Ok(saida)
}

/// Espaço a que um nome de sala pertence. Fora do espaço padrão, o nome do canal leva o espaço na frente
/// (`acme.geral`): é o que deixa duas equipes terem `#geral` com `msg.sala` ainda sendo a chave do canal.
pub fn espaco_do_nome(con: &Connection, sala: &str) -> Resultado<String> {
    if let Some((prefixo, _)) = sala.split_once('.') {
        let achado: Option<String> = con
            .query_row("SELECT id FROM espaco WHERE id=?", [prefixo.to_lowercase()], |r| r.get(0))
            .optional()
            .map_err(erro_db)?;
        if let Some(id) = achado {
            return Ok(id);
        }
    }
    Ok(crate::esquema::ESPACO_PADRAO.to_owned())
}

/// Para as rotas que recebem sala: canal existente passa por `exigir_canal`. Sala que ainda não é canal pertence ao
/// espaço do nome dela (`espaco_do_nome`): só membro lê, e o primeiro pedido que escreve a torna canal público de lá.
pub fn conferir_sala(con: &Connection, p: &Perfil, sala: &str, escrever: bool) -> Resultado<()> {
    if let Some(origem) = sala_da_reuniao(con, sala)? {
        return conferir_sala(con, p, &origem, escrever);
    }
    let existe = con
        .query_row("SELECT 1 FROM canal WHERE nome=?", [sala], |_| Ok(()))
        .optional()
        .map_err(erro_db)?
        .is_some();
    if existe {
        return exigir_canal(con, p, sala, escrever);
    }
    p.exigir(if escrever { Escopo::CanalEscrever } else { Escopo::CanalLer })?;
    let espaco = espaco_do_nome(con, sala)?;
    if !matches!(papel_espaco(con, p, &espaco)?.as_deref(), Some("admin" | "membro")) {
        return Err(ErroHttp::novo(StatusCode::NOT_FOUND, "canal_inexistente", "Canal não encontrado."));
    }
    if escrever {
        con.execute(
            "INSERT OR IGNORE INTO canal (nome, espaco, tipo, dono, criado) VALUES (?, ?, 'publico', ?, ?)",
            params![sala, espaco, p.nome.as_deref().unwrap_or("relay"), crate::comum::agora()],
        )
        .map_err(erro_db)?;
    }
    Ok(())
}

/// Condição SQL "a sala em `coluna` é legível", para filtrar listagens numa
/// consulta só. Sala que ainda não é canal (ou mensagem antiga sem sala) só aparece para o espaço padrão. Mestre: sem filtro.
pub fn filtro_legiveis(p: &Perfil, coluna: &str) -> (String, Vec<String>) {
    if p.mestre {
        return ("1".to_owned(), Vec::new());
    }
    let nome = p.nome.clone().unwrap_or_default();
    let espacos = match &p.espacos {
        None => "c.espaco = c.espaco".to_owned(),
        Some(lista) if lista.is_empty() => "0".to_owned(),
        Some(lista) => format!("c.espaco IN ({})", vec!["?"; lista.len()].join(",")),
    };
    let padrao = if p.espaco_liberado(crate::esquema::ESPACO_PADRAO) { "1" } else { "0" };
    let (hab, dono) = p.hab_sql("em", "c.espaco");
    let ilegiveis = format!(
        "SELECT c.nome FROM canal c \
           LEFT JOIN espaco_membro em ON em.espaco=c.espaco AND em.nome=? \
           LEFT JOIN canal_membro cm ON cm.canal=c.nome AND cm.nome=? \
          WHERE em.papel IS NULL OR NOT ({espacos}) \
             OR (c.tipo='privado' AND cm.papel IS NULL) \
             OR (c.tipo!='privado' AND em.papel='convidado' AND cm.papel IS NULL) \
             OR c.nivel > {hab}"
    );
    let sql = format!(
        "(({coluna} IS NULL OR ({coluna} NOT IN ({ilegiveis}) \
               AND {coluna} NOT IN (SELECT r.canal FROM reuniao r WHERE r.canal IS NOT NULL AND r.sala IN ({ilegiveis})))) \
          AND ({coluna} IN (SELECT nome FROM canal) OR ({padrao} AND EXISTS (SELECT 1 FROM espaco_membro \
               WHERE espaco='equipe' AND nome=? AND papel!='convidado'))))"
    );
    let mut args = vec![nome.clone(), nome.clone()];
    if let Some(lista) = &p.espacos {
        let mut l: Vec<String> = lista.iter().cloned().collect();
        l.sort();
        args.extend(l);
    }
    args.push(dono);
    args.extend(args.clone()); // `ilegiveis` aparece duas vezes
    args.push(nome);
    (sql, args)
}

/// Condição SQL "o nível próprio do item em `col_nivel` cabe na habilitação de quem pede no canal `col_sala`". Junta
/// com `filtro_legiveis` (que já cuida do nível do canal). Item sem nível próprio passa. Mestre: sem filtro.
pub fn filtro_nivel_item(p: &Perfil, col_sala: &str, col_nivel: &str) -> (String, Vec<String>) {
    if p.mestre {
        return ("1".to_owned(), Vec::new());
    }
    let (hab, dono) = p.hab_sql("em", "c.espaco");
    let teto = p.teto();
    (
        format!(
            "({col_nivel} IS NULL OR {col_nivel} <= COALESCE((SELECT {hab} FROM canal c \
               LEFT JOIN espaco_membro em ON em.espaco=c.espaco AND em.nome=? WHERE c.nome={col_sala}), {teto}))"
        ),
        vec![dono, p.nome.clone().unwrap_or_default()],
    )
}

/// Habilitação de quem pede na sala (canal ou sala antiga do espaço padrão).
pub fn habilitacao_na_sala(con: &Connection, p: &Perfil, sala: &str) -> Resultado<i64> {
    let origem = sala_da_reuniao(con, sala)?.unwrap_or_else(|| sala.to_owned());
    let espaco: Option<String> =
        con.query_row("SELECT espaco FROM canal WHERE nome=?", [&origem], |r| r.get(0)).optional().map_err(erro_db)?;
    let espaco = match espaco {
        Some(e) => e,
        None => espaco_do_nome(con, &origem)?,
    };
    p.habilitacao(con, &espaco)
}

/// Item com nível próprio acima da habilitação: 404, como canal privado (não revela que existe).
pub fn exigir_nivel(con: &Connection, p: &Perfil, sala: &str, nivel: Option<i64>) -> Resultado<()> {
    match nivel {
        Some(n) if !p.mestre && n > habilitacao_na_sala(con, p, sala)? => {
            Err(ErroHttp::novo(StatusCode::NOT_FOUND, "inexistente", "Não encontrado."))
        }
        _ => Ok(()),
    }
}

/// Nível novo para um item: válido e dentro da habilitação de quem muda (senão a pessoa se tranca fora).
pub fn conferir_nivel_novo(con: &Connection, p: &Perfil, sala: &str, nivel: i64) -> Resultado<()> {
    if !nivel_valido(nivel) {
        return Err(ErroHttp::novo(StatusCode::BAD_REQUEST, "nivel_invalido", "Nível vai de 0 (público) a 3 (sigiloso)."));
    }
    if nivel > habilitacao_na_sala(con, p, sala)? {
        return Err(ErroHttp::novo(StatusCode::FORBIDDEN, "nivel_acima", "Você não pode pôr um nível acima da sua habilitação."));
    }
    Ok(())
}

/// Do espaço padrão? O que é da equipe dona do servidor (Jira, avisos em #geral) não vale para os outros espaços.
pub fn no_padrao(con: &Connection, p: &Perfil) -> Resultado<bool> {
    Ok(p.nome.is_none() || matches!(papel_espaco(con, p, crate::esquema::ESPACO_PADRAO)?.as_deref(), Some("admin" | "membro")))
}

/// Condição SQL "a pessoa em `coluna` divide espaço com quem pede". Admin do servidor vê todos. Quem só aparece na
/// presença (token mestre, de antes dos espaços) é do espaço padrão.
pub fn filtro_pessoas(quem: &Quem, p: &Perfil, coluna: &str) -> (String, Vec<String>) {
    let Some(nome) = quem.nome.clone().filter(|_| !quem.mestre && !quem.admin) else { return ("1".to_owned(), Vec::new()) };
    let padrao = if p.espaco_liberado(crate::esquema::ESPACO_PADRAO) { "1" } else { "0" };
    let sql = format!(
        "({coluna}=? OR EXISTS (SELECT 1 FROM espaco_membro e1 JOIN espaco_membro e2 ON e2.espaco=e1.espaco \
                  WHERE e1.nome=? AND e2.nome={coluna}) \
              OR (NOT EXISTS (SELECT 1 FROM espaco_membro e3 WHERE e3.nome={coluna}) \
                  AND NOT EXISTS (SELECT 1 FROM agente a3 WHERE a3.nome={coluna} AND a3.revogado IS NULL) \
                  AND {padrao} AND EXISTS (SELECT 1 FROM espaco_membro pm \
                       WHERE pm.espaco='equipe' AND pm.nome=? AND pm.papel!='convidado')))"
    );
    (sql, vec![nome.clone(), nome.clone(), nome])
}

/// Se quem pede pode saber que `nome` existe (`filtro_pessoas` para uma pessoa só).
pub fn conhece(con: &Connection, quem: &Quem, p: &Perfil, nome: &str) -> Resultado<bool> {
    let (filtro, args) = filtro_pessoas(quem, p, "x.nome");
    let args = std::iter::once(nome.to_owned()).chain(args);
    con.query_row(&format!("SELECT 1 FROM (SELECT ? AS nome) x WHERE {filtro}"), rusqlite::params_from_iter(args), |_| Ok(()))
        .optional()
        .map(|o| o.is_some())
        .map_err(erro_db)
}

/// Agente novo (ou reativado) que não está em espaço nenhum entra no padrão. Quem já está em algum não muda.
pub fn entrar_no_padrao(con: &Connection, nome: &str) -> Resultado<()> {
    con.execute(
        "INSERT INTO espaco_membro (espaco, nome, papel, entrou)
           SELECT ?, a.nome, CASE WHEN a.admin=1 THEN 'admin' ELSE 'membro' END, ? FROM agente a
            WHERE a.nome=? AND NOT EXISTS (SELECT 1 FROM espaco_membro m WHERE m.nome=a.nome)",
        params![crate::esquema::ESPACO_PADRAO, crate::comum::agora(), nome],
    )
    .map(|_| ())
    .map_err(erro_db)
}

/// Papel de qualquer pessoa num espaço (sem olhar escopo de token): para validar quem entra num canal.
pub fn papel_espaco_de(con: &Connection, espaco: &str, nome: &str) -> Resultado<Option<String>> {
    con.query_row("SELECT papel FROM espaco_membro WHERE espaco=? AND nome=?", params![espaco, nome], |r| r.get(0))
        .optional()
        .map_err(erro_db)
}

/// Papel no espaço (para gerir membros, arquivar canal privado etc.).
pub fn papel_espaco(con: &Connection, p: &Perfil, espaco: &str) -> Resultado<Option<String>> {
    if p.mestre {
        return Ok(Some("admin".to_owned()));
    }
    let Some(nome) = p.nome.as_deref().filter(|_| p.espaco_liberado(espaco)) else { return Ok(None) };
    con.query_row("SELECT papel FROM espaco_membro WHERE espaco=? AND nome=?", params![espaco, nome], |r| r.get(0))
        .optional()
        .map_err(erro_db)
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::esquema::testes::migrado;

    fn quem(nome: &str) -> Quem {
        Quem { nome: Some(nome.into()), admin: false, via_cookie: false, mestre: false, oauth: None }
    }

    fn perfil(con: &Connection, nome: &str) -> Perfil {
        Perfil::carregar(con, &quem(nome)).unwrap()
    }

    fn f<'a>(tipo: &'a str, pe: Option<&'a str>, pc: Option<&'a str>) -> Fatos<'a> {
        Fatos { tipo, arquivado: false, papel_espaco: pe, papel_canal: pc }
    }

    #[test]
    fn regra_publico() {
        assert_eq!(decidir(&f("publico", Some("membro"), None), true), Acesso::Escrever);
        assert_eq!(decidir(&f("publico", Some("admin"), None), true), Acesso::Escrever);
        assert_eq!(decidir(&f("publico", None, None), true), Acesso::Nenhum);
        assert_eq!(decidir(&f("publico", Some("convidado"), None), true), Acesso::Nenhum);
        assert_eq!(decidir(&f("publico", Some("convidado"), Some("membro")), true), Acesso::Escrever);
        assert_eq!(decidir(&f("reuniao", Some("membro"), None), true), Acesso::Escrever);
    }

    #[test]
    fn regra_privado_admin_nao_le() {
        assert_eq!(decidir(&f("privado", Some("admin"), None), true), Acesso::Nenhum);
        assert_eq!(decidir(&f("privado", Some("membro"), Some("membro")), true), Acesso::Escrever);
        assert_eq!(decidir(&f("privado", Some("membro"), Some("leitor")), true), Acesso::Ler);
        // Saiu do espaço: perde o canal mesmo estando em canal_membro.
        assert_eq!(decidir(&f("privado", None, Some("dono")), true), Acesso::Nenhum);
    }

    #[test]
    fn regra_arquivado_e_espaco_fora_do_token() {
        let mut a = f("publico", Some("membro"), None);
        a.arquivado = true;
        assert_eq!(decidir(&a, true), Acesso::Ler);
        assert_eq!(decidir(&f("publico", Some("membro"), None), false), Acesso::Nenhum);
    }

    #[test]
    fn no_banco_privado_some_para_quem_nao_e_membro() {
        let con = migrado();
        con.execute_batch(
            "UPDATE canal SET tipo='privado' WHERE nome='front';
             INSERT INTO canal_membro (canal, nome, papel, entrou) VALUES ('front', 'joao', 'dono', 1);",
        )
        .unwrap();
        let jose = perfil(&con, "jose"); // admin do espaço
        let joao = perfil(&con, "joao");
        assert_eq!(acesso_canal(&con, &jose, "front").unwrap(), Acesso::Nenhum);
        assert_eq!(acesso_canal(&con, &joao, "front").unwrap(), Acesso::Escrever);
        assert!(!canais_legiveis(&con, &jose, None).unwrap().contains(&"front".to_owned()));
        assert!(canais_legiveis(&con, &joao, None).unwrap().contains(&"front".to_owned()));
        let e = exigir_canal(&con, &jose, "front", false).unwrap_err();
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        assert_eq!(acesso_canal(&con, &jose, "nao-existe").unwrap(), Acesso::Nenhum);
    }

    #[test]
    fn mestre_le_tudo_inclusive_privado() {
        let con = migrado();
        con.execute("UPDATE canal SET tipo='privado' WHERE nome='front'", []).unwrap();
        let m = Perfil::carregar(&con, &Quem { nome: None, admin: true, via_cookie: false, mestre: true, oauth: None }).unwrap();
        assert_eq!(acesso_canal(&con, &m, "front").unwrap(), Acesso::Escrever);
        assert_eq!(canais_legiveis(&con, &m, None).unwrap().len(), 4);
    }

    #[test]
    fn escopos_cortam_o_acesso() {
        let con = migrado();
        con.execute("UPDATE agente SET escopos='[\"canal:ler\"]' WHERE nome='claude-jose'", []).unwrap();
        let p = perfil(&con, "claude-jose");
        assert!(p.restrito());
        assert_eq!(acesso_canal(&con, &p, "geral").unwrap(), Acesso::Ler);
        assert_eq!(exigir_canal(&con, &p, "geral", true).unwrap_err().codigo, "somente_leitura");
        assert_eq!(p.exigir(Escopo::CanalGerir).unwrap_err().codigo, "escopo_insuficiente");

        con.execute("UPDATE agente SET escopos='[]' WHERE nome='claude-jose'", []).unwrap();
        let nada = perfil(&con, "claude-jose");
        assert_eq!(acesso_canal(&con, &nada, "geral").unwrap(), Acesso::Nenhum);
        assert!(canais_legiveis(&con, &nada, None).unwrap().is_empty());
    }

    #[test]
    fn escopo_estrela_ou_nulo_e_sem_restricao_e_json_quebrado_fecha() {
        let con = migrado();
        assert!(!perfil(&con, "joao").restrito());
        con.execute("UPDATE agente SET escopos='[\"*\"]' WHERE nome='joao'", []).unwrap();
        assert!(!perfil(&con, "joao").restrito());
        con.execute("UPDATE agente SET escopos='lixo' WHERE nome='joao'", []).unwrap();
        let p = perfil(&con, "joao");
        assert!(p.restrito());
        assert!(!p.tem(Escopo::CanalLer));
    }

    #[test]
    fn sessao_de_navegador_ignora_escopos_do_agente() {
        let con = migrado();
        con.execute("UPDATE agente SET escopos='[]' WHERE nome='joao'", []).unwrap();
        let p = Perfil::carregar(&con, &Quem { nome: Some("joao".into()), admin: false, via_cookie: true, mestre: false, oauth: None })
            .unwrap();
        assert!(!p.restrito());
        assert_eq!(acesso_canal(&con, &p, "geral").unwrap(), Acesso::Escrever);
    }

    #[test]
    fn token_limitado_a_outro_espaco_nao_ve_o_padrao() {
        let con = migrado();
        con.execute("UPDATE agente SET espacos='[\"jose\"]' WHERE nome='joao'", []).unwrap();
        let p = perfil(&con, "joao");
        assert_eq!(acesso_canal(&con, &p, "geral").unwrap(), Acesso::Nenhum);
        assert_eq!(papel_espaco(&con, &p, "equipe").unwrap(), None);
    }

    fn legiveis_por_filtro(con: &Connection, p: &Perfil) -> Vec<String> {
        let (f, args) = filtro_legiveis(p, "nome");
        let mut st = con.prepare(&format!("SELECT nome FROM canal WHERE {f} ORDER BY nome")).unwrap();
        st.query_map(rusqlite::params_from_iter(args), |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
    }

    #[test]
    fn filtro_sql_bate_com_a_regra() {
        let con = migrado();
        con.execute_batch(
            "UPDATE canal SET tipo='privado' WHERE nome='front';
             INSERT INTO canal_membro (canal, nome, papel, entrou) VALUES ('front', 'joao', 'dono', 1);
             INSERT INTO espaco (id, nome, dono, criado) VALUES ('outro', 'Outro', 'jose', 1);
             INSERT INTO canal (nome, espaco, tipo, dono, criado) VALUES ('fora', 'outro', 'publico', 'jose', 1);",
        )
        .unwrap();
        for nome in ["jose", "joao", "claude-jose"] {
            let p = perfil(&con, nome);
            assert_eq!(legiveis_por_filtro(&con, &p), canais_legiveis(&con, &p, None).unwrap(), "{nome}");
        }
        con.execute("UPDATE agente SET espacos='[\"outro\"]' WHERE nome='joao'", []).unwrap();
        let p = perfil(&con, "joao");
        assert_eq!(legiveis_por_filtro(&con, &p), canais_legiveis(&con, &p, None).unwrap());
        assert!(legiveis_por_filtro(&con, &p).is_empty());
    }

    #[test]
    fn conferir_sala_cria_canal_so_ao_escrever() {
        let con = migrado();
        let p = perfil(&con, "joao");
        conferir_sala(&con, &p, "nova", false).unwrap();
        let n: i64 = con.query_row("SELECT COUNT(*) FROM canal WHERE nome='nova'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        conferir_sala(&con, &p, "nova", true).unwrap();
        let tipo: String = con.query_row("SELECT tipo FROM canal WHERE nome='nova'", [], |r| r.get(0)).unwrap();
        assert_eq!(tipo, "publico");
    }

    #[test]
    fn valida_nomes_de_escopo() {
        assert!(validar_escopos(&["canal:ler".into(), "*".into()]).is_ok());
        assert!(validar_escopos(&["canal:tudo".into()]).is_err());
    }
}
