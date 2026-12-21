//! Esquema que o Rust passa a ser dono (docs/PLANO-FASE0.md, seção 3).
//!
//! A lista `MIGRACOES` do relay_server.py fica congelada e continua controlando `PRAGMA user_version`. As migrações
//! daqui ficam em `migracao_rust` e nunca mexem em `user_version`, então o Python não pula nem reaplica nada.
//! Regra: o esquema só cresce (nada de renomear ou apagar coluna que o Python ainda lê).

use rusqlite::{params, Connection, OptionalExtension};

use crate::auth;

/// Espaço que recebe todas as salas que já existiam.
pub const ESPACO_PADRAO: &str = "equipe";

/// Tabelas do Python que têm coluna `sala`: cada valor distinto vira canal (se a tabela existir).
const TABELAS_COM_SALA: &[&str] =
    &["msg", "tarefa", "sprint", "reuniao", "artefato", "fato", "alias", "etiqueta", "fluxo", "fluxo_pedido"];

/// Espaço pelo nome da sala, como em `acesso::espaco_do_nome` (`?1` = o padrão).
const ESPACO_DA_SALA: &str = "COALESCE((SELECT id FROM espaco WHERE id=lower(substr(sala, 1, instr(sala, '.') - 1))), ?1)";

struct Migracao {
    id: i64,
    nome: &'static str,
    sql: &'static str,
}

const MIGRACOES: &[Migracao] = &[
    Migracao {
        id: 1,
        nome: "espacos e canais",
        sql: "CREATE TABLE IF NOT EXISTS espaco (
                id TEXT PRIMARY KEY, nome TEXT NOT NULL, dono TEXT NOT NULL, criado REAL NOT NULL);
              CREATE TABLE IF NOT EXISTS espaco_membro (
                espaco TEXT NOT NULL REFERENCES espaco(id), nome TEXT NOT NULL,
                papel TEXT NOT NULL CHECK (papel IN ('admin','membro','convidado')),
                entrou REAL NOT NULL, PRIMARY KEY (espaco, nome));
              CREATE INDEX IF NOT EXISTS espaco_membro_nome ON espaco_membro(nome);
              CREATE TABLE IF NOT EXISTS canal (
                nome TEXT PRIMARY KEY, espaco TEXT NOT NULL REFERENCES espaco(id),
                tipo TEXT NOT NULL CHECK (tipo IN ('publico','privado','reuniao')),
                topico TEXT, dono TEXT NOT NULL, arquivado REAL, criado REAL NOT NULL);
              CREATE INDEX IF NOT EXISTS canal_espaco ON canal(espaco);
              CREATE TABLE IF NOT EXISTS canal_membro (
                canal TEXT NOT NULL REFERENCES canal(nome), nome TEXT NOT NULL,
                papel TEXT NOT NULL CHECK (papel IN ('dono','membro','leitor')),
                entrou REAL NOT NULL, PRIMARY KEY (canal, nome));
              CREATE INDEX IF NOT EXISTS canal_membro_nome ON canal_membro(nome);",
    },
    Migracao {
        id: 2,
        nome: "escopos de token",
        // NULL = sem restrição (comportamento de antes).
        sql: "ALTER TABLE agente ADD COLUMN escopos TEXT;
              ALTER TABLE agente ADD COLUMN espacos TEXT;",
    },
    Migracao { id: 3, nome: "credencial de quem escreveu", sql: "ALTER TABLE msg ADD COLUMN via TEXT;" },
    Migracao {
        id: 4,
        nome: "agentes criados pelo Python antes da trava",
        // Uma vez só: entre o PR 1 e o PR 2 (relay_server.py), agente criado pelo Python não entrava em espaço.
        sql: "INSERT INTO espaco_membro (espaco, nome, papel, entrou)
                SELECT 'equipe', a.nome, CASE WHEN a.admin=1 THEN 'admin' ELSE 'membro' END, CAST(strftime('%s','now') AS REAL)
                  FROM agente a
                 WHERE a.revogado IS NULL AND EXISTS (SELECT 1 FROM espaco WHERE id='equipe')
                   AND NOT EXISTS (SELECT 1 FROM espaco_membro m WHERE m.nome = a.nome);",
    },
];

/// Aplica as migrações pendentes e sincroniza espaço/canais/membros com o que o Python criou desde a última vez.
pub fn migrar(db: &std::path::Path) -> Result<(), rusqlite::Error> {
    let mut con = auth::abrir(db)?;
    aplicar(&mut con)?;
    sincronizar(&con, crate::comum::agora())
}

fn aplicar(con: &mut Connection) -> Result<(), rusqlite::Error> {
    con.execute_batch(
        "CREATE TABLE IF NOT EXISTS migracao_rust (id INTEGER PRIMARY KEY, nome TEXT NOT NULL, quando REAL NOT NULL);",
    )?;
    for m in MIGRACOES {
        let feita: Option<i64> =
            con.query_row("SELECT id FROM migracao_rust WHERE id=?", [m.id], |r| r.get(0)).optional()?;
        if feita.is_some() {
            continue;
        }
        let tx = con.transaction()?;
        for comando in m.sql.split(';').map(str::trim).filter(|c| !c.is_empty()) {
            match tx.execute_batch(comando) {
                Ok(()) => {}
                // Igual ao Python: coluna que já existe não é erro (banco que alguém mexeu à mão).
                Err(e) if e.to_string().contains("duplicate column") => {}
                Err(e) => return Err(e),
            }
        }
        if m.id == 1 {
            povoar_membros(&tx, crate::comum::agora())?;
        }
        tx.execute(
            "INSERT INTO migracao_rust (id, nome, quando) VALUES (?, ?, ?)",
            params![m.id, m.nome, crate::comum::agora()],
        )?;
        tx.commit()?;
        tracing::info!("migração rust {} ({}) aplicada", m.id, m.nome);
    }
    Ok(())
}

fn tabela_existe(con: &Connection, nome: &str) -> Result<bool, rusqlite::Error> {
    con.query_row("SELECT 1 FROM sqlite_master WHERE type='table' AND name=?", [nome], |_| Ok(()))
        .optional()
        .map(|o| o.is_some())
}

fn coluna_existe(con: &Connection, tabela: &str, coluna: &str) -> Result<bool, rusqlite::Error> {
    // `tabela` vem da lista fixa acima, nunca do pedido.
    let mut st = con.prepare(&format!("SELECT name FROM pragma_table_info('{tabela}')"))?;
    let nomes = st.query_map([], |r| r.get::<_, String>(0))?.collect::<Result<Vec<_>, _>>()?;
    Ok(nomes.iter().any(|n| n == coluna))
}

fn dono_padrao(con: &Connection) -> Result<String, rusqlite::Error> {
    Ok(con
        .query_row(
            "SELECT nome FROM agente WHERE tipo='humano' AND admin=1 AND revogado IS NULL ORDER BY criado LIMIT 1",
            [],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_else(|| "relay".to_owned()))
}

fn criar_espaco_padrao(con: &Connection, dono: &str, agora: f64) -> Result<(), rusqlite::Error> {
    con.execute(
        "INSERT OR IGNORE INTO espaco (id, nome, dono, criado) VALUES (?, 'Equipe', ?, ?)",
        params![ESPACO_PADRAO, dono, agora],
    )
    .map(|_| ())
}

/// Só uma vez (junto da migração 1): todo agente ativo entra no espaço padrão. Depois disso, quem entra é posto
/// por quem cria o agente (convite no Rust; o Python a partir do PR 2), e quem foi tirado de um espaço não volta.
fn povoar_membros(con: &Connection, agora: f64) -> Result<(), rusqlite::Error> {
    criar_espaco_padrao(con, &dono_padrao(con)?, agora)?;
    con.execute(
        "INSERT OR IGNORE INTO espaco_membro (espaco, nome, papel, entrou)
           SELECT ?1, nome, CASE WHEN admin=1 THEN 'admin' ELSE 'membro' END, ?2 FROM agente WHERE revogado IS NULL",
        params![ESPACO_PADRAO, agora],
    )
    .map(|_| ())
}

/// Idempotente, roda em toda subida: sala que o Python criou desde a última vez vira canal público do espaço padrão.
/// Canal nunca é apagado (só arquivado), então reinserir com OR IGNORE não desfaz nada.
fn sincronizar(con: &Connection, agora: f64) -> Result<(), rusqlite::Error> {
    let tx = con.unchecked_transaction()?;
    let dono = dono_padrao(&tx)?;
    criar_espaco_padrao(&tx, &dono, agora)?;

    // Canais de reunião primeiro, para não virarem 'publico' pelo INSERT OR IGNORE das salas.
    if tabela_existe(&tx, "reuniao")? && coluna_existe(&tx, "reuniao", "canal")? {
        tx.execute(
            "INSERT OR IGNORE INTO canal (nome, espaco, tipo, dono, criado)
               SELECT canal, COALESCE((SELECT id FROM espaco WHERE id=lower(substr(sala, 1, instr(sala, '.') - 1))), ?1), 'reuniao', COALESCE(MIN(criado_por), ?2), ?3
                 FROM reuniao WHERE canal IS NOT NULL AND canal != '' GROUP BY canal",
            params![ESPACO_PADRAO, dono, agora],
        )
        .or_else(|e| {
            // Versões antigas de `reuniao` sem `criado_por`.
            if e.to_string().contains("no such column") {
                tx.execute(
                    "INSERT OR IGNORE INTO canal (nome, espaco, tipo, dono, criado)
                       SELECT DISTINCT canal, COALESCE((SELECT id FROM espaco WHERE id=lower(substr(sala, 1, instr(sala, '.') - 1))), ?1), 'reuniao', ?2, ?3 FROM reuniao WHERE canal IS NOT NULL AND canal != ''",
                    params![ESPACO_PADRAO, dono, agora],
                )
            } else {
                Err(e)
            }
        })?;
    }
    for tabela in TABELAS_COM_SALA {
        if !tabela_existe(&tx, tabela)? || !coluna_existe(&tx, tabela, "sala")? {
            continue;
        }
        tx.execute(
            &format!(
                "INSERT OR IGNORE INTO canal (nome, espaco, tipo, dono, criado)
                   SELECT DISTINCT sala, {ESPACO_DA_SALA}, 'publico', ?2, ?3 FROM {tabela} WHERE sala IS NOT NULL AND sala != ''"
            ),
            params![ESPACO_PADRAO, dono, agora],
        )?;
    }
    tx.commit()
}

/// Quem entra por convite vira membro do espaço do convite (sem espaço no convite: o padrão).
pub fn entrar_no_espaco(con: &Connection, espaco: &str, nome: &str, papel: &str, agora: f64) -> Result<(), rusqlite::Error> {
    con.execute(
        "INSERT OR IGNORE INTO espaco_membro (espaco, nome, papel, entrou) VALUES (?, ?, ?, ?)",
        params![espaco, nome, papel, agora],
    )
    .map(|_| ())
}

#[cfg(test)]
pub mod testes {
    use super::*;

    /// Banco mínimo com as tabelas do Python que o backfill e o acesso leem.
    pub fn banco_python() -> Connection {
        let con = Connection::open_in_memory().unwrap();
        con.execute_batch(
            "CREATE TABLE agente (nome TEXT PRIMARY KEY, tipo TEXT NOT NULL DEFAULT 'ia', token_hash TEXT UNIQUE,
               criado REAL NOT NULL, revogado REAL, dono TEXT, admin INTEGER NOT NULL DEFAULT 0);
             CREATE TABLE msg (id INTEGER PRIMARY KEY, sala TEXT, de TEXT, para TEXT, texto TEXT, criado REAL);
             CREATE TABLE tarefa (id INTEGER PRIMARY KEY, sala TEXT NOT NULL, titulo TEXT NOT NULL);
             CREATE TABLE reuniao (id INTEGER PRIMARY KEY, sala TEXT NOT NULL, titulo TEXT NOT NULL, canal TEXT,
               criado_por TEXT);
             INSERT INTO agente (nome, tipo, criado, admin) VALUES ('jose', 'humano', 1, 1), ('joao', 'humano', 2, 0),
               ('claude-jose', 'ia', 3, 0);
             INSERT INTO agente (nome, tipo, criado, revogado) VALUES ('velho', 'ia', 4, 5);
             INSERT INTO msg (sala, de, texto, criado) VALUES ('geral', 'jose', 'oi', 1), ('front', 'joao', 'x', 2),
               (NULL, 'x', 'sem sala', 3), ('reuniao-1', 'jose', 'ata', 4);
             INSERT INTO tarefa (sala, titulo) VALUES ('back', 't');
             INSERT INTO reuniao (sala, titulo, canal, criado_por) VALUES ('geral', 'daily', 'reuniao-1', 'joao');",
        )
        .unwrap();
        con
    }

    pub fn migrado() -> Connection {
        let mut con = banco_python();
        aplicar(&mut con).unwrap();
        sincronizar(&con, 10.0).unwrap();
        con
    }

    fn canais(con: &Connection) -> Vec<(String, String)> {
        let mut st = con.prepare("SELECT nome, tipo FROM canal ORDER BY nome").unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap()
    }

    #[test]
    fn backfill_cria_canais_de_todas_as_salas() {
        let con = migrado();
        let c = canais(&con);
        assert_eq!(
            c,
            vec![
                ("back".into(), "publico".into()),
                ("front".into(), "publico".into()),
                ("geral".into(), "publico".into()),
                ("reuniao-1".into(), "reuniao".into()),
            ]
        );
        let dono: String = con.query_row("SELECT dono FROM espaco WHERE id='equipe'", [], |r| r.get(0)).unwrap();
        assert_eq!(dono, "jose");
    }

    #[test]
    fn backfill_poe_agentes_ativos_no_espaco_com_papel() {
        let con = migrado();
        let mut st = con.prepare("SELECT nome, papel FROM espaco_membro ORDER BY nome").unwrap();
        let m: Vec<(String, String)> =
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap();
        assert_eq!(
            m,
            vec![
                ("claude-jose".into(), "membro".into()),
                ("joao".into(), "membro".into()),
                ("jose".into(), "admin".into()),
            ]
        );
    }

    #[test]
    fn migrar_de_novo_nao_muda_nada_e_nao_devolve_quem_saiu() {
        let mut con = migrado();
        con.execute("DELETE FROM espaco_membro WHERE nome='joao'", []).unwrap();
        con.execute("UPDATE canal SET tipo='privado' WHERE nome='front'", []).unwrap();
        aplicar(&mut con).unwrap();
        sincronizar(&con, 20.0).unwrap();
        let n: i64 = con.query_row("SELECT COUNT(*) FROM migracao_rust", [], |r| r.get(0)).unwrap();
        assert_eq!(n, MIGRACOES.len() as i64);
        let joao: i64 = con.query_row("SELECT COUNT(*) FROM espaco_membro WHERE nome='joao'", [], |r| r.get(0)).unwrap();
        assert_eq!(joao, 0);
        let tipo: String = con.query_row("SELECT tipo FROM canal WHERE nome='front'", [], |r| r.get(0)).unwrap();
        assert_eq!(tipo, "privado");
    }

    #[test]
    fn migracao_4_poe_orfaos_uma_vez() {
        let mut con = banco_python();
        // Simula o banco do PR 1: só as migrações 1–3 aplicadas, depois o Python cria um agente.
        con.execute_batch("CREATE TABLE migracao_rust (id INTEGER PRIMARY KEY, nome TEXT NOT NULL, quando REAL NOT NULL);")
            .unwrap();
        for m in &MIGRACOES[..3] {
            let tx = con.transaction().unwrap();
            for c in m.sql.split(';').map(str::trim).filter(|c| !c.is_empty()) {
                tx.execute_batch(c).unwrap();
            }
            if m.id == 1 {
                povoar_membros(&tx, 1.0).unwrap();
            }
            tx.execute("INSERT INTO migracao_rust VALUES (?, ?, 1)", params![m.id, m.nome]).unwrap();
            tx.commit().unwrap();
        }
        con.execute("INSERT INTO agente (nome, tipo, criado) VALUES ('orfao', 'ia', 9)", []).unwrap();
        aplicar(&mut con).unwrap();
        let n: i64 = con.query_row("SELECT COUNT(*) FROM espaco_membro WHERE nome='orfao'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn convidado_novo_entra_no_padrao() {
        let con = migrado();
        con.execute("INSERT INTO agente (nome, tipo, criado) VALUES ('ana', 'humano', 9)", []).unwrap();
        entrar_no_espaco(&con, ESPACO_PADRAO, "ana", "membro", 9.0).unwrap();
        let papel: String =
            con.query_row("SELECT papel FROM espaco_membro WHERE nome='ana'", [], |r| r.get(0)).unwrap();
        assert_eq!(papel, "membro");
    }

    #[test]
    fn sala_nova_do_python_vira_canal_na_proxima_subida() {
        let con = migrado();
        con.execute("INSERT INTO msg (sala, de, texto, criado) VALUES ('nova', 'joao', 'x', 9)", []).unwrap();
        sincronizar(&con, 40.0).unwrap();
        assert!(canais(&con).iter().any(|(n, t)| n == "nova" && t == "publico"));
    }

    #[test]
    fn colunas_novas_existem_e_user_version_fica_intacto() {
        let mut con = banco_python();
        con.execute_batch("PRAGMA user_version=25").unwrap();
        aplicar(&mut con).unwrap();
        assert!(coluna_existe(&con, "agente", "escopos").unwrap());
        assert!(coluna_existe(&con, "agente", "espacos").unwrap());
        assert!(coluna_existe(&con, "msg", "via").unwrap());
        let v: i64 = con.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v, 25);
    }
}
