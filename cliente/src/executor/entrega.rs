//! `push_branch`: o executor, e não a IA, faz o commit do que mudou e sobe uma branch nova.
//!
//! O que a IA escreveu é tratado como não confiável: antes de subir, passa pelas travas daqui. Depois da branch, quem segue
//! é uma pessoa: não há PR, merge nem tag.

use std::path::Path;
use std::{fs, io};

use relay_fluxos::tem_credencial;

use super::escrita::fotografar;
use super::sandbox::{git, Arvore};
use super::{comeco, recusa, Recusa};

const ARQUIVOS_MAX: usize = 200;
const BYTES_MAX: u64 = 5 * 1024 * 1024;
/// Pastas (com `/`) e arquivos que mudam o que roda no CI, no git ou na máquina de quem abre o repositório, ou que guardam
/// segredo. Em minúsculas; valem em qualquer nível.
const SENSIVEIS: [&str; 23] = [
    ".github/", ".gitlab/", ".circleci/", ".buildkite/", ".husky/", ".githooks/", ".claude/", ".vscode/", ".idea/", ".cargo/", ".git/",
    ".gitlab-ci.yml", ".travis.yml", ".drone.yml", "azure-pipelines.yml", "bitbucket-pipelines.yml", "jenkinsfile", ".gitmodules",
    ".gitattributes", ".mcp.json", ".npmrc", ".envrc", ".pre-commit-config.yaml",
];
const MODELOS_DE_ENV: [&str; 5] = [".env.example", ".env.exemplo", ".env.sample", ".env.template", ".env.dist"];

pub struct Envio<'a> {
    pub url: &'a str,
    pub branch: &'a str,
    pub mensagem: &'a str,
}

/// Confere, faz o commit sobre o do `worktree` e sobe. Devolve o commit.
pub async fn subir(pasta: &Path, arvore: &Arvore, envio: &Envio<'_>, arquivo: &str) -> Result<String, Recusa> {
    let (repo, agora) = (pasta.join("repo"), fotografar(pasta).await?);
    conferir(&repo, &arvore.leitura, &arvore.commit, &agora).await?;
    if tem_credencial(envio.mensagem) {
        return Err(recusa("a mensagem do commit parece ter uma credencial; nada subiu"));
    }
    let mensagem = repo.join("mensagem");
    fs::write(&mensagem, envio.mensagem)?;
    let arquivo_da_mensagem = mensagem.display().to_string();
    let commit = git(&["commit-tree", &agora, "-p", &arvore.commit, "-F", &arquivo_da_mensagem], &repo, arquivo).await?.trim().to_owned();
    let destino = format!("refs/heads/{}", envio.branch);
    // O valor vazio exige que a branch não exista: sem ele, uma que já existe poderia avançar. Nada é sobrescrito.
    let so_nova = format!("--force-with-lease={destino}:");
    let refspec = format!("{commit}:{destino}");
    let push = ["push", "-q", "--no-verify", "--no-follow-tags", "--recurse-submodules=no", &so_nova, "--", envio.url, &refspec];
    git(&push, &repo, arquivo).await.map_err(|e| match e.kind() {
        io::ErrorKind::TimedOut => recusa(format!("{e}; confira no repositório se a branch {} subiu", envio.branch)),
        _ => recusa(format!("a branch {} não subiu: {e}", envio.branch)),
    })?;
    Ok(commit)
}

/// As travas: quantidade, tamanho, caminhos sensíveis, links e segredos.
async fn conferir(repo: &Path, leitura: &Path, antes: &str, agora: &str) -> Result<(), Recusa> {
    let lista = repo.join("mudancas");
    let saida = format!("--output={}", lista.display());
    git(&["diff", "--raw", "-z", "--no-renames", &saida, antes, agora], repo, "never").await?;
    let bruto = String::from_utf8(fs::read(&lista)?).map_err(|_| recusa("nome de arquivo que não é UTF-8; nada subiu"))?;
    let campos: Vec<&str> = bruto.split_terminator('\0').collect();
    let (mudancas, sobra) = campos.as_chunks::<2>();
    if mudancas.is_empty() || !sobra.is_empty() {
        return Err(recusa("nenhuma mudança para subir"));
    }
    if mudancas.len() > ARQUIVOS_MAX {
        return Err(recusa(format!("{} arquivos mudados, acima do limite de {ARQUIVOS_MAX}; nada subiu", mudancas.len())));
    }
    let mut total = 0;
    for [dados, caminho] in mudancas {
        // `:modo_antigo modo_novo sha sha estado`: link (120000) e submódulo (160000) apontam para fora do que se revisa.
        let mut modos = dados.trim_start_matches(':').split(' ').take(2);
        if modos.any(|m| m == "120000" || m == "160000") {
            return Err(recusa(format!("`{caminho}` é um link ou submódulo; nada subiu")));
        }
        if sensivel(caminho) {
            return Err(recusa(format!("`{caminho}` é um caminho sensível, que só uma pessoa muda; nada subiu")));
        }
        if tem_credencial(caminho) {
            return Err(recusa("um nome de arquivo parece ter uma credencial; nada subiu"));
        }
        if !dados.ends_with('D') {
            total += fs::symlink_metadata(leitura.join(caminho))?.len();
        }
    }
    if total > BYTES_MAX {
        return Err(recusa(format!("os arquivos mudados somam {total} bytes, acima do limite de {BYTES_MAX}; nada subiu")));
    }
    // `--text`: um `.gitattributes` do repositório não esconde nada da busca.
    let diff = repo.join("adicionado");
    let saida = format!("--output={}", diff.display());
    let args = ["diff", "--text", "-U0", "--no-renames", "--no-ext-diff", "--no-textconv", "--no-color", &saida, antes, agora];
    git(&args, repo, "never").await?;
    let mut onde = "";
    let texto = String::from_utf8_lossy(&fs::read(&diff)?).into_owned();
    for linha in texto.lines() {
        if let Some(caminho) = linha.strip_prefix("+++ ") {
            onde = caminho;
        }
        let Some(nova) = linha.strip_prefix('+') else { continue };
        if tem_credencial(nova) {
            // Só o lugar: o motivo vai para a sala.
            return Err(recusa(format!("`{}` parece ter uma credencial; nada subiu", comeco(onde, 200))));
        }
        if nova.starts_with("version https://git-lfs.github.com/spec/") {
            return Err(recusa(format!("`{}` usa Git LFS, que o push_branch não envia; nada subiu", comeco(onde, 200))));
        }
    }
    Ok(())
}

fn sensivel(caminho: &str) -> bool {
    let caminho = caminho.to_lowercase();
    let partes: Vec<&str> = caminho.split('/').collect();
    let (pastas, nome) = (&partes[..partes.len() - 1], partes[partes.len() - 1]);
    let env = nome == ".env" || (nome.starts_with(".env.") && !MODELOS_DE_ENV.contains(&nome));
    env || SENSIVEIS.iter().any(|s| s.strip_suffix('/').map_or(nome == *s, |pasta| pastas.contains(&pasta) || nome == pasta))
}

/// Uma linha, sem caracteres de controle: o título da tarefa é texto de terceiros.
pub fn uma_linha(texto: &str) -> String {
    let limpo: String = texto.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    comeco(&limpo.split_whitespace().collect::<Vec<_>>().join(" "), 200).to_owned()
}

#[cfg(all(test, unix))]
mod testes {
    use std::path::PathBuf;

    use super::super::sandbox::preparar_arvore;
    use super::*;

    /// Um servidor de git numa pasta, e a execução já com o `worktree` pronto.
    struct Caso {
        _raiz: tempfile::TempDir,
        remoto: PathBuf,
        pasta: PathBuf,
        arvore: Arvore,
    }

    fn sh(pasta: &Path, script: &str) -> String {
        let r = std::process::Command::new("sh").args(["-ec", script]).current_dir(pasta).output().unwrap();
        assert!(r.status.success(), "{script}: {}", String::from_utf8_lossy(&r.stderr));
        String::from_utf8(r.stdout).unwrap().trim().to_owned()
    }

    impl Caso {
        async fn novo() -> Self {
            let raiz = tempfile::tempdir().unwrap();
            let (origem, remoto, pasta) = (raiz.path().join("origem"), raiz.path().join("remoto.git"), raiz.path().join("run"));
            fs::create_dir_all(&origem).unwrap();
            fs::create_dir_all(pasta.join("work")).unwrap();
            sh(&origem, "git init -q -b main . && git config user.email t@t && git config user.name t && git config commit.gpgsign false
                echo um > a.txt && ln -s a.txt link && mkdir .github && echo x > .github/ci.yml && echo '*.js binary' > .gitattributes
                git add . && git commit -qm base && git tag v1 && git clone -q --bare . ../remoto.git");
            let url = format!("file://{}", remoto.display());
            let arvore = preparar_arvore(&url, None, &pasta, "always").await.unwrap();
            sh(&pasta.join("repo"), "git config user.email dono@t && git config user.name Dono");
            Self { _raiz: raiz, remoto, pasta, arvore }
        }

        fn escrever(&self, caminho: &str, texto: &str) {
            let arquivo = self.arvore.leitura.join(caminho);
            fs::create_dir_all(arquivo.parent().unwrap()).unwrap();
            fs::write(arquivo, texto).unwrap();
        }

        async fn subir(&self, branch: &str) -> Result<String, Recusa> {
            let url = format!("file://{}", self.remoto.display());
            subir(&self.pasta, &self.arvore, &Envio { url: &url, branch, mensagem: "Troca o rodapé\n\nExecução x" }, "always").await
        }

        fn refs(&self) -> String {
            sh(&self.remoto, "git for-each-ref --format='%(refname) %(objectname)'")
        }
    }

    #[tokio::test]
    async fn sobe_uma_branch_nova_com_so_o_que_mudou() {
        let caso = Caso::novo().await;
        let antes = caso.refs();
        assert_eq!(caso.subir("relay/f/1-a").await.unwrap_err().to_string(), "nenhuma mudança para subir");
        caso.escrever("a.txt", "dois\n");
        caso.escrever("n/b.txt", "novo\n");
        let commit = caso.subir("relay/f/1-a").await.unwrap();
        let depois = caso.refs();
        let novas: Vec<&str> = depois.lines().filter(|l| !antes.contains(l)).collect();
        assert_eq!(novas, [format!("refs/heads/relay/f/1-a {commit}")], "as outras refs ficam como estavam");
        assert_eq!(sh(&caso.remoto, "git show --format='%an|%s|%P' --name-only relay/f/1-a"),
            format!("Dono|Troca o rodapé|{}\n\na.txt\nn/b.txt", caso.arvore.commit));
    }

    #[tokio::test]
    async fn nunca_mexe_numa_branch_que_ja_existe() {
        let caso = Caso::novo().await;
        sh(&caso.remoto, "git branch relay/f/1-a main");
        caso.escrever("a.txt", "dois\n");
        let antes = caso.refs();
        // As duas apontam para o pai do commit: um push comum só avançaria a branch.
        for branch in ["main", "relay/f/1-a"] {
            let e = caso.subir(branch).await.unwrap_err().to_string();
            assert!(e.starts_with(&format!("a branch {branch} não subiu")), "{e}");
        }
        assert_eq!(caso.refs(), antes);
    }

    #[tokio::test]
    async fn hooks_e_configuracao_do_repositorio_nao_rodam() {
        let caso = Caso::novo().await;
        let marca = caso.pasta.join("rodou");
        let hook = format!("#!/bin/sh\ntouch {}\n", marca.display());
        // Tudo o que um repositório pode trazer na árvore: pasta de hooks e uma configuração com `.git` próprio.
        for nome in ["pre-push", "pre-commit", "post-checkout", "reference-transaction"] {
            caso.escrever(&format!("hooks/{nome}"), &hook);
            sh(&caso.arvore.leitura, &format!("chmod +x hooks/{nome}; cp hooks/{nome} ../repo/.git/hooks/"));
        }
        caso.escrever(".git/config", &format!("[core]\n\tfsmonitor = touch {}\n", marca.display()));
        caso.subir("relay/f/1-a").await.unwrap();
        assert!(!marca.exists());
        assert!(!sh(&caso.remoto, "git ls-tree -r --name-only relay/f/1-a").contains(".git/"));
    }

    #[tokio::test]
    async fn travas_antes_de_subir() {
        let segredo = format!("ghp_{}", "a1B2".repeat(9));
        let token = format!("rly_{}", "a1B2".repeat(10));
        for (caminho, texto, motivo) in [
            (".github/workflows/ci.yml", "on: push", "caminho sensível"),
            ("web/.GitHub/x", "a", "caminho sensível"),
            (".env.production", "A=1", "caminho sensível"),
            (".gitattributes", "* -diff", "caminho sensível"),
            ("link", "/etc/passwd", "link ou submódulo"),
            ("src/chave.txt", segredo.as_str(), "`b/src/chave.txt` parece ter uma credencial"),
            // O `.gitattributes` do repositório diz que `.js` é binário; a busca olha assim mesmo.
            ("app.js", token.as_str(), "`b/app.js` parece ter uma credencial"),
            ("grande.bin", &"x".repeat(BYTES_MAX as usize + 1), "acima do limite"),
            ("m.psd", "version https://git-lfs.github.com/spec/v1\n", "Git LFS"),
        ] {
            let caso = Caso::novo().await;
            let antes = caso.refs();
            caso.escrever(caminho, texto);
            let e = caso.subir("relay/f/1-a").await.unwrap_err().to_string();
            assert!(e.contains(motivo) && !e.contains("a1B2"), "{caminho}: {e}");
            assert_eq!(caso.refs(), antes, "{caminho}");
        }
        let caso = Caso::novo().await;
        fs::remove_file(caso.arvore.leitura.join(".github/ci.yml")).unwrap();
        assert!(caso.subir("relay/f/1-a").await.unwrap_err().to_string().contains("caminho sensível"), "apagar também conta");
        let caso = Caso::novo().await;
        (0..=ARQUIVOS_MAX).for_each(|i| caso.escrever(&format!("n/{i}"), "x"));
        assert!(caso.subir("relay/f/1-a").await.unwrap_err().to_string().contains("201 arquivos mudados"));
    }

    #[test]
    fn caminhos_sensiveis() {
        for ruim in [".github", "a/.claude/settings.json", "Jenkinsfile", "x/.env", ".env.local", ".git/config"] {
            assert!(sensivel(ruim), "{ruim}");
        }
        for bom in [".env.example", "src/github/a.rs", "docs/env.md", ".gitignore", "environment.ts"] {
            assert!(!sensivel(bom), "{bom}");
        }
        assert_eq!(uma_linha("  Trocar\u{1b}[2J o\r\n\nrodapé "), "Trocar [2J o rodapé");
    }
}
