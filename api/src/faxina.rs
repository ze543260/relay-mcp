//! Limpeza de hora em hora: sessões vencidas, eventos velhos, anexos que nunca foram numa mensagem e a retenção de
//! mensagens (`RELAY_RETENCAO_DIAS`; 0 guarda para sempre).

use std::sync::Arc;
use std::time::Duration;

use rusqlite::Connection;

use crate::comum::{self, agora, erro_db, executar, tirar_anexos};
use crate::erro::Resultado;
use crate::Estado;

const INTERVALO: Duration = Duration::from_secs(3600);
const DIA_S: f64 = 86_400.0;

/// Uma passada; devolve os anexos que saíram do banco e ainda estão no disco.
fn passar(con: &Connection, retencao_dias: f64) -> Resultado<Vec<String>> {
    let t = agora();
    executar(con, "DELETE FROM sessao WHERE expira<?", [t])?;
    executar(con, "DELETE FROM evento WHERE quando<?", [t - DIA_S])?;
    crate::execucoes::faxina(con)?;
    crate::oauth::faxina(con)?;
    let mut anexos = tirar_anexos(con, "msg_id IS NULL AND criado<?", &[(t - DIA_S).into()])?;
    if retencao_dias > 0.0 {
        let limite = t - retencao_dias * DIA_S;
        anexos.extend(tirar_anexos(con, "msg_id IN (SELECT id FROM msg WHERE criado<?)", &[limite.into()])?);
        if executar(con, "DELETE FROM msg WHERE criado<?", [limite])? > 0 {
            executar(con, "INSERT INTO msg_busca(msg_busca) VALUES('rebuild')", [])?;
        }
    }
    Ok(anexos)
}

pub fn iniciar(estado: Arc<Estado>) {
    tokio::spawn(async move {
        loop {
            let (pasta, dias) = (estado.pasta_arquivos.clone(), estado.retencao_dias);
            let feito = comum::no_banco(&estado, move |con| {
                let tx = con.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(erro_db)?;
                let anexos = passar(&tx, dias)?;
                tx.commit().map_err(erro_db)?;
                comum::apagar_do_disco(&pasta, &anexos);
                Ok(())
            })
            .await;
            if feito.is_err() {
                tracing::warn!("a faxina falhou; tenta de novo em 1 h");
            }
            tokio::time::sleep(INTERVALO).await;
        }
    });
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::esquema::testes::migrado;

    #[test]
    fn limpa_so_o_que_venceu() {
        let con = migrado();
        let t = agora();
        let velho = t - 40.0 * DIA_S;
        con.execute_batch(&format!(
            "INSERT INTO msg (id, sala, de, texto, criado) VALUES (901,'geral','ana','antiga',{velho}), (902,'geral','ana','nova',{t});
             INSERT INTO msg_busca (rowid, texto) VALUES (901,'antiga'), (902,'nova');
             INSERT INTO arquivo (id, nome, tipo, tamanho, sha256, de, criado, msg_id) VALUES
               ('solto','a','t',1,'x','ana',{velho},NULL), ('recente','a','t',1,'x','ana',{t},NULL),
               ('da-antiga','a','t',1,'x','ana',{velho},901), ('da-nova','a','t',1,'x','ana',{velho},902);
             INSERT INTO evento (tipo, sala, msg_id, quando) VALUES ('edicao','geral',1,{velho}), ('edicao','geral',2,{t});"
        ))
        .unwrap();
        let contar = |sql: &str| con.query_row(sql, [], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(passar(&con, 0.0).unwrap(), ["solto"]);
        assert_eq!(contar("SELECT COUNT(*) FROM msg WHERE id>900"), 2);
        assert_eq!(contar("SELECT COUNT(*) FROM evento WHERE tipo='edicao'"), 1);
        assert_eq!(passar(&con, 30.0).unwrap(), ["da-antiga"]);
        assert_eq!(contar("SELECT COUNT(*) FROM msg WHERE id>900"), 1);
        assert_eq!(contar("SELECT COUNT(*) FROM msg_busca WHERE msg_busca MATCH 'antiga'"), 0);
        assert_eq!(contar("SELECT COUNT(*) FROM msg_busca WHERE msg_busca MATCH 'nova'"), 1);
    }
}
