//! Esquema do banco. Um banco novo (ou antigo) passa por `esquema_base` (as migrações 1–23, congeladas), pelas tabelas
//! de conta (`contas::migrar`) e pelas migrações daqui, registradas em `migracao_rust`.
//!
//! Regra: o esquema só cresce. Nada de renomear ou apagar coluna: o deploy volta a versão anterior se a nova não sobe,
//! e ela precisa ler o mesmo banco.

use std::path::Path;
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};

use crate::{contas, esquema_base};

/// Espaço que recebe todas as salas que já existiam.
pub const ESPACO_PADRAO: &str = "equipe";

/// Tabelas com coluna `sala`: cada valor distinto vira canal.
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
        nome: "agentes criados antes de existir espaço",
        // Uma vez só: por um tempo, criar agente não o punha em espaço nenhum.
        sql: "INSERT INTO espaco_membro (espaco, nome, papel, entrou)
                SELECT 'equipe', a.nome, CASE WHEN a.admin=1 THEN 'admin' ELSE 'membro' END, CAST(strftime('%s','now') AS REAL)
                  FROM agente a
                 WHERE a.revogado IS NULL AND EXISTS (SELECT 1 FROM espaco WHERE id='equipe')
                   AND NOT EXISTS (SELECT 1 FROM espaco_membro m WHERE m.nome = a.nome);",
    },
    Migracao {
        id: 5,
        nome: "niveis de sigilo",
        // docs/PLANO-SIGILO.md, seção 4. Os padrões mantêm o acesso de antes: canal 1, habilitação NULL (= 3 para membro
        // e admin, 1 para convidado), item NULL (= herda do canal).
        sql: "ALTER TABLE canal ADD COLUMN nivel INTEGER NOT NULL DEFAULT 1;
              ALTER TABLE espaco_membro ADD COLUMN habilitacao INTEGER;
              ALTER TABLE agente ADD COLUMN nivel_max INTEGER;
              ALTER TABLE tarefa ADD COLUMN nivel INTEGER;
              ALTER TABLE fato ADD COLUMN nivel INTEGER;
              ALTER TABLE artefato ADD COLUMN nivel INTEGER;",
    },
    Migracao {
        id: 6,
        nome: "execucoes de agente",
        // docs/PLANO-SIGILO.md, seção 5. Os passos vêm de gatilhos temporários (execucoes.rs), criados só na conexão de
        // um pedido de agente: nenhuma outra conexão (nem o sqlite3 na mão) depende deles.
        sql: "CREATE TABLE IF NOT EXISTS execucao (
                id TEXT PRIMARY KEY, agente TEXT NOT NULL, dono TEXT, origem TEXT NOT NULL,
                inicio REAL NOT NULL, fim REAL NOT NULL, desfeita REAL, desfeita_por TEXT);
              CREATE INDEX IF NOT EXISTS execucao_agente ON execucao(agente, fim);
              CREATE TABLE IF NOT EXISTS execucao_passo (
                id INTEGER PRIMARY KEY, execucao_id TEXT NOT NULL REFERENCES execucao(id),
                area TEXT NOT NULL, alvo INTEGER, sala TEXT, operacao TEXT NOT NULL,
                antes TEXT, depois TEXT, quando REAL NOT NULL, desfeito REAL);
              CREATE INDEX IF NOT EXISTS execucao_passo_exec ON execucao_passo(execucao_id, id);",
    },
    Migracao {
        id: 7,
        nome: "oauth para clientes mcp",
        // docs/PLANO-SIGILO.md, seção 6. Clientes públicos (PKCE, sem segredo); códigos e tokens só como sha256. Cada
        // autorização vira um agente com dono (`agente`), e o token corta o que esse agente pode: escopos, espaços e nível.
        sql: "CREATE TABLE IF NOT EXISTS oauth_cliente (
                id TEXT PRIMARY KEY, nome TEXT NOT NULL, redirecionamentos TEXT NOT NULL, criado REAL NOT NULL, ip TEXT);
              CREATE TABLE IF NOT EXISTS oauth_codigo (
                hash TEXT PRIMARY KEY, cliente TEXT NOT NULL, pessoa TEXT NOT NULL, agente TEXT NOT NULL,
                redirecionamento TEXT NOT NULL, desafio TEXT NOT NULL, escopos TEXT NOT NULL, espacos TEXT NOT NULL,
                nivel_max INTEGER NOT NULL, expira REAL NOT NULL);
              CREATE TABLE IF NOT EXISTS oauth_token (
                hash TEXT PRIMARY KEY, tipo TEXT NOT NULL, familia TEXT NOT NULL, cliente TEXT NOT NULL,
                agente TEXT NOT NULL, escopos TEXT NOT NULL, espacos TEXT NOT NULL, nivel_max INTEGER NOT NULL,
                criado REAL NOT NULL, expira REAL NOT NULL, usado REAL, revogado REAL);
              CREATE INDEX IF NOT EXISTS oauth_token_familia ON oauth_token(familia);
              CREATE INDEX IF NOT EXISTS oauth_token_agente ON oauth_token(agente);",
    },
    Migracao {
        id: 8,
        nome: "agente criado pelo oauth",
        // O OAuth só reaproveita agente que ele mesmo criou: um app chamado "Claude" não pode virar o `claude-jose` que a
        // pessoa já usa com token próprio. Os criados antes desta migração (sem token próprio, com tokens OAuth) entram.
        sql: "ALTER TABLE agente ADD COLUMN via_oauth INTEGER;
              UPDATE agente SET via_oauth=1 WHERE token_hash IS NULL AND tipo='ia'
                AND nome IN (SELECT agente FROM oauth_token);",
    },
    Migracao {
        id: 9,
        nome: "pedidos a agente de outra pessoa",
        // pedidos.rs: trabalho dado a agente alheio espera o dono aprovar; negado, vai para o Claude de quem pediu.
        sql: "CREATE TABLE IF NOT EXISTS pedido (
                id INTEGER PRIMARY KEY, tipo TEXT NOT NULL, sala TEXT NOT NULL, agente TEXT NOT NULL, dono TEXT NOT NULL,
                de TEXT NOT NULL, msg_id INTEGER, tarefa_id INTEGER, resumo TEXT NOT NULL, estado TEXT NOT NULL,
                criado REAL NOT NULL, decidido REAL, decidido_por TEXT, repassado_a TEXT);
              CREATE INDEX IF NOT EXISTS pedido_dono ON pedido(dono, estado);
              CREATE INDEX IF NOT EXISTS pedido_agente ON pedido(agente, msg_id);",
    },
    Migracao {
        id: 10,
        nome: "agente acompanhando chamada",
        // acompanhar.rs: quem acompanha cada chamada e as falas transcritas ao vivo (apagadas quando a chamada acaba).
        sql: "CREATE TABLE IF NOT EXISTS chamada_acompanha (
                sala TEXT NOT NULL, agente TEXT NOT NULL, por TEXT NOT NULL, desde REAL NOT NULL, PRIMARY KEY (sala, agente));
              CREATE TABLE IF NOT EXISTS chamada_fala (
                id INTEGER PRIMARY KEY, sala TEXT NOT NULL, quem TEXT NOT NULL, nome TEXT NOT NULL, texto TEXT NOT NULL,
                inicio REAL NOT NULL, criado REAL NOT NULL);
              CREATE INDEX IF NOT EXISTS chamada_fala_sala ON chamada_fala(sala, id);",
    },
];

/// Cria o banco, se ainda não existe, e leva o esquema até a última versão.
pub fn preparar(db: &Path) -> Result<(), rusqlite::Error> {
    let mut con = Connection::open(db)?;
    con.busy_timeout(Duration::from_secs(5))?;
    // Leitura e escrita ao mesmo tempo; fica gravado no arquivo.
    con.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()))?;
    migrar(&mut con)
}

fn migrar(con: &mut Connection) -> Result<(), rusqlite::Error> {
    esquema_base::migrar(con)?;
    contas::migrar(con)?;
    aplicar(con)?;
    sincronizar(con, crate::comum::agora())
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
                // Banco em que alguém criou a coluna à mão: segue.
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
/// por quem cria o agente, e quem foi tirado de um espaço não volta.
fn povoar_membros(con: &Connection, agora: f64) -> Result<(), rusqlite::Error> {
    criar_espaco_padrao(con, &dono_padrao(con)?, agora)?;
    con.execute(
        "INSERT OR IGNORE INTO espaco_membro (espaco, nome, papel, entrou)
           SELECT ?1, nome, CASE WHEN admin=1 THEN 'admin' ELSE 'membro' END, ?2 FROM agente WHERE revogado IS NULL",
        params![ESPACO_PADRAO, agora],
    )
    .map(|_| ())
}

/// Idempotente, roda em toda subida: sala de antes dos canais vira canal público do espaço dela. Canal nunca é apagado
/// (só arquivado), então reinserir com OR IGNORE não desfaz nada.
fn sincronizar(con: &mut Connection, agora: f64) -> Result<(), rusqlite::Error> {
    let tx = con.transaction()?;
    let dono = dono_padrao(&tx)?;
    criar_espaco_padrao(&tx, &dono, agora)?;

    // Canais de reunião primeiro, para não virarem 'publico' pelo INSERT OR IGNORE das salas.
    tx.execute(
        &format!(
            "INSERT OR IGNORE INTO canal (nome, espaco, tipo, dono, criado)
               SELECT canal, {ESPACO_DA_SALA}, 'reuniao', COALESCE(MIN(criada_por), ?2), ?3
                 FROM reuniao WHERE canal IS NOT NULL AND canal != '' AND canal != sala GROUP BY canal"
        ),
        params![ESPACO_PADRAO, dono, agora],
    )?;
    for tabela in TABELAS_COM_SALA {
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

    /// Banco de antes dos espaços e canais, com gente, mensagens, uma tarefa e uma reunião.
    fn banco_antigo() -> Connection {
        let mut con = Connection::open_in_memory().unwrap();
        esquema_base::migrar(&mut con).unwrap();
        con.execute_batch(
            "INSERT INTO agente (nome, tipo, criado, admin) VALUES ('jose', 'humano', 1, 1), ('joao', 'humano', 2, 0),
               ('claude-jose', 'ia', 3, 0);
             INSERT INTO agente (nome, tipo, criado, revogado) VALUES ('velho', 'ia', 4, 5);
             INSERT INTO msg (sala, de, texto, criado) VALUES ('geral', 'jose', 'oi', 1), ('front', 'joao', 'x', 2),
               (NULL, 'x', 'sem sala', 3), ('reuniao-1', 'jose', 'ata', 4);
             INSERT INTO tarefa (sala, titulo, criada_por, criado, atualizado) VALUES ('back', 't', 'jose', 1, 1);
             INSERT INTO reuniao (sala, titulo, formato, pauta, participantes, inicio, criada_por, canal)
               VALUES ('geral', 'daily', 'daily', '[]', '[]', 1, 'joao', 'reuniao-1');",
        )
        .unwrap();
        con
    }

    pub fn migrado() -> Connection {
        let mut con = banco_antigo();
        migrar(&mut con).unwrap();
        con
    }

    fn canais(con: &Connection) -> Vec<(String, String)> {
        let mut st = con.prepare("SELECT nome, tipo FROM canal ORDER BY nome").unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().collect::<Result<_, _>>().unwrap()
    }

    #[test]
    fn salas_antigas_viram_canais() {
        let con = migrado();
        assert_eq!(
            canais(&con),
            vec![
                ("back".into(), "publico".into()),
                ("front".into(), "publico".into()),
                ("geral".into(), "publico".into()),
                ("reuniao-1".into(), "reuniao".into()),
            ]
        );
        let dono = |sql: &str| con.query_row(sql, [], |r| r.get::<_, String>(0)).unwrap();
        assert_eq!(dono("SELECT dono FROM espaco WHERE id='equipe'"), "jose");
        assert_eq!(dono("SELECT dono FROM canal WHERE nome='reuniao-1'"), "joao");
    }

    #[test]
    fn agentes_ativos_entram_no_espaco_com_papel() {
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
        migrar(&mut con).unwrap();
        let n: i64 = con.query_row("SELECT COUNT(*) FROM migracao_rust", [], |r| r.get(0)).unwrap();
        assert_eq!(n, MIGRACOES.len() as i64);
        let joao: i64 = con.query_row("SELECT COUNT(*) FROM espaco_membro WHERE nome='joao'", [], |r| r.get(0)).unwrap();
        assert_eq!(joao, 0);
        let tipo: String = con.query_row("SELECT tipo FROM canal WHERE nome='front'", [], |r| r.get(0)).unwrap();
        assert_eq!(tipo, "privado");
    }

    #[test]
    fn migracao_4_poe_orfaos_uma_vez() {
        let mut con = migrado();
        con.execute("DELETE FROM migracao_rust WHERE id=4", []).unwrap();
        con.execute("INSERT INTO agente (nome, tipo, criado) VALUES ('orfao', 'ia', 9)", []).unwrap();
        migrar(&mut con).unwrap();
        let n = |con: &Connection| -> i64 {
            con.query_row("SELECT COUNT(*) FROM espaco_membro WHERE nome='orfao'", [], |r| r.get(0)).unwrap()
        };
        assert_eq!(n(&con), 1);
        con.execute("DELETE FROM espaco_membro WHERE nome='orfao'", []).unwrap();
        migrar(&mut con).unwrap();
        assert_eq!(n(&con), 0);
    }

    #[test]
    fn banco_novo_em_disco_sobe_do_zero() {
        let pasta = std::env::temp_dir().join(format!("relay-esquema-{}", std::process::id()));
        std::fs::create_dir_all(&pasta).unwrap();
        let db = pasta.join("relay.sqlite");
        preparar(&db).unwrap();
        preparar(&db).unwrap();
        let con = Connection::open(&db).unwrap();
        let modo: String = con.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
        assert_eq!(modo, "wal");
        drop(con);
        std::fs::remove_dir_all(&pasta).unwrap();
    }
}
