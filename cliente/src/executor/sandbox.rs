//! Onde os passos rodam: um container sem segredo, sem a home do dono e sem rede (ou só na rede filtrada que ele
//! configurou). Tudo o que roda lá dentro é tratado como hostil.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use std::{fs, io};

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use super::{comeco, fim};
use crate::relay::env;

/// Quanto da saída de um comando se guarda, em caracteres.
pub const SAIDA_MAX: usize = 8_000;
/// Quanto do diff vai para o `code_agent`, em bytes.
const DIFF_MAX: u64 = 300_000;
/// Subir o container inclui baixar a imagem.
const PRAZO_SUBIR: Duration = Duration::from_secs(300);
const PRAZO_CURTO: Duration = Duration::from_secs(60);
const PRAZO_GIT: Duration = Duration::from_secs(600);
/// Código de saída de um comando que passou do prazo.
const CODIGO_DO_PRAZO: i32 = 124;
/// O que os processos filhos herdam: só o que `docker` e `git` precisam. Nenhuma chave (ANTHROPIC_API_KEY, RELAY_TOKEN…).
const AMBIENTE: [&str; 10] =
    ["PATH", "SYSTEMROOT", "HOME", "USERPROFILE", "TEMP", "TMP", "DOCKER_HOST", "DOCKER_CONFIG", "PROGRAMDATA", "APPDATA"];

/// Ambiente isolado. O executor só fala com ele por listas de argumentos (sem shell).
pub trait Sandbox {
    /// `pasta` vira `/work` lá dentro.
    async fn iniciar(&mut self, imagem: &str, rede: &[String], pasta: &Path) -> io::Result<()>;
    /// Código de saída e o fim do que o comando escreveu.
    async fn rodar(&mut self, args: &[String], prazo: Duration) -> io::Result<(i32, String)>;
    /// Deixa um comando rodando (servidor).
    async fn fundo(&mut self, args: &[String]) -> io::Result<()>;
    async fn parar(&mut self);
    /// Baixa o repositório para o `worktree` (no host: não depende do container).
    async fn preparar(&self, url: &str, git_ref: Option<&str>, pasta: &Path) -> io::Result<Arvore>;
}

/// O que o `worktree` deixa pronto.
#[derive(Debug, Clone)]
pub struct Arvore {
    /// Onde a `ref` saiu da branch padrão.
    pub base: String,
    pub commit: String,
    /// Da base até o commit.
    pub diff: String,
    /// Cópia que só o `code_agent` lê.
    pub leitura: PathBuf,
}

pub struct Docker {
    /// Rede Docker com saída filtrada; vazia = fluxo que pede rede não roda.
    rede_filtrada: String,
    container: Option<String>,
}

impl Docker {
    pub fn do_ambiente() -> Self {
        Self { rede_filtrada: env("RELAY_EXEC_REDE", ""), container: None }
    }

    fn args_do_run(&self, imagem: &str, rede: &[String], pasta: &Path, usuario: &[String]) -> io::Result<Vec<String>> {
        let rede = match self.rede_filtrada.as_str() {
            _ if rede.is_empty() => "none",
            "" => {
                let detalhe = "o fluxo pede rede, mas RELAY_EXEC_REDE (rede Docker com saída filtrada) não está configurada";
                return Err(io::Error::other(detalhe));
            }
            filtrada => filtrada,
        };
        let volume = format!("{}:/work", pasta.display());
        let travas = [
            "run", "-d", "--rm", "--network", rede, "--cap-drop", "ALL", "--security-opt", "no-new-privileges",
            "--pids-limit", "512", "--memory", "4g",
        ];
        let resto = ["-v", &volume, "-w", "/work/src", "--entrypoint", "sleep", imagem, "infinity"];
        Ok([travas.map(str::to_owned).as_slice(), usuario, resto.map(str::to_owned).as_slice()].concat())
    }

    async fn exec(&self, opcoes: &[&str], args: &[String], prazo: Duration) -> io::Result<Saida> {
        let id = self.container.as_deref().ok_or_else(|| io::Error::other("o container não está de pé"))?;
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        processo("docker", &[&["exec"], opcoes, &[id], &args].concat(), None, prazo).await
    }
}

impl Sandbox for Docker {
    async fn iniciar(&mut self, imagem: &str, rede: &[String], pasta: &Path) -> io::Result<()> {
        let args = self.args_do_run(imagem, rede, pasta, &usuario_do_container(pasta).await?)?;
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let r = processo("docker", &args, None, PRAZO_SUBIR).await?;
        if r.codigo != 0 {
            return Err(io::Error::other(format!("docker não subiu o container: {}", comeco(r.stderr.trim(), 300))));
        }
        self.container = Some(r.stdout.trim().to_owned());
        Ok(())
    }

    async fn rodar(&mut self, args: &[String], prazo: Duration) -> io::Result<(i32, String)> {
        match self.exec(&[], args, prazo).await {
            // Morre o cliente do docker; o que ficou rodando lá dentro cai com o container.
            Err(e) if e.kind() == io::ErrorKind::TimedOut => Ok((CODIGO_DO_PRAZO, "tempo esgotado".into())),
            Err(e) => Err(e),
            Ok(r) => Ok((r.codigo, fim(&(r.stdout + &r.stderr), SAIDA_MAX).to_owned())),
        }
    }

    async fn fundo(&mut self, args: &[String]) -> io::Result<()> {
        self.exec(&["-d"], args, PRAZO_CURTO).await.map(drop)
    }

    async fn parar(&mut self) {
        if let Some(id) = &self.container {
            let _ = processo("docker", &["kill", id], None, PRAZO_CURTO).await;
            self.container = None;
        }
    }

    async fn preparar(&self, url: &str, git_ref: Option<&str>, pasta: &Path) -> io::Result<Arvore> {
        preparar_arvore(url, git_ref, pasta, "never").await
    }
}

impl Drop for Docker {
    /// Execução largada no meio (Ctrl-C): o container não pode ficar para trás.
    fn drop(&mut self) {
        if let Some(id) = self.container.take() {
            let mut kill = std::process::Command::new("docker");
            kill.args(["kill", &id]).env_clear().envs(ambiente_limpo());
            let _ = kill.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
    }
}

/// O dono da pasta montada também é quem roda os comandos. O root do container, sem privilégio nenhum, não escreveria no
/// que é dele (`npm ci` falharia no clone), e o que criasse ficaria do root no disco, sem ninguém para apagar.
///
/// No Docker que já roda sem root (e no Podman), o root do container é o próprio dono: aí não muda nada.
#[cfg(unix)]
async fn usuario_do_container(pasta: &Path) -> io::Result<Vec<String>> {
    use std::os::unix::fs::MetadataExt;
    let info = processo("docker", &["info", "--format", "{{.SecurityOptions}}"], None, PRAZO_CURTO).await?;
    if info.codigo != 0 || info.stdout.contains("rootless") {
        return Ok(Vec::new());
    }
    let dono = fs::metadata(pasta)?;
    // A pasta pessoal da imagem costuma ser só do root, e é onde npm e pip guardam o cache.
    Ok(["--user", &format!("{}:{}", dono.uid(), dono.gid()), "-e", "HOME=/tmp"].map(str::to_owned).to_vec())
}

/// No Windows não há dono para copiar: quem cuida disso é a máquina virtual do Docker.
#[cfg(not(unix))]
async fn usuario_do_container(_: &Path) -> io::Result<Vec<String>> {
    Ok(Vec::new())
}

/// Clona no host (precisa de rede), sem hooks; o código do repo só roda depois, dentro do container.
///
/// O git trabalha em `oficina`, fora da pasta montada, e só o resultado vai para `destino`: um processo do container não
/// alcança o `.git` nem troca a pasta por um link enquanto o host mexe nela.
pub async fn clonar(url: &str, git_ref: Option<&str>, oficina: &Path, destino: &Path) -> io::Result<()> {
    apagar(oficina)?;
    fs::create_dir(oficina)?;
    let passos: [&[&str]; 3] = [
        &["init", "-q"],
        &["fetch", "-q", "--depth", "1", "--", url, git_ref.unwrap_or("HEAD")],
        &["checkout", "-q", "FETCH_HEAD"],
    ];
    for passo in passos {
        git(passo, oficina, "never").await?;
    }
    apagar(destino)?;
    fs::rename(oficina, destino)
}

/// Git no host, sem hooks. `arquivo`: se `file://` vale (só nos testes). Devolve o que ele escreveu.
async fn git(args: &[&str], pasta: &Path, arquivo: &str) -> io::Result<String> {
    let sem_hooks = format!("core.hooksPath={}", if cfg!(windows) { "nul" } else { "/dev/null" });
    let protocolo = format!("protocol.file.allow={arquivo}");
    let fixos = ["-c", &sem_hooks, "-c", &protocolo, "-c", "advice.detachedHead=false"];
    let r = processo("git", &[&fixos, args].concat(), Some(pasta), PRAZO_GIT).await?;
    if r.codigo != 0 {
        return Err(io::Error::other(format!("git falhou: {}", comeco(r.stderr.trim(), 300))));
    }
    Ok(r.stdout)
}

/// Baixa a branch padrão e a `ref` com histórico, e deixa duas cópias do commit em `pasta`:
/// - `work/src`, que o container monta, sem `.git`;
/// - `leitura`, que o container não alcança e onde todo link do repositório vira um arquivo de texto: por ela não se chega a
///   nenhum outro arquivo da máquina.
///
/// O `.git` fica em `repo`, fora das duas.
async fn preparar_arvore(url: &str, git_ref: Option<&str>, pasta: &Path, arquivo: &str) -> io::Result<Arvore> {
    let (repo, oficina) = (pasta.join("repo"), pasta.join("clone"));
    apagar(&repo)?;
    fs::create_dir(&repo)?;
    git(&["init", "-q"], &repo, arquivo).await?;
    let da_ref = format!("+{}:refs/relay/commit", git_ref.unwrap_or("HEAD"));
    let baixa = ["fetch", "-q", "--no-tags", "--no-recurse-submodules", "--", url, "+HEAD:refs/relay/base", &da_ref];
    git(&baixa, &repo, arquivo).await?;
    let commit = git(&["rev-parse", "refs/relay/commit^{commit}"], &repo, arquivo).await?.trim().to_owned();
    let base = git(&["merge-base", "refs/relay/base", &commit], &repo, arquivo)
        .await
        .map_err(|_| io::Error::other("a ref não tem histórico em comum com a branch padrão"))?
        .trim()
        .to_owned();
    let no_disco = repo.join("diff");
    let saida = format!("--output={}", no_disco.display());
    git(&["diff", "--no-ext-diff", "--no-textconv", "--no-color", &saida, &base, &commit], &repo, arquivo).await?;

    let leitura = pasta.join("leitura");
    for (links, destino) in [("true", pasta.join("work/src")), ("false", leitura.clone())] {
        apagar(&oficina)?;
        fs::create_dir(&oficina)?;
        // Sem o índice da cópia anterior, o git escreve todos os arquivos de novo.
        if let Err(e) = fs::remove_file(repo.join(".git/index")) && e.kind() != io::ErrorKind::NotFound {
            return Err(e);
        }
        let (em, links) = (format!("--work-tree={}", oficina.display()), format!("core.symlinks={links}"));
        git(&["--git-dir=.git", &em, "-c", &links, "checkout", "-q", "-f", "--detach", &commit], &repo, arquivo).await?;
        apagar(&destino)?;
        fs::rename(&oficina, &destino)?;
    }
    Ok(Arvore { base, commit, diff: cortar_diff(&no_disco)?, leitura })
}

/// Quem lê um diff cortado precisa saber que ele foi cortado.
fn cortar_diff(arquivo: &Path) -> io::Result<String> {
    let mut bytes = Vec::new();
    let total = fs::metadata(arquivo)?.len();
    io::Read::read_to_end(&mut io::Read::take(fs::File::open(arquivo)?, DIFF_MAX), &mut bytes)?;
    let mut diff = String::from_utf8_lossy(&bytes).into_owned();
    if total > DIFF_MAX {
        diff += &format!("\n[DIFF CORTADO: {DIFF_MAX} de {total} bytes. O resto não foi mostrado; leia os arquivos.]");
    }
    Ok(diff)
}

fn apagar(pasta: &Path) -> io::Result<()> {
    match fs::remove_dir_all(pasta) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        r => r,
    }
}

// ---------- processos filhos ----------

struct Saida {
    codigo: i32,
    stdout: String,
    stderr: String,
}

pub fn ambiente_limpo() -> impl Iterator<Item = (&'static str, OsString)> {
    AMBIENTE.iter().filter_map(|nome| Some((*nome, std::env::var_os(nome)?)))
}

/// Roda até o fim. Passou do prazo, o processo é morto e o erro é `TimedOut`.
async fn processo(programa: &str, args: &[&str], pasta: Option<&Path>, prazo: Duration) -> io::Result<Saida> {
    let mut comando = Command::new(programa);
    comando.args(args).env_clear().envs(ambiente_limpo()).kill_on_drop(true);
    comando.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    if let Some(p) = pasta {
        comando.current_dir(p);
    }
    let mut filho = comando.spawn().map_err(|e| io::Error::new(e.kind(), format!("não deu para rodar `{programa}`: {e}")))?;
    let (stdout, stderr) = (filho.stdout.take(), filho.stderr.take());
    let tudo = async { tokio::try_join!(cauda(stdout), cauda(stderr), filho.wait()) };
    let estourou = |_| io::Error::new(io::ErrorKind::TimedOut, format!("`{programa}` passou de {} s", prazo.as_secs()));
    let (stdout, stderr, status) = tokio::time::timeout(prazo, tudo).await.map_err(estourou)??;
    Ok(Saida { codigo: status.code().unwrap_or(-1), stdout, stderr })
}

/// Lê até o fim e guarda só o final: quem escreve é código de terceiros e pode não parar nunca.
async fn cauda(fonte: Option<impl AsyncRead + Unpin>) -> io::Result<String> {
    /// `SAIDA_MAX` caracteres de até 4 bytes.
    const GUARDA: usize = SAIDA_MAX * 4;
    let Some(mut fonte) = fonte else { return Ok(String::new()) };
    let mut fim = Vec::new();
    while fonte.read_buf(&mut fim).await? > 0 {
        if fim.len() > 2 * GUARDA {
            fim.drain(..fim.len() - GUARDA);
        }
    }
    Ok(String::from_utf8_lossy(&fim).into_owned())
}

#[cfg(all(test, unix))]
mod testes {
    use super::*;

    fn sh(script: &str) -> [&str; 2] {
        ["-c", script]
    }

    #[test]
    fn container_sem_privilegio_e_sem_rede() {
        let docker = Docker { rede_filtrada: "saida-filtrada".into(), container: None };
        let dono = ["--user", "1000:1000"].map(str::to_owned);
        let args = docker.args_do_run("alpine:3", &[], Path::new("/tmp/x/work"), &dono).unwrap().join(" ");
        let esperado = "run -d --rm --network none --cap-drop ALL --security-opt no-new-privileges --pids-limit 512 --memory 4g \
                        --user 1000:1000 -v /tmp/x/work:/work -w /work/src --entrypoint sleep alpine:3 infinity";
        assert_eq!(args, esperado);
        let com_rede = docker.args_do_run("alpine:3", &["registry.npmjs.org".into()], Path::new("/x"), &[]).unwrap();
        assert_eq!(com_rede[4], "saida-filtrada");
    }

    #[test]
    fn fluxo_com_rede_exige_a_rede_filtrada() {
        let docker = Docker { rede_filtrada: String::new(), container: None };
        let e = docker.args_do_run("alpine:3", &["registry.npmjs.org".into()], Path::new("/x"), &[]).unwrap_err();
        assert!(e.to_string().contains("RELAY_EXEC_REDE"));
    }

    #[tokio::test]
    async fn filho_so_herda_o_ambiente_da_lista() {
        // O cargo define CARGO_PKG_NAME para os testes: serve de segredo que não pode passar.
        assert!(std::env::var_os("CARGO_PKG_NAME").is_some());
        let r = processo("env", &[], None, PRAZO_CURTO).await.unwrap();
        let nomes: Vec<&str> = r.stdout.lines().filter_map(|l| Some(l.split_once('=')?.0)).collect();
        assert!(nomes.contains(&"PATH"));
        assert!(nomes.iter().all(|n| AMBIENTE.contains(n)), "{nomes:?}");
    }

    #[tokio::test]
    async fn passou_do_prazo_o_processo_morre() {
        let pasta = tempfile::tempdir().unwrap();
        let args = sh("sleep 1; touch sobrevivi");
        let e = processo("sh", &args, Some(pasta.path()), Duration::from_millis(200)).await.err().unwrap();
        assert_eq!((e.kind(), e.to_string().as_str()), (io::ErrorKind::TimedOut, "`sh` passou de 0 s"));
        tokio::time::sleep(Duration::from_millis(1_300)).await;
        assert!(!pasta.path().join("sobrevivi").exists());
    }

    #[tokio::test]
    async fn saida_enorme_guarda_so_o_fim() {
        let args = sh("yes lixo | head -c 3000000; echo; echo fim; echo erro >&2; exit 3");
        let r = processo("sh", &args, None, PRAZO_CURTO).await.unwrap();
        assert_eq!((r.codigo, r.stderr.as_str()), (3, "erro\n"));
        assert!(r.stdout.ends_with("\nfim\n"));
        assert!((4 * SAIDA_MAX..=9 * SAIDA_MAX).contains(&r.stdout.len()), "{}", r.stdout.len());
    }

    #[tokio::test]
    async fn programa_que_nao_existe_diz_qual() {
        let e = processo("nao-existe-mesmo", &[], None, PRAZO_CURTO).await.err().unwrap();
        assert!(e.to_string().starts_with("não deu para rodar `nao-existe-mesmo`"));
    }

    #[tokio::test]
    async fn clone_so_por_rede() {
        let pasta = tempfile::tempdir().unwrap();
        let (oficina, destino) = (pasta.path().join("clone"), pasta.path().join("src"));
        // Duas vezes: o que sobrou de uma tentativa não atrapalha a seguinte.
        for _ in 0..2 {
            let e = clonar(&format!("file://{}", pasta.path().display()), None, &oficina, &destino).await.unwrap_err();
            assert!(e.to_string().starts_with("git falhou: ") && e.to_string().contains("'file'"), "{e}");
        }
        assert!(!destino.exists());
    }

    /// Repositório com uma branch que mexe em `a.txt`, traz um link para fora e um hook, enquanto a principal anda.
    async fn repositorio(pasta: &Path) -> String {
        let script = "git init -q -b main . && git config user.email t@t && git config user.name t && git config commit.gpgsign false
            echo um > a.txt && git add . && git commit -qm base && git checkout -qb pr
            echo dois > a.txt && ln -s ../../segredo link && ln -s /etc pasta && git add . && git commit -qm pr
            git checkout -q main && echo novo > b.txt && git add . && git commit -qm main";
        let r = processo("sh", &sh(script), Some(pasta), PRAZO_CURTO).await.unwrap();
        assert_eq!(r.codigo, 0, "{}", r.stderr);
        format!("file://{}", pasta.display())
    }

    #[tokio::test]
    async fn arvore_com_a_base_e_sem_links() {
        let (origem, pasta) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (url, p) = (repositorio(origem.path()).await, pasta.path());
        fs::create_dir_all(p.join("work/src/velho")).unwrap();
        for _ in 0..2 {
            let a = preparar_arvore(&url, Some("pr"), p, "always").await.unwrap();
            assert!(a.commit.len() == 40 && a.base != a.commit);
            // Só o que a branch mudou: o `b.txt` da principal não aparece como apagado.
            assert!(a.diff.contains("-um\n+dois") && !a.diff.contains("b.txt"), "{}", a.diff);
            for copia in [&a.leitura, &p.join("work/src")] {
                assert_eq!(fs::read_to_string(copia.join("a.txt")).unwrap(), "dois\n");
                assert!(!copia.join(".git").exists() && !copia.join("velho").exists());
            }
            // O link do repositório vira texto na cópia que a IA lê, e continua link na do container.
            for (nome, alvo) in [("link", "../../segredo"), ("pasta", "/etc")] {
                assert!(fs::symlink_metadata(a.leitura.join(nome)).unwrap().is_file());
                assert_eq!(fs::read_to_string(a.leitura.join(nome)).unwrap(), alvo);
                assert!(p.join("work/src").join(nome).is_symlink());
            }
            assert!(!a.leitura.starts_with(p.join("work")), "o container não alcança");
        }
        let a = preparar_arvore(&url, None, p, "always").await.unwrap();
        assert_eq!((a.diff.as_str(), &a.base), ("", &a.commit));
        assert!(preparar_arvore(&url, Some("nao-existe"), p, "always").await.is_err());
        assert!(preparar_arvore(&url, None, p, "never").await.unwrap_err().to_string().contains("'file'"));
    }

    #[test]
    fn diff_cortado_avisa() {
        let pasta = tempfile::tempdir().unwrap();
        let arquivo = pasta.path().join("diff");
        fs::write(&arquivo, "x".repeat(DIFF_MAX as usize + 1)).unwrap();
        assert!(cortar_diff(&arquivo).unwrap().ends_with("leia os arquivos.]"));
        fs::write(&arquivo, "x").unwrap();
        assert_eq!(cortar_diff(&arquivo).unwrap(), "x");
    }
}
