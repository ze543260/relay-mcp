//! `~/.relay/workflows`: o que o dono aprovou nesta máquina, endereçado pelo conteúdo (docs/PLANO-FLUXOS.md, 11.4).
//!
//! - `objects/sha256/xx/<hash>.json`: forma canônica, somente leitura; o nome é o hash
//! - `approved.json` e, ao lado, `approved.json.sha256`: o que pode rodar e quem pode pedir
//! - `repos.json`: a lista `approved_repos`; `push.json`: os que podem receber uma branch
//! - `profiles.json`, `profiles/` e `folders.json`: ver `perfis`
//! - `layout/<hash>.json`: posições do editor (só visual), `audit/` e `confirmations/`

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::{fs, io};

use jiff::Timestamp;
use relay_fluxos::{opcao_valida, validar, Fluxo};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::perfis::Perfis;
use super::{comeco, recusa, Recusa};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum Modo {
    /// O dono confirma cada execução
    Confirm,
    /// Roda e registra; só para fluxo sem rede
    Audit,
}

impl Modo {
    pub fn nome(self) -> &'static str {
        match self {
            Self::Confirm => "confirm",
            Self::Audit => "audit",
        }
    }
}

/// Uma entrada do `approved.json`. Os campos ficam em ordem alfabética, que é a do arquivo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Aprovado {
    pub allowed_requesters: BTreeSet<String>,
    pub approved_at: String,
    pub mode: Modo,
    pub name: String,
    /// Perfil → hash dele quando o dono aprovou. Só em fluxo com `code_agent`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub profiles: BTreeMap<String, String>,
    pub sha256: String,
    pub version: i64,
}

impl Aprovado {
    pub fn quem(&self) -> String {
        self.allowed_requesters.iter().map(String::as_str).collect::<Vec<_>>().join(", ")
    }
}

/// Nome do fluxo → a versão aprovada dele.
pub type Aprovados = BTreeMap<String, Aprovado>;

pub struct Loja {
    raiz: PathBuf,
}

pub fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// O fluxo como o dono lê antes de aprovar.
pub fn bonito(fluxo: &Fluxo) -> String {
    format!("{:#}\n", fluxo.doc)
}

pub fn ler(caminho: &Path) -> io::Result<Option<Vec<u8>>> {
    match fs::read(caminho) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

impl Loja {
    /// `RELAY_EXEC_DIR` ou `~/.relay/workflows`.
    pub fn do_ambiente() -> Result<Self, Recusa> {
        let raiz = match std::env::var_os("RELAY_EXEC_DIR").filter(|r| !r.is_empty()) {
            Some(r) => r.into(),
            None => {
                let casa = std::env::home_dir().ok_or_else(|| recusa("sem pasta do usuário: defina RELAY_EXEC_DIR"))?;
                casa.join(".relay/workflows")
            }
        };
        Self::em(raiz)
    }

    pub fn em(raiz: PathBuf) -> Result<Self, Recusa> {
        for sub in ["objects/sha256", "layout", "audit", "confirmations"] {
            fs::create_dir_all(raiz.join(sub)).map_err(|e| recusa(format!("loja local em {}: {e}", raiz.display())))?;
        }
        Ok(Self { raiz })
    }

    pub fn raiz(&self) -> &Path {
        &self.raiz
    }

    fn objeto(&self, sha: &str) -> PathBuf {
        self.raiz.join("objects/sha256").join(comeco(sha, 2)).join(format!("{sha}.json"))
    }

    /// Guarda a forma canônica pelo hash dela. O `layout` fica à parte: não entra no hash.
    pub fn guardar(&self, conteudo: &str, layout: Option<&Value>) -> io::Result<String> {
        let sha = sha256(conteudo.as_bytes());
        let caminho = self.objeto(&sha);
        if !caminho.exists() {
            if let Some(pasta) = caminho.parent() {
                fs::create_dir_all(pasta)?;
            }
            fs::write(&caminho, conteudo)?;
            let mut permissoes = fs::metadata(&caminho)?.permissions();
            permissoes.set_readonly(true);
            // Só evita engano: quem garante o conteúdo é o hash. Nem todo sistema de arquivos aceita.
            let _ = fs::set_permissions(&caminho, permissoes);
        }
        if let Some(l) = layout {
            fs::write(self.raiz.join("layout").join(format!("{sha}.json")), l.to_string())?;
        }
        Ok(sha)
    }

    /// O hash é recalculado a cada leitura: objeto adulterado sai do disco e é recusado.
    pub fn abrir(&self, sha: &str) -> Result<Fluxo, Recusa> {
        let (caminho, curto) = (self.objeto(sha), comeco(sha, 12));
        let bruto = ler(&caminho)?.ok_or_else(|| recusa(format!("objeto {curto}… não está na loja local; baixe de novo")))?;
        if sha256(&bruto) != sha {
            let _ = fs::remove_file(&caminho);
            return Err(recusa(format!("objeto {curto}… adulterado na loja local; foi removido, baixe de novo")));
        }
        let fluxo = validar(&serde_json::from_slice(&bruto)?)?;
        if fluxo.sha256 != sha {
            return Err(recusa("objeto não está na forma canônica"));
        }
        Ok(fluxo)
    }

    /// Só vale se o hash vizinho for o dos bytes lidos: edição por fora trava tudo.
    pub fn aprovados(&self) -> Result<Aprovados, Recusa> {
        let Some(bruto) = ler(&self.raiz.join("approved.json"))? else { return Ok(Aprovados::new()) };
        let vizinho = fs::read_to_string(self.raiz.join("approved.json.sha256")).unwrap_or_default();
        if vizinho.trim() != sha256(&bruto) {
            return Err(recusa("approved.json foi editado fora do executor; nada roda até você aprovar de novo"));
        }
        Ok(serde_json::from_slice(&bruto)?)
    }

    fn salvar_aprovados(&self, dados: &Aprovados) -> io::Result<()> {
        let texto = serde_json::to_string_pretty(dados)?;
        let provisorio = self.raiz.join("approved.tmp");
        fs::write(&provisorio, &texto)?;
        fs::rename(&provisorio, self.raiz.join("approved.json"))?;
        fs::write(self.raiz.join("approved.json.sha256"), sha256(texto.as_bytes()))
    }

    /// `perfis`: os que o dono acabou de ler, de `perfis_de`.
    pub fn aprovar(&self, fluxo: &Fluxo, quem: BTreeSet<String>, modo: Modo, perfis: &Perfis) -> Result<Aprovado, Recusa> {
        if modo == Modo::Audit && !perfis.is_empty() {
            return Err(recusa("fluxo com code_agent só no modo confirm"));
        }
        if modo == Modo::Audit && !fluxo.ambiente.network.is_empty() {
            return Err(recusa("modo audit só para fluxos sem rede"));
        }
        let mut dados = self.aprovados()?;
        let entrada = Aprovado {
            allowed_requesters: quem,
            approved_at: Timestamp::now().strftime("%Y-%m-%dT%H:%M:%S+00:00").to_string(),
            mode: modo,
            name: fluxo.nome.clone(),
            profiles: perfis.iter().map(|(nome, p)| (nome.clone(), p.hash())).collect(),
            sha256: fluxo.sha256.clone(),
            version: fluxo.versao,
        };
        dados.insert(fluxo.nome.clone(), entrada.clone());
        self.salvar_aprovados(&dados)?;
        Ok(entrada)
    }

    /// `false`: não estava aprovado.
    pub fn revogar(&self, nome: &str) -> Result<bool, Recusa> {
        let mut dados = self.aprovados()?;
        let estava = dados.remove(nome).is_some();
        if estava {
            self.salvar_aprovados(&dados)?;
        }
        Ok(estava)
    }

    /// O que muda em relação à versão aprovada deste fluxo.
    pub fn diff_contra_aprovado(&self, fluxo: &Fluxo) -> Result<String, Recusa> {
        let Some(atual) = self.aprovados()?.remove(&fluxo.nome) else {
            return Ok("(nenhuma versão aprovada antes: revise o fluxo inteiro)\n".into());
        };
        let antigo = self.abrir(&atual.sha256)?;
        let (de, para) = (format!("{}@{} (aprovado)", fluxo.nome, antigo.versao), format!("{}@{}", fluxo.nome, fluxo.versao));
        let algoritmo = similar::Algorithm::Myers;
        Ok(similar::udiff::unified_diff(algoritmo, &bonito(&antigo), &bonito(fluxo), 3, Some((&de, &para))))
    }

    /// Nome → URL.
    pub fn repos(&self) -> Result<BTreeMap<String, String>, Recusa> {
        Ok(match ler(&self.raiz.join("repos.json"))? {
            Some(bruto) => serde_json::from_slice(&bruto)?,
            None => BTreeMap::new(),
        })
    }

    /// Repositórios que o dono marcou para receber branches.
    pub fn repos_com_push(&self) -> Result<BTreeSet<String>, Recusa> {
        Ok(match ler(&self.raiz.join("push.json"))? {
            Some(bruto) => serde_json::from_slice(&bruto)?,
            None => BTreeSet::new(),
        })
    }

    /// Cadastrar de novo sem `push` tira a permissão.
    pub fn adicionar_repo(&self, nome: &str, url: &str, push: bool) -> Result<(), Recusa> {
        if !opcao_valida(nome) || !url.starts_with("https://") {
            return Err(recusa("repo: nome simples (ex.: joao/landing) e URL https://"));
        }
        let mut com_push = self.repos_com_push()?;
        if com_push.remove(nome) || push {
            com_push.extend(push.then(|| nome.to_owned()));
            fs::write(self.raiz.join("push.json"), serde_json::to_string_pretty(&com_push)?)?;
        }
        let mut repos = self.repos()?;
        repos.insert(nome.to_owned(), url.to_owned());
        Ok(fs::write(self.raiz.join("repos.json"), serde_json::to_string_pretty(&repos)?)?)
    }

    /// O diff de uma execução, ao lado da auditoria dela.
    pub fn arquivo_do_diff(&self, run_id: &str) -> PathBuf {
        let quando = Timestamp::now().strftime("%Y%m%d-%H%M%S");
        self.raiz.join("audit").join(format!("{quando}-{run_id}.diff"))
    }

    pub fn auditar(&self, run_id: &str, registro: &impl Serialize) -> io::Result<PathBuf> {
        let quando = Timestamp::now().strftime("%Y%m%d-%H%M%S");
        let caminho = self.raiz.join("audit").join(format!("{quando}-{run_id}.json"));
        fs::write(&caminho, serde_json::to_string_pretty(registro)?)?;
        Ok(caminho)
    }

    /// Arquivo da confirmação de um pedido: `pending` (esperando o dono), `yes` ou `no`.
    pub fn confirmacao(&self, pedido: i64, sufixo: &str) -> PathBuf {
        self.raiz.join("confirmations").join(format!("{pedido}.{sufixo}"))
    }
}

#[cfg(test)]
mod testes {
    use super::super::dubles::{completo, de_codigo, guardado, loja, perfis_prontos, sem_clone};
    use super::*;
    use serde_json::json;

    // Gravados pelo executor anterior: quem aprovou com ele continua com a aprovação valendo.
    const SHA: &str = "6bcabb5327e403cd9bcf2aa7fc58181cac70316e8bb9b1c9f3dee880bf8f54d7";
    const OBJETO: &str = r#"{"environment":{"image":"python:3.13-alpine"},"name":"saudar","nodes":[{"id":"ola","label":"Saudação","next":"fim","run":["echo","olá"]},{"end":true,"id":"fim"}],"version":1}"#;
    const APROVADOS: &str = r#"{
  "saudar": {
    "allowed_requesters": [
      "claude-ana",
      "claude-bia",
      "josé"
    ],
    "approved_at": "2026-12-23T00:26:22+00:00",
    "mode": "audit",
    "name": "saudar",
    "sha256": "6bcabb5327e403cd9bcf2aa7fc58181cac70316e8bb9b1c9f3dee880bf8f54d7",
    "version": 1
  }
}"#;
    const VIZINHO: &str = "7645fa1a7859b4767d9a573c7cdfa7078296cd2f998f55977c2b53fe7e1e9932";

    fn quem(nomes: &[&str]) -> BTreeSet<String> {
        nomes.iter().map(|n| (*n).to_owned()).collect()
    }

    #[test]
    fn aprovacao_que_ja_existia_continua_valendo() {
        let (_pasta, loja) = loja();
        fs::create_dir_all(loja.raiz.join("objects/sha256/6b")).unwrap();
        fs::write(loja.objeto(SHA), OBJETO).unwrap();
        fs::write(loja.raiz.join("approved.json"), APROVADOS).unwrap();
        fs::write(loja.raiz.join("approved.json.sha256"), VIZINHO).unwrap();
        let aprovados = loja.aprovados().unwrap();
        let a = &aprovados["saudar"];
        assert_eq!((a.mode, a.quem().as_str()), (Modo::Audit, "claude-ana, claude-bia, josé"));
        assert_eq!(loja.abrir(SHA).unwrap().nome, "saudar");
        // E o que se grava daqui sai igual, byte a byte.
        loja.salvar_aprovados(&aprovados).unwrap();
        assert_eq!(fs::read_to_string(loja.raiz.join("approved.json")).unwrap(), APROVADOS);
        assert_eq!(fs::read_to_string(loja.raiz.join("approved.json.sha256")).unwrap(), VIZINHO);
        assert_eq!(loja.guardar(OBJETO, None).unwrap(), SHA);
    }

    #[test]
    fn objeto_fica_pelo_hash_e_so_leitura() {
        let (_pasta, loja) = loja();
        let doc = completo();
        let fluxo = guardado(&loja, &doc);
        assert_eq!(fluxo.sha256, relay_fluxos::sha256_de(&relay_fluxos::sem_layout(&doc)));
        assert!(fs::metadata(loja.objeto(&fluxo.sha256)).unwrap().permissions().readonly());
        assert!(loja.raiz.join(format!("layout/{}.json", fluxo.sha256)).exists());
        assert_eq!(guardado(&loja, &doc).sha256, fluxo.sha256);
    }

    #[test]
    fn objeto_adulterado_sai_do_disco() {
        let (_pasta, loja) = loja();
        let sha = guardado(&loja, &sem_clone()).sha256;
        let caminho = loja.objeto(&sha);
        fs::remove_file(&caminho).unwrap();
        fs::write(&caminho, OBJETO.replace("echo", "curl")).unwrap();
        assert!(loja.abrir(&sha).unwrap_err().to_string().contains("adulterado na loja local; foi removido"));
        assert!(!caminho.exists());
        assert!(loja.abrir(&sha).unwrap_err().to_string().contains("não está na loja local; baixe de novo"));
    }

    #[test]
    fn hash_certo_de_conteudo_fora_da_forma_canonica_nao_abre() {
        let (_pasta, loja) = loja();
        let sha = loja.guardar(&OBJETO.replace(":{", ": {"), None).unwrap();
        assert_eq!(loja.abrir(&sha).unwrap_err().to_string(), "objeto não está na forma canônica");
    }

    #[test]
    fn aprovacao_editada_por_fora_trava_tudo() {
        let (_pasta, loja) = loja();
        let fluxo = guardado(&loja, &sem_clone());
        loja.aprovar(&fluxo, quem(&["claude-bia"]), Modo::Confirm, &Perfis::new()).unwrap();
        let arquivo = loja.raiz.join("approved.json");
        fs::write(&arquivo, fs::read_to_string(&arquivo).unwrap().replace("claude-bia", "mallory")).unwrap();
        let de_novo = loja.aprovar(&fluxo, quem(&["claude-bia"]), Modo::Confirm, &Perfis::new());
        for r in [loja.aprovados().map(drop), loja.revogar("test-pr").map(drop), de_novo.map(drop)] {
            assert!(r.unwrap_err().to_string().contains("editado fora do executor"));
        }
        fs::remove_file(loja.raiz.join("approved.json.sha256")).unwrap();
        assert!(loja.aprovados().is_err());
    }

    #[test]
    fn aprovar_e_revogar() {
        let (_pasta, loja) = loja();
        assert!(loja.aprovados().unwrap().is_empty());
        let fluxo = guardado(&loja, &sem_clone());
        let a = loja.aprovar(&fluxo, quem(&["b", "a"]), Modo::Audit, &Perfis::new()).unwrap();
        assert_eq!((a.version, a.quem().as_str(), a.approved_at.len()), (4, "a, b", "2026-12-23T00:26:22+00:00".len()));
        assert_eq!(loja.aprovados().unwrap()["test-pr"], a);
        assert!(loja.revogar("test-pr").unwrap());
        assert!(!loja.revogar("test-pr").unwrap());
    }

    #[test]
    fn audit_so_sem_rede() {
        let (_pasta, loja) = loja();
        let mut doc = sem_clone();
        doc["environment"]["network"] = json!(["registry.npmjs.org"]);
        let fluxo = guardado(&loja, &doc);
        let e = loja.aprovar(&fluxo, quem(&["a"]), Modo::Audit, &Perfis::new()).unwrap_err();
        assert_eq!(e.to_string(), "modo audit só para fluxos sem rede");
        assert!(loja.aprovar(&fluxo, quem(&["a"]), Modo::Confirm, &Perfis::new()).is_ok());
        perfis_prontos(&loja);
        let de_codigo = guardado(&loja, &de_codigo());
        let e = loja.aprovar(&de_codigo, quem(&["a"]), Modo::Audit, &loja.perfis_de(&de_codigo).unwrap()).unwrap_err();
        assert_eq!(e.to_string(), "fluxo com code_agent só no modo confirm");
    }

    #[test]
    fn diff_mostra_so_o_que_mudou() {
        let (_pasta, loja) = loja();
        let antes = guardado(&loja, &sem_clone());
        assert!(loja.diff_contra_aprovado(&antes).unwrap().contains("nenhuma versão aprovada antes"));
        loja.aprovar(&antes, quem(&["a"]), Modo::Confirm, &Perfis::new()).unwrap();
        let mut doc = sem_clone();
        doc["version"] = json!(5);
        doc["nodes"][0]["run"] = json!(["npm", "install"]);
        let diff = loja.diff_contra_aprovado(&guardado(&loja, &doc)).unwrap();
        assert!(diff.starts_with("--- test-pr@4 (aprovado)\n+++ test-pr@5\n@@ "), "{diff}");
        let mudou: Vec<&str> = diff.lines().skip(2).filter(|l| l.starts_with(['+', '-'])).map(str::trim_end).collect();
        assert_eq!(mudou, ["-        \"ci\"", "+        \"install\"", "-  \"version\": 4", "+  \"version\": 5"]);
    }

    #[test]
    fn repo_tem_nome_simples_e_https() {
        let (_pasta, loja) = loja();
        loja.adicionar_repo("joao/landing", "https://github.com/joao/landing", true).unwrap();
        assert!(loja.repos_com_push().unwrap().contains("joao/landing"));
        loja.adicionar_repo("joao/landing", "https://github.com/joao/landing", false).unwrap();
        assert!(loja.repos_com_push().unwrap().is_empty());
        for (nome, url) in [("joao/landing", "git@github.com:joao/landing"), ("--mirror", "https://x"), ("a b", "https://x")] {
            assert!(loja.adicionar_repo(nome, url, false).is_err(), "{nome} {url}");
        }
        let gravado = fs::read_to_string(loja.raiz.join("repos.json")).unwrap();
        assert_eq!(gravado, "{\n  \"joao/landing\": \"https://github.com/joao/landing\"\n}");
    }
}
