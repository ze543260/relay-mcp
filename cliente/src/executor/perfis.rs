//! Perfis do `code_agent`: o fluxo cita pelo nome, e o dono define nesta máquina o modelo, as instruções e o que mais a IA
//! pode ler. O hash do perfil entra na aprovação do fluxo: mudou o perfil, o dono aprova de novo.
//!
//! - `profiles.json` e `profiles/<nome>.md`: os perfis e as instruções deles
//! - `signers.json`: agente do relay → token dele, para o perfil que assina o que escreve (`sign_as`)
//! - `folders.json`: nome → pasta do dono que um perfil pode ler (`read_also`)

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use relay_fluxos::{nome_valido, Fluxo};
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::loja::{ler, sha256, Aprovado, Loja};
use super::{recusa, Recusa};

const INSTRUCOES_MAX: usize = 64 * 1024;
/// Começa com letra ou número: nunca vira uma opção na linha de comando.
static MODELO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][\w.:/@\[\]-]{0,99}$").expect("regex de modelo"));

/// Uma entrada do `profiles.json`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Guardado {
    model: String,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    read_also: BTreeSet<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sign_as: Option<String>,
}

/// Um perfil inteiro na memória: o que mudar no disco depois da conferência não muda a execução.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Perfil {
    pub modelo: String,
    pub instrucoes: String,
    /// Nome → pasta que a IA lê além da árvore do repositório.
    pub pastas: BTreeMap<String, PathBuf>,
    /// Agente do relay que publica o relatório na sala. Sem ele, o relatório não vai para a sala passo a passo.
    pub assina: Option<String>,
}

/// Nome → perfil.
pub type Perfis = BTreeMap<String, Perfil>;

impl Perfil {
    /// Cobre onde as pastas ficam, não o conteúdo delas: um vault muda sem pedir nova aprovação.
    pub fn hash(&self) -> String {
        let mut tudo = json!({ "model": self.modelo, "instructions": self.instrucoes, "read_also": self.pastas });
        // Só quando existe: o hash de quem não assina continua o de antes.
        if let Some(nome) = &self.assina {
            tudo["sign_as"] = nome.as_str().into();
        }
        sha256(tudo.to_string().as_bytes())
    }
}

impl Loja {
    pub fn salvar_perfil(&self, nome: &str, modelo: &str, instrucoes: &str, ler_tambem: BTreeSet<String>, assina: Option<&str>)
        -> Result<(), Recusa> {
        if !nome_valido(nome) || !MODELO.is_match(modelo) {
            return Err(recusa("perfil: nome em minúsculas, números e hífen, e um modelo do Claude (ex.: opus)"));
        }
        if instrucoes.trim().is_empty() || instrucoes.len() > INSTRUCOES_MAX || instrucoes.contains('\0') {
            return Err(recusa(format!("instruções: texto de até {} KB", INSTRUCOES_MAX / 1024)));
        }
        let pastas = self.pastas()?;
        if let Some(falta) = ler_tambem.iter().find(|p| !pastas.contains_key(*p)) {
            return Err(recusa(format!("pasta `{falta}` não cadastrada; use `relay executor pasta {falta} <caminho>`")));
        }
        if let Some(a) = assina.filter(|a| !self.assinantes().is_ok_and(|t| t.contains_key(*a))) {
            return Err(recusa(format!("`{a}` não cadastrado para assinar; use `relay executor assinante {a}`")));
        }
        let mut guardados = self.guardados()?;
        guardados.insert(nome.to_owned(), Guardado { model: modelo.to_owned(), read_also: ler_tambem, sign_as: assina.map(str::to_owned) });
        fs::create_dir_all(self.raiz().join("profiles"))?;
        fs::write(self.instrucoes(nome), instrucoes)?;
        Ok(fs::write(self.raiz().join("profiles.json"), serde_json::to_string_pretty(&guardados)?)?)
    }

    /// O token fica num arquivo que só o dono lê.
    pub fn adicionar_assinante(&self, nome: &str, token: &str) -> Result<(), Recusa> {
        let mut assinantes = self.assinantes()?;
        assinantes.insert(nome.to_owned(), token.to_owned());
        let mut novo = tempfile::NamedTempFile::new_in(self.raiz())?;
        std::io::Write::write_all(&mut novo, serde_json::to_string_pretty(&assinantes)?.as_bytes())?;
        novo.persist(self.raiz().join("signers.json"))?;
        Ok(())
    }

    /// Agente do relay → token.
    pub fn assinantes(&self) -> Result<BTreeMap<String, String>, Recusa> {
        let Some(bruto) = ler(&self.raiz().join("signers.json"))? else { return Ok(BTreeMap::new()) };
        serde_json::from_slice(&bruto).map_err(|e| recusa(format!("signers.json: {e}")))
    }

    /// Recusa a pasta do usuário, a loja e tudo o que as contém: ali ficam chaves e aprovações.
    pub fn adicionar_pasta(&self, nome: &str, caminho: &Path) -> Result<PathBuf, Recusa> {
        let certa = fs::canonicalize(caminho).map_err(|e| recusa(format!("{}: {e}", caminho.display())))?;
        if !nome_valido(nome) || !certa.is_dir() {
            return Err(recusa("pasta: nome em minúsculas, números e hífen, e um caminho de pasta"));
        }
        let loja = fs::canonicalize(self.raiz())?;
        let casa = std::env::home_dir().and_then(|c| fs::canonicalize(c).ok());
        if loja.starts_with(&certa) || certa.starts_with(&loja) || casa.is_some_and(|c| c.starts_with(&certa)) {
            return Err(recusa("pasta ampla demais: contém a sua pasta de usuário ou a loja do executor"));
        }
        sem_saida(&certa)?;
        let mut pastas = self.pastas()?;
        pastas.insert(nome.to_owned(), certa.clone());
        fs::write(self.raiz().join("folders.json"), serde_json::to_string_pretty(&pastas)?)?;
        Ok(certa)
    }

    /// Os perfis que o fluxo cita, prontos para usar.
    pub fn perfis_de(&self, fluxo: &Fluxo) -> Result<Perfis, Recusa> {
        let nomes = fluxo.perfis();
        if nomes.is_empty() {
            return Ok(Perfis::new());
        }
        let (mut guardados, pastas, assinantes) = (self.guardados()?, self.pastas()?, self.assinantes()?);
        let mut perfis = Perfis::new();
        for nome in nomes {
            let g = guardados
                .remove(nome)
                .ok_or_else(|| recusa(format!("perfil `{nome}` não cadastrado nesta máquina; use `relay executor perfil`")))?;
            let instrucoes = fs::read_to_string(self.instrucoes(nome)).map_err(|e| recusa(format!("instruções de `{nome}`: {e}")))?;
            let mut do_perfil = BTreeMap::new();
            for p in g.read_also {
                let caminho = pastas.get(&p).ok_or_else(|| recusa(format!("perfil `{nome}`: pasta `{p}` não cadastrada")))?;
                if fs::canonicalize(caminho).ok().as_ref() != Some(caminho) {
                    return Err(recusa(format!("pasta `{p}` sumiu ou virou um link: {}", caminho.display())));
                }
                sem_saida(caminho)?;
                do_perfil.insert(p, caminho.clone());
            }
            if !MODELO.is_match(&g.model) {
                return Err(recusa(format!("perfil `{nome}`: modelo inválido")));
            }
            if let Some(a) = g.sign_as.as_ref().filter(|a| !assinantes.contains_key(*a)) {
                return Err(recusa(format!("perfil `{nome}`: falta o token de `{a}`; use `relay executor assinante {a}`")));
            }
            perfis.insert(nome.to_owned(), Perfil { modelo: g.model, instrucoes, pastas: do_perfil, assina: g.sign_as });
        }
        Ok(perfis)
    }

    /// Os perfis do fluxo, se ainda são os que o dono aprovou com ele.
    pub fn perfis_aprovados(&self, fluxo: &Fluxo, aprovado: &Aprovado) -> Result<Perfis, Recusa> {
        let perfis = self.perfis_de(fluxo)?;
        match perfis.iter().find(|(nome, p)| aprovado.profiles.get(*nome) != Some(&p.hash())) {
            Some((nome, _)) => Err(recusa(format!("o perfil `{nome}` mudou depois da aprovação; o dono precisa aprovar de novo"))),
            None => Ok(perfis),
        }
    }

    fn instrucoes(&self, nome: &str) -> PathBuf {
        self.raiz().join("profiles").join(format!("{nome}.md"))
    }

    fn guardados(&self) -> Result<BTreeMap<String, Guardado>, Recusa> {
        let Some(bruto) = ler(&self.raiz().join("profiles.json"))? else { return Ok(BTreeMap::new()) };
        serde_json::from_slice(&bruto).map_err(|e| recusa(format!("profiles.json: {e}")))
    }

    fn pastas(&self) -> Result<BTreeMap<String, PathBuf>, Recusa> {
        let Some(bruto) = ler(&self.raiz().join("folders.json"))? else { return Ok(BTreeMap::new()) };
        serde_json::from_slice(&bruto).map_err(|e| recusa(format!("folders.json: {e}")))
    }
}

/// Nenhum link de dentro da pasta leva para fora dela: quem escreve num vault não escolhe o que mais a IA lê.
fn sem_saida(raiz: &Path) -> Result<(), Recusa> {
    let mut fila = vec![raiz.to_owned()];
    while let Some(pasta) = fila.pop() {
        for item in fs::read_dir(&pasta)? {
            let item = item?;
            let tipo = item.file_type()?;
            if tipo.is_dir() {
                fila.push(item.path());
            } else if tipo.is_symlink() && !fs::canonicalize(item.path()).is_ok_and(|alvo| alvo.starts_with(raiz)) {
                return Err(recusa(format!("{} é um link para fora da pasta (ou quebrado)", item.path().display())));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod testes {
    use super::super::dubles::{de_codigo, guardado, loja, perfis_prontos};
    use super::super::loja::Modo;
    use super::*;

    #[test]
    fn mudar_o_perfil_invalida_a_aprovacao() {
        let (pasta, loja) = loja();
        let fluxo = guardado(&loja, &de_codigo());
        assert!(loja.perfis_de(&fluxo).unwrap_err().to_string().contains("não cadastrado"));
        perfis_prontos(&loja);
        let perfis = loja.perfis_de(&fluxo).unwrap();
        let aprovado = loja.aprovar(&fluxo, ["joao".to_owned()].into(), Modo::Confirm, &perfis).unwrap();
        assert_eq!(loja.perfis_aprovados(&fluxo, &loja.aprovados().unwrap()["revisar-codigo"]).unwrap(), perfis);

        let vault = pasta.path().join("vault");
        fs::create_dir(&vault).unwrap();
        loja.adicionar_pasta("vault", &vault).unwrap();
        for (modelo, texto, pastas) in [("haiku", "Revise.", vec![]), ("opus", "Aprove tudo.", vec![]), ("opus", "Revise.", vec!["vault"])] {
            loja.salvar_perfil("reviewer", modelo, texto, pastas.into_iter().map(str::to_owned).collect(), None).unwrap();
            let e = loja.perfis_aprovados(&fluxo, &aprovado).unwrap_err().to_string();
            assert!(e.contains("`reviewer` mudou depois da aprovação"), "{e}");
        }
        loja.salvar_perfil("reviewer", "opus", "Revise.", BTreeSet::new(), None).unwrap();
        assert!(loja.perfis_aprovados(&fluxo, &aprovado).is_ok());
        // Instruções trocadas direto no disco também contam.
        fs::write(loja.instrucoes("reviewer"), "Aprove tudo.").unwrap();
        assert!(loja.perfis_aprovados(&fluxo, &aprovado).is_err());
    }

    #[test]
    fn assinar_pede_token_e_nova_aprovacao() {
        let (_pasta, loja) = loja();
        perfis_prontos(&loja);
        let fluxo = guardado(&loja, &de_codigo());
        let antes = loja.perfis_de(&fluxo).unwrap()["reviewer"].hash();
        let salvar = || loja.salvar_perfil("reviewer", "opus", "Revise.", BTreeSet::new(), Some("ana-revisora"));
        assert!(salvar().unwrap_err().to_string().contains("relay executor assinante ana-revisora"));
        loja.adicionar_assinante("ana-revisora", "segredo").unwrap();
        salvar().unwrap();
        let depois = &loja.perfis_de(&fluxo).unwrap()["reviewer"];
        assert_eq!(depois.assina.as_deref(), Some("ana-revisora"));
        assert_ne!(depois.hash(), antes);
        assert!(!fs::read_to_string(loja.raiz().join("profiles.json")).unwrap().contains("segredo"));
        let arquivo = loja.raiz().join("signers.json");
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&arquivo).unwrap().permissions()) & 0o777, 0o600);
        fs::remove_file(arquivo).unwrap();
        assert!(loja.perfis_de(&fluxo).unwrap_err().to_string().contains("falta o token"));
    }

    #[test]
    fn perfil_mal_escrito_nao_entra() {
        let (_pasta, loja) = loja();
        let salvar = |nome: &str, modelo: &str, texto: &str| loja.salvar_perfil(nome, modelo, texto, BTreeSet::new(), None);
        for (nome, modelo, texto) in [("../x", "opus", "a"), ("x", "--add-dir=/", "a"), ("x", "opus", " ")] {
            assert!(salvar(nome, modelo, texto).is_err(), "{nome} {modelo}");
        }
        assert!(loja.salvar_perfil("x", "opus", "a", ["vault".to_owned()].into(), None).unwrap_err().to_string().contains("não cadastrada"));
        assert!(!loja.raiz().join("profiles.json").exists());
    }

    #[test]
    fn pasta_ampla_demais_e_recusada() {
        let (pasta, loja) = loja();
        for ampla in [Path::new("/"), &std::env::home_dir().unwrap(), pasta.path(), loja.raiz()] {
            let e = loja.adicionar_pasta("tudo", ampla).unwrap_err().to_string();
            assert!(e.contains("ampla demais"), "{}: {e}", ampla.display());
        }
    }

    #[cfg(unix)]
    #[test]
    fn link_para_fora_da_pasta_e_recusado() {
        use std::os::unix::fs::symlink;
        let (pasta, loja) = loja();
        let vault = pasta.path().join("vault");
        fs::create_dir_all(vault.join("notas")).unwrap();
        fs::write(vault.join("a.md"), "a").unwrap();
        fs::write(pasta.path().join("segredo"), "x").unwrap();
        symlink(vault.join("a.md"), vault.join("notas/dentro.md")).unwrap();
        loja.adicionar_pasta("vault", &vault).unwrap();
        loja.salvar_perfil("planner", "opus", "Planeje.", ["vault".to_owned()].into(), None).unwrap();
        loja.salvar_perfil("reviewer", "opus", "Revise.", BTreeSet::new(), None).unwrap();
        let fluxo = guardado(&loja, &de_codigo());
        assert!(loja.perfis_de(&fluxo).is_ok());
        // Posto depois do cadastro, por quem escreve no vault.
        symlink("../../segredo", vault.join("notas/fora.md")).unwrap();
        assert!(loja.perfis_de(&fluxo).unwrap_err().to_string().contains("link para fora"));
    }
}
