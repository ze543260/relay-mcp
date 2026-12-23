//! `relay-api backup`: banco e anexos num `.tar.gz` pela saída padrão, com o servidor no ar.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flate2::write::GzEncoder;
use flate2::Compression;
use rusqlite::Connection;

/// Cópia temporária do banco ao lado do original; sai do disco no fim, dê certo ou não.
struct Temporaria(PathBuf);

impl Drop for Temporaria {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// `VACUUM INTO` dá uma cópia íntegra mesmo com gente escrevendo; copiar o `.sqlite` direto, não.
fn copiar_banco(db: &Path) -> Result<Temporaria, String> {
    let copia = Temporaria(db.with_extension(format!("copia-{}", std::process::id())));
    let _ = std::fs::remove_file(&copia.0); // sobra de uma cópia interrompida: o VACUUM recusa arquivo que já existe
    let con = Connection::open(db).map_err(|e| format!("abrir {}: {e}", db.display()))?;
    con.busy_timeout(Duration::from_secs(30)).map_err(|e| e.to_string())?;
    con.execute("VACUUM INTO ?", [copia.0.to_string_lossy()]).map_err(|e| format!("copiar o banco: {e}"))?;
    Ok(copia)
}

/// Grava `relay.sqlite` e `arquivos/` em `saida`.
pub fn escrever(db: &Path, anexos: &Path, saida: impl Write) -> Result<(), String> {
    let erro = |e: std::io::Error| format!("gravar a cópia: {e}");
    if !db.is_file() {
        return Err(format!("banco não encontrado: {}", db.display()));
    }
    let copia = copiar_banco(db)?;
    let mut tar = tar::Builder::new(GzEncoder::new(saida, Compression::default()));
    tar.append_path_with_name(&copia.0, "relay.sqlite").map_err(erro)?;
    if anexos.is_dir() {
        tar.append_dir("arquivos", anexos).map_err(erro)?;
        for item in std::fs::read_dir(anexos).map_err(erro)? {
            let item = item.map_err(erro)?;
            let caminho = item.path();
            if !item.file_type().map_err(erro)?.is_file() || caminho.extension().is_some_and(|x| x == "parcial") {
                continue; // envio pela metade
            }
            match std::fs::File::open(&caminho) {
                Ok(mut f) => tar.append_file(Path::new("arquivos").join(item.file_name()), &mut f).map_err(erro)?,
                // Apagado enquanto a cópia andava.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(erro(e)),
            }
        }
    }
    let mut saida = tar.into_inner().and_then(GzEncoder::finish).map_err(erro)?;
    saida.flush().map_err(erro)
}

#[cfg(test)]
mod testes {
    use std::collections::BTreeMap;
    use std::io::Read;

    use super::*;

    #[test]
    fn copia_banco_e_anexos() {
        let pasta = std::env::temp_dir().join(format!("relay-copia-{}", std::process::id()));
        let anexos = pasta.join("arquivos");
        std::fs::create_dir_all(&anexos).unwrap();
        let db = pasta.join("relay.sqlite");
        crate::esquema::preparar(&db).unwrap();
        std::fs::write(anexos.join("abc"), "anexo").unwrap();
        std::fs::write(anexos.join("def.parcial"), "metade").unwrap();
        let mut bytes = Vec::new();
        escrever(&db, &anexos, &mut bytes).unwrap();

        let mut achados = BTreeMap::new();
        for item in tar::Archive::new(flate2::read::GzDecoder::new(bytes.as_slice())).entries().unwrap() {
            let mut item = item.unwrap();
            let mut conteudo = Vec::new();
            item.read_to_end(&mut conteudo).unwrap();
            achados.insert(item.path().unwrap().to_string_lossy().trim_end_matches('/').to_owned(), conteudo);
        }
        assert_eq!(achados.keys().collect::<Vec<_>>(), ["arquivos", "arquivos/abc", "relay.sqlite"]);
        assert_eq!(achados["arquivos/abc"], b"anexo");
        assert!(achados["relay.sqlite"].starts_with(b"SQLite format 3"));
        let sobrou = std::fs::read_dir(&pasta).unwrap().any(|f| f.unwrap().file_name().to_string_lossy().contains("copia"));
        assert!(!sobrou, "a cópia temporária ficou no disco");
        std::fs::remove_dir_all(&pasta).unwrap();
    }
}
