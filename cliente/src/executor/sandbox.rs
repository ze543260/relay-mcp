//! Onde os passos rodam: um container sem segredo, sem a home do dono e sem rede (ou só na rede filtrada que ele
//! configurou). Tudo o que roda lá dentro é tratado como hostil.

use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use std::{fs, io};

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use super::{comeco, fim};
use crate::relay::env;

/// Quanto da saída de um comando se guarda, em caracteres.
pub const SAIDA_MAX: usize = 8_000;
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
    let sem_hooks = format!("core.hooksPath={}", if cfg!(windows) { "nul" } else { "/dev/null" });
    let fixos = ["-c", &sem_hooks, "-c", "protocol.file.allow=never", "-c", "advice.detachedHead=false"];
    let passos: [&[&str]; 3] = [
        &["init", "-q"],
        &["fetch", "-q", "--depth", "1", "--", url, git_ref.unwrap_or("HEAD")],
        &["checkout", "-q", "FETCH_HEAD"],
    ];
    for passo in passos {
        let r = processo("git", &[&fixos, passo].concat(), Some(oficina), PRAZO_GIT).await?;
        if r.codigo != 0 {
            return Err(io::Error::other(format!("git falhou: {}", comeco(r.stderr.trim(), 300))));
        }
    }
    apagar(destino)?;
    fs::rename(oficina, destino)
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

fn ambiente_limpo() -> impl Iterator<Item = (&'static str, OsString)> {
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
}
