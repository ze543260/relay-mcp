//! O que um `code_agent` com `access: write` muda: da cópia que ele edita para o container e para o diff do dono.
//!
//! Só anda num sentido. O container recebe os arquivos mudados e nada volta dele: o que os comandos criarem ou alterarem lá
//! dentro não chega ao que a IA lê nem ao diff. O estado fica no git de `repo`, que nem a IA nem o container alcançam:
//! `refs/relay/enviado` é a árvore que o container já tem.

use std::path::Path;
use std::{fs, io};

use serde_json::{json, Value};
use uuid::Uuid;

use super::fim;
use super::sandbox::{cortar_diff, git, Docker, PRAZO_CURTO};

pub const ENVIADO: &str = "refs/relay/enviado";
const COMANDOS: &str = "comandos.jsonl";
/// Quantos comandos da IA entram na auditoria de um passo: os últimos.
const COMANDOS_MAX: usize = 100;

/// A árvore do git com tudo o que está na cópia editada, inclusive o que o `.gitignore` esconderia do dono.
pub async fn fotografar(pasta: &Path) -> io::Result<String> {
    let repo = pasta.join("repo");
    let arvore = format!("--work-tree={}", pasta.join("leitura").display());
    git(&["--git-dir=.git", &arvore, "-c", "core.symlinks=false", "add", "-A", "-f", "."], &repo, "never").await?;
    Ok(git(&["write-tree"], &repo, "never").await?.trim().to_owned())
}

/// Os caminhos que mudaram entre duas árvores.
async fn mudados(repo: &Path, de: &str, para: &str, filtro: &str) -> io::Result<Vec<String>> {
    let lista = repo.join("mudados");
    let saida = format!("--output={}", lista.display());
    git(&["diff", "--name-only", "-z", "--no-renames", filtro, &saida, de, para], repo, "never").await?;
    let texto = String::from_utf8(fs::read(&lista)?).map_err(|_| io::Error::other("nome de arquivo que não é UTF-8"))?;
    Ok(texto.split_terminator('\0').map(str::to_owned).collect())
}

/// Leva para o container o que mudou desde a última vez e devolve a árvore atual.
///
/// O host só põe uma pasta nova em `work`, com nome sorteado; quem mexe em `work/src` é um processo do container. Assim um
/// link plantado lá não faz o host escrever fora.
pub async fn enviar(docker: &Docker, pasta: &Path) -> io::Result<String> {
    let repo = pasta.join("repo");
    let (antes, agora) = (git(&["rev-parse", ENVIADO], &repo, "never").await?.trim().to_owned(), fotografar(pasta).await?);
    if antes == agora {
        return Ok(agora);
    }
    let nome = format!(".entrada-{}", Uuid::new_v4().simple());
    let entrada = pasta.join(&nome);
    fs::create_dir(&entrada)?;
    if !mudados(&repo, &antes, &agora, "--diff-filter=d").await?.is_empty() {
        let (arvore, fonte) = (format!("--work-tree={}", entrada.display()), format!("--source={agora}"));
        let lista = format!("--pathspec-from-file={}", repo.join("mudados").display());
        let args = ["--literal-pathspecs", "--git-dir=.git", &arvore, "restore", &fonte, "--worktree", &lista, "--pathspec-file-nul"];
        git(&args, &repo, "never").await?;
    }
    fs::rename(&entrada, pasta.join("work").join(&nome))?;

    let no_container = async |fixos: &[&str], resto: &[String]| {
        let args: Vec<String> = fixos.iter().map(|a| (*a).to_owned()).chain(resto.iter().cloned()).collect();
        match docker.exec(&["-w", "/work/src"], &args, PRAZO_CURTO).await? {
            r if r.codigo == 0 => Ok(()),
            r => Err(io::Error::other(format!("não deu para atualizar o container: {}", fim(r.stderr.trim(), 300)))),
        }
    };
    // Sai o velho antes de entrar o novo: arquivo vira pasta (e o contrário) e link não é seguido.
    for lote in mudados(&repo, &antes, &agora, "--diff-filter=ACDMRT").await?.chunks(100) {
        no_container(&["rm", "-rf", "--"], lote).await?;
    }
    let de = format!("/work/{nome}");
    let copiou = no_container(&["cp", "-RP", &format!("{de}/."), "/work/src/"], &[]).await;
    no_container(&["rm", "-rf", &de], &[]).await?;
    copiou?;
    git(&["update-ref", ENVIADO, &agora], &repo, "never").await?;
    Ok(agora)
}

/// O diff de `base` até `arvore`, para o contexto dos próximos passos.
pub async fn diff_desde(pasta: &Path, base: &str, arvore: &str) -> io::Result<String> {
    let repo = pasta.join("repo");
    let no_disco = repo.join("diff");
    let saida = format!("--output={}", no_disco.display());
    git(&["diff", "--no-ext-diff", "--no-textconv", "--no-color", &saida, base, arvore], &repo, "never").await?;
    cortar_diff(&no_disco)
}

/// Grava em `destino`, inteiro e pronto para o `git apply`, o que a IA mudou sobre `commit`. `false`: não mudou nada.
pub async fn entregar(pasta: &Path, commit: &str, destino: &Path) -> io::Result<bool> {
    let (repo, agora) = (pasta.join("repo"), fotografar(pasta).await?);
    if mudados(&repo, commit, &agora, "--diff-filter=ACDMRT").await?.is_empty() {
        return Ok(false);
    }
    let saida = format!("--output={}", destino.display());
    let fixos = ["diff", "--binary", "--no-renames", "--no-ext-diff", "--no-textconv", "--no-color", "--src-prefix=a/", "--dst-prefix=b/"];
    git(&[&fixos[..], &[&saida, commit, &agora]].concat(), &repo, "never").await?;
    Ok(true)
}

/// Um comando que a IA rodou, para a auditoria.
pub fn anotar_comando(pasta: &Path, args: &[String], codigo: i32, saida: &str) -> io::Result<()> {
    let linha = json!({ "args": args, "exit_code": codigo, "output": fim(saida, 1_000) });
    let mut arquivo = fs::OpenOptions::new().create(true).append(true).open(pasta.join(COMANDOS))?;
    io::Write::write_all(&mut arquivo, format!("{linha}\n").as_bytes())
}

/// Os comandos anotados desde a última vez.
pub fn comandos(pasta: &Path) -> Vec<Value> {
    let arquivo = pasta.join(COMANDOS);
    let texto = fs::read_to_string(&arquivo).unwrap_or_default();
    let _ = fs::remove_file(&arquivo);
    let linhas: Vec<Value> = texto.lines().filter_map(|l| serde_json::from_str(l).ok()).collect();
    linhas[linhas.len().saturating_sub(COMANDOS_MAX)..].to_vec()
}
