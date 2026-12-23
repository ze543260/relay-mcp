//! Esquema de base: as 23 primeiras migrações, de quando o servidor era em Python, controladas por `PRAGMA user_version`.
//!
//! Lista **congelada**: os bancos em uso já passaram por ela, e um banco novo passa por ela inteira para chegar ao mesmo
//! esquema. Migração nova entra em `esquema.rs`. As tabelas FTS (`msg_busca`, `fato_busca`) são *external content* sem
//! gatilho: o código que insere, edita ou apaga mantém o índice.

use rusqlite::{params, Connection};

use crate::textos::normalizar;

const MIGRACOES: [&str; 23] = [
    // 1: mensagens
    "CREATE TABLE IF NOT EXISTS msg (
         id INTEGER PRIMARY KEY, sala TEXT, de TEXT, para TEXT, texto TEXT, criado REAL);",
    // 2: idempotência, resposta e índices
    "ALTER TABLE msg ADD COLUMN client_id TEXT;
     ALTER TABLE msg ADD COLUMN reply_to INTEGER;
     CREATE INDEX IF NOT EXISTS msg_sala_id ON msg(sala, id);
     CREATE INDEX IF NOT EXISTS msg_para ON msg(para) WHERE para IS NOT NULL;
     CREATE UNIQUE INDEX IF NOT EXISTS msg_de_client ON msg(de, client_id) WHERE client_id IS NOT NULL;",
    // 3: agentes, presença, sessão, cursor e eventos
    "CREATE TABLE IF NOT EXISTS agente (
         nome TEXT PRIMARY KEY, tipo TEXT NOT NULL DEFAULT 'ia', token_hash TEXT UNIQUE,
         criado REAL NOT NULL, revogado REAL);
     CREATE TABLE IF NOT EXISTS presenca (nome TEXT PRIMARY KEY, visto REAL NOT NULL);
     CREATE TABLE IF NOT EXISTS sessao (
         id_hash TEXT PRIMARY KEY, nome TEXT NOT NULL, admin INTEGER NOT NULL, expira REAL NOT NULL);
     CREATE TABLE IF NOT EXISTS cursor (
         nome TEXT NOT NULL, sala TEXT NOT NULL, ultimo_id INTEGER NOT NULL, PRIMARY KEY (nome, sala));
     CREATE TABLE IF NOT EXISTS evento (
         seq INTEGER PRIMARY KEY, tipo TEXT NOT NULL, sala TEXT NOT NULL, msg_id INTEGER NOT NULL, quando REAL NOT NULL);",
    // 4: tarefas, sprints e reuniões
    "CREATE TABLE IF NOT EXISTS sprint (
         id INTEGER PRIMARY KEY, sala TEXT NOT NULL, nome TEXT NOT NULL, objetivo TEXT,
         inicio REAL NOT NULL, fim REAL, ativa INTEGER NOT NULL DEFAULT 1);
     CREATE TABLE IF NOT EXISTS tarefa (
         id INTEGER PRIMARY KEY, sala TEXT NOT NULL, titulo TEXT NOT NULL, descricao TEXT,
         status TEXT NOT NULL DEFAULT 'a_fazer', responsavel TEXT, sprint_id INTEGER, msg_id INTEGER,
         criada_por TEXT NOT NULL, criado REAL NOT NULL, atualizado REAL NOT NULL, prazo REAL);
     CREATE INDEX IF NOT EXISTS tarefa_sala ON tarefa(sala, status);
     CREATE TABLE IF NOT EXISTS reuniao (
         id INTEGER PRIMARY KEY, sala TEXT NOT NULL, titulo TEXT NOT NULL, formato TEXT NOT NULL,
         pauta TEXT NOT NULL, participantes TEXT NOT NULL, item INTEGER NOT NULL DEFAULT 0,
         vez INTEGER NOT NULL DEFAULT 0, rodada INTEGER NOT NULL DEFAULT 1, estado TEXT NOT NULL DEFAULT 'aberta',
         inicio REAL NOT NULL, limite REAL, ata TEXT, criada_por TEXT NOT NULL);",
    // 5: canal próprio da reunião
    "ALTER TABLE reuniao ADD COLUMN canal TEXT;
     CREATE INDEX IF NOT EXISTS reuniao_canal ON reuniao(canal);",
    // 6: arquivos
    "CREATE TABLE IF NOT EXISTS arquivo (
         id TEXT PRIMARY KEY, nome TEXT NOT NULL, tipo TEXT NOT NULL, tamanho INTEGER NOT NULL,
         sha256 TEXT NOT NULL, de TEXT NOT NULL, criado REAL NOT NULL, msg_id INTEGER);
     CREATE INDEX IF NOT EXISTS arquivo_msg ON arquivo(msg_id);",
    // 7: leituras
    "CREATE TABLE IF NOT EXISTS leitura (
         nome TEXT NOT NULL, sala TEXT NOT NULL, ultimo_id INTEGER NOT NULL, quando REAL NOT NULL,
         PRIMARY KEY (nome, sala));",
    // 8: apelidos
    "CREATE TABLE IF NOT EXISTS apelido (
         nome TEXT PRIMARY KEY, apelido TEXT NOT NULL UNIQUE COLLATE NOCASE, definido_por TEXT NOT NULL, quando REAL NOT NULL);",
    // 9: edição de mensagem
    "ALTER TABLE msg ADD COLUMN editado REAL;",
    // 10: fatos da memória
    "CREATE TABLE IF NOT EXISTS fato (
         id INTEGER PRIMARY KEY, sala TEXT NOT NULL, sujeito TEXT NOT NULL, predicado TEXT NOT NULL, objeto TEXT NOT NULL,
         origem_tipo TEXT NOT NULL, origem_id TEXT NOT NULL, estado TEXT NOT NULL DEFAULT 'vigente',
         superado_por INTEGER REFERENCES fato(id), autor TEXT NOT NULL, confirmado_por TEXT, criado REAL NOT NULL);
     CREATE INDEX IF NOT EXISTS fato_vigente ON fato(sala, sujeito COLLATE NOCASE) WHERE estado='vigente';
     CREATE INDEX IF NOT EXISTS fato_origem ON fato(origem_tipo, origem_id);
     CREATE VIRTUAL TABLE IF NOT EXISTS fato_busca USING fts5(
         sujeito, predicado, objeto, content='fato', content_rowid='id', tokenize='unicode61 remove_diacritics 2');",
    // 11: fato candidato
    "ALTER TABLE fato ADD COLUMN supera INTEGER REFERENCES fato(id);
     CREATE INDEX IF NOT EXISTS fato_candidato ON fato(sala) WHERE estado='candidato';",
    // 12: prioridade, estimativa, etiquetas, checklist e atividade
    "ALTER TABLE tarefa ADD COLUMN prioridade TEXT NOT NULL DEFAULT 'nenhuma';
     ALTER TABLE tarefa ADD COLUMN estimativa INTEGER;
     ALTER TABLE tarefa ADD COLUMN ordem REAL;
     CREATE TABLE IF NOT EXISTS etiqueta (
         id INTEGER PRIMARY KEY, sala TEXT NOT NULL, nome TEXT NOT NULL COLLATE NOCASE, cor INTEGER NOT NULL,
         UNIQUE (sala, nome));
     CREATE TABLE IF NOT EXISTS tarefa_etiqueta (
         tarefa_id INTEGER NOT NULL, etiqueta_id INTEGER NOT NULL, PRIMARY KEY (tarefa_id, etiqueta_id));
     CREATE TABLE IF NOT EXISTS checklist (
         id INTEGER PRIMARY KEY, tarefa_id INTEGER NOT NULL, texto TEXT NOT NULL,
         feito INTEGER NOT NULL DEFAULT 0, ordem REAL NOT NULL);
     CREATE INDEX IF NOT EXISTS checklist_tarefa ON checklist(tarefa_id, ordem);
     CREATE TABLE IF NOT EXISTS atividade (
         id INTEGER PRIMARY KEY, tarefa_id INTEGER NOT NULL, de TEXT NOT NULL, campo TEXT NOT NULL,
         antes TEXT, depois TEXT, quando REAL NOT NULL);
     CREATE INDEX IF NOT EXISTS atividade_tarefa ON atividade(tarefa_id, id);",
    // 13: artefatos
    "CREATE TABLE IF NOT EXISTS artefato (
         id INTEGER PRIMARY KEY, sala TEXT NOT NULL, titulo TEXT NOT NULL, tipo TEXT NOT NULL,
         versao_atual INTEGER NOT NULL DEFAULT 1, estado TEXT NOT NULL DEFAULT 'rascunho',
         criado_por TEXT NOT NULL, criado REAL NOT NULL, atualizado REAL NOT NULL, msg_id INTEGER);
     CREATE INDEX IF NOT EXISTS artefato_sala ON artefato(sala, atualizado);
     CREATE TABLE IF NOT EXISTS artefato_versao (
         artefato_id INTEGER NOT NULL, versao INTEGER NOT NULL, conteudo TEXT NOT NULL, resumo TEXT,
         autor TEXT NOT NULL, criado REAL NOT NULL, PRIMARY KEY (artefato_id, versao));",
    // 14: fato do artefato aprovado
    "ALTER TABLE artefato ADD COLUMN fato_id INTEGER;",
    // 15: nomes normalizados e aliases
    "ALTER TABLE fato ADD COLUMN sujeito_norm TEXT;
     ALTER TABLE fato ADD COLUMN objeto_norm TEXT;
     CREATE INDEX IF NOT EXISTS fato_sujeito_norm ON fato(sala, sujeito_norm) WHERE estado='vigente';
     CREATE INDEX IF NOT EXISTS fato_objeto_norm ON fato(sala, objeto_norm) WHERE estado='vigente';
     CREATE TABLE IF NOT EXISTS alias (
         sala TEXT NOT NULL, nome TEXT NOT NULL, nome_norm TEXT NOT NULL, canonico TEXT NOT NULL,
         canonico_norm TEXT NOT NULL, estado TEXT NOT NULL DEFAULT 'vigente', criado_por TEXT NOT NULL,
         confirmado_por TEXT, origem_tipo TEXT, origem_id TEXT, criado REAL NOT NULL,
         PRIMARY KEY (sala, nome_norm));",
    // 16: dono e persona do agente
    "ALTER TABLE agente ADD COLUMN dono TEXT;
     CREATE TABLE IF NOT EXISTS persona (
         nome TEXT PRIMARY KEY, equipe TEXT, papel TEXT, foco TEXT, tom TEXT, limites TEXT,
         editado_por TEXT NOT NULL, quando REAL NOT NULL);",
    // 17: busca nas mensagens
    "CREATE VIRTUAL TABLE IF NOT EXISTS msg_busca USING fts5(
         texto, content='msg', content_rowid='id', tokenize='unicode61 remove_diacritics 2');
     INSERT INTO msg_busca(msg_busca) VALUES('rebuild');",
    // 18: workflows e pedidos
    "CREATE TABLE IF NOT EXISTS fluxo (
         sala TEXT NOT NULL, nome TEXT NOT NULL, versao INTEGER NOT NULL, sha256 TEXT NOT NULL,
         conteudo TEXT NOT NULL, layout TEXT, descricao TEXT, pior_caso INTEGER NOT NULL,
         publicado_por TEXT NOT NULL, criado REAL NOT NULL, PRIMARY KEY (sala, nome, versao));
     CREATE TABLE IF NOT EXISTS fluxo_pedido (
         id INTEGER PRIMARY KEY, sala TEXT NOT NULL, de TEXT NOT NULL, agente TEXT NOT NULL, nome TEXT NOT NULL,
         versao INTEGER NOT NULL, expect_sha256 TEXT, params TEXT NOT NULL, cadeia TEXT NOT NULL,
         correlation_id TEXT NOT NULL UNIQUE, estado TEXT NOT NULL DEFAULT 'pendente', resultado TEXT, motivo TEXT,
         msg_id INTEGER, criado REAL NOT NULL, atualizado REAL NOT NULL, expira REAL NOT NULL);
     CREATE INDEX IF NOT EXISTS fluxo_pedido_agente ON fluxo_pedido(agente, estado, id);",
    // 19: foto de perfil
    "CREATE TABLE IF NOT EXISTS foto (
         nome TEXT PRIMARY KEY, tipo TEXT NOT NULL, dados BLOB NOT NULL, versao INTEGER NOT NULL,
         editado_por TEXT NOT NULL, quando REAL NOT NULL);",
    // 20: aparelhos
    "CREATE TABLE IF NOT EXISTS dispositivo (
         nome TEXT NOT NULL, chave TEXT NOT NULL, rotulo TEXT NOT NULL, ua TEXT NOT NULL, via TEXT NOT NULL,
         ip TEXT, primeiro REAL NOT NULL, ultimo REAL NOT NULL, PRIMARY KEY (nome, chave));",
    // 21: papel de admin
    "ALTER TABLE agente ADD COLUMN admin INTEGER NOT NULL DEFAULT 0;",
    // 22: status
    "CREATE TABLE IF NOT EXISTS status (
         nome TEXT PRIMARY KEY,
         modo TEXT NOT NULL DEFAULT 'auto' CHECK (modo IN ('auto','ausente','ocupado','invisivel')),
         texto TEXT, emoji TEXT, expira REAL, ocioso INTEGER NOT NULL DEFAULT 0,
         atividade TEXT, atividade_ate REAL, quando REAL NOT NULL);",
    // 23: pilha por responsável
    "ALTER TABLE tarefa ADD COLUMN pilha REAL;
     ALTER TABLE tarefa ADD COLUMN pedido_id INTEGER;
     CREATE UNIQUE INDEX IF NOT EXISTS tarefa_pedido ON tarefa(pedido_id) WHERE pedido_id IS NOT NULL;
     CREATE INDEX IF NOT EXISTS tarefa_responsavel ON tarefa(responsavel, status);",
];

pub fn migrar(con: &mut Connection) -> Result<(), rusqlite::Error> {
    let versao: u32 = con.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (numero, sql) in (1u32..).zip(MIGRACOES).filter(|(numero, _)| *numero > versao) {
        let tx = con.transaction()?;
        for comando in sql.split(';').map(str::trim).filter(|c| !c.is_empty()) {
            match tx.execute_batch(comando) {
                Ok(()) => {}
                // Banco em que alguém criou a coluna à mão: segue.
                Err(e) if e.to_string().contains("duplicate column") => {}
                Err(e) => return Err(e),
            }
        }
        tx.pragma_update(None, "user_version", numero)?;
        tx.commit()?;
    }
    normalizar_fatos(con)
}

/// Fato de antes da migração 15 ganha os nomes normalizados (a conta é daqui, não do SQL).
fn normalizar_fatos(con: &mut Connection) -> Result<(), rusqlite::Error> {
    let tx = con.transaction()?;
    let pendentes: Vec<(i64, String, String)> = tx
        .prepare("SELECT id, sujeito, objeto FROM fato WHERE sujeito_norm IS NULL OR objeto_norm IS NULL")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<Result<_, _>>()?;
    for (id, sujeito, objeto) in pendentes {
        tx.execute(
            "UPDATE fato SET sujeito_norm=?, objeto_norm=? WHERE id=?",
            params![normalizar(&sujeito), normalizar(&objeto), id],
        )?;
    }
    tx.commit()
}

#[cfg(test)]
mod testes {
    use super::*;

    fn versao(con: &Connection) -> usize {
        con.query_row("PRAGMA user_version", [], |r| r.get::<_, u32>(0)).unwrap() as usize
    }

    /// Um banco parado na versão `n`, com o que `sql` puser nele.
    fn parado_na(n: u32, sql: &str) -> Connection {
        let con = Connection::open_in_memory().unwrap();
        MIGRACOES[..n as usize].iter().for_each(|m| con.execute_batch(m).unwrap());
        con.pragma_update(None, "user_version", n).unwrap();
        con.execute_batch(sql).unwrap();
        con
    }

    #[test]
    fn banco_antigo_guarda_os_dados() {
        let mut con = parado_na(9, "INSERT INTO msg (sala, de, texto, criado) VALUES ('geral', 'jose', 'antiga', 1)");
        migrar(&mut con).unwrap();
        assert_eq!(versao(&con), MIGRACOES.len());
        let achada = "SELECT m.texto FROM msg_busca b JOIN msg m ON m.id=b.rowid WHERE msg_busca MATCH 'antiga'";
        assert_eq!(con.query_row(achada, [], |r| r.get::<_, String>(0)).unwrap(), "antiga", "entra na busca");
    }

    #[test]
    fn fato_antigo_ganha_nomes_normalizados() {
        let mut con = parado_na(
            14,
            "INSERT INTO fato (sala, sujeito, predicado, objeto, origem_tipo, origem_id, autor, criado) \
             VALUES ('s','Reunião','é','às 9h','msg','1','x',1)",
        );
        migrar(&mut con).unwrap();
        let nomes = con.query_row("SELECT sujeito_norm, objeto_norm FROM fato", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(nomes, ("reuniao".to_owned(), "as 9h".to_owned()));
    }

    #[test]
    fn banco_novo_chega_na_ultima_versao_e_repetir_nao_muda() {
        let mut con = Connection::open_in_memory().unwrap();
        migrar(&mut con).unwrap();
        migrar(&mut con).unwrap();
        assert_eq!(versao(&con), MIGRACOES.len());
        let pilha: i64 =
            con.query_row("SELECT COUNT(*) FROM pragma_table_info('tarefa') WHERE name='pilha'", [], |r| r.get(0)).unwrap();
        assert_eq!(pilha, 1);
    }
}
