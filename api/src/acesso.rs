//! Quem pode ler e escrever em qual canal, e o que cada token pode fazer (docs/PLANO-FASE0.md, seções 4.3 e 4.4).
//!
//! A regra mora em `decidir` (pura, sem banco) para ser a mesma em toda rota; o resto só busca os fatos no banco.
//! A visibilidade de mensagem privada (`para`) continua por cima disto, nas rotas de mensagem.
//! Tudo aqui é bloqueante (SQLite): chamar dentro de `comum::bloqueante`/`spawn_blocking`.

use std::collections::HashSet;

use axum::http::StatusCode;
use rusqlite::{params, Connection, OptionalExtension};

use crate::auth::Quem;
use crate::comum::erro_db;
use crate::erro::{ErroHttp, Resultado};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Escopo {
    CanalLer,
    CanalEscrever,
    CanalGerir,
    EspacoGerir,
}

impl Escopo {
    pub fn nome(self) -> &'static str {
        match self {
            Escopo::CanalLer => "canal:ler",
            Escopo::CanalEscrever => "canal:escrever",
            Escopo::CanalGerir => "canal:gerir",
            Escopo::EspacoGerir => "espaco:gerir",
        }
    }

    pub fn todos() -> [Escopo; 4] {
        [Escopo::CanalLer, Escopo::CanalEscrever, Escopo::CanalGerir, Escopo::EspacoGerir]
    }
}

/// Lista de escopos válida para gravar em `agente.escopos`: só nomes conhecidos ou `*`.
pub fn validar_escopos(lista: &[String]) -> Result<(), String> {
    for e in lista {
        if e != "*" && !Escopo::todos().iter().any(|c| c.nome() == e) {
            return Err(format!("Escopo desconhecido: {e}"));
        }
    }
    Ok(())
}

/// Identidade já resolvida mais as restrições do token.
#[derive(Debug, Clone)]
pub struct Perfil {
    pub nome: Option<String>,
    /// Token mestre ou sessão aberta com ele: passa por tudo (emergência).
    pub mestre: bool,
    /// `None` = sem restrição. Só tokens de agente têm restrição; sessão de navegador nunca.
    escopos: Option<HashSet<String>>,
    /// `None` = todos os espaços de que é membro.
    espacos: Option<HashSet<String>>,
}

fn lista_json(bruto: Option<String>) -> Option<HashSet<String>> {
    let v: Vec<String> = serde_json::from_str(bruto.as_deref()?).ok()?;
    if v.iter().any(|e| e == "*") {
        return None;
    }
    Some(v.into_iter().collect())
}

impl Perfil {
    pub fn carregar(con: &Connection, quem: &Quem) -> Resultado<Perfil> {
        let Some(nome) = quem.nome.clone().filter(|_| !quem.mestre) else {
            return Ok(Perfil { nome: quem.nome.clone(), mestre: true, escopos: None, espacos: None });
        };
        let (escopos, espacos): (Option<String>, Option<String>) = con
            .query_row("SELECT escopos, espacos FROM agente WHERE nome=?", [&nome], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .map_err(erro_db)?
            .unwrap_or((None, None));
        // JSON quebrado em `escopos` vira "nada": falhar fechado é melhor que liberar tudo.
        let escopos = if quem.via_cookie {
            None
        } else {
            match escopos {
                None => None,
                Some(b) => Some(match serde_json::from_str::<Vec<String>>(&b) {
                    Ok(v) if v.iter().any(|e| e == "*") => return Ok(Perfil::novo(nome, None, lista_json(espacos))),
                    Ok(v) => v.into_iter().collect(),
                    Err(_) => HashSet::new(),
                }),
            }
        };
        Ok(Perfil::novo(nome, escopos, lista_json(espacos)))
    }

    fn novo(nome: String, escopos: Option<HashSet<String>>, espacos: Option<HashSet<String>>) -> Perfil {
        Perfil { nome: Some(nome), mestre: false, escopos, espacos }
    }

    pub fn tem(&self, e: Escopo) -> bool {
        self.mestre || self.escopos.as_ref().is_none_or(|s| s.contains(e.nome()))
    }

    /// Token com escopo restrito: as rotas que ainda estão no Python não o aceitam (seção 4.4).
    pub fn restrito(&self) -> bool {
        !self.mestre && self.escopos.is_some()
    }

    pub fn exigir(&self, e: Escopo) -> Resultado<()> {
        if self.tem(e) {
            Ok(())
        } else {
            Err(ErroHttp::novo(
                StatusCode::FORBIDDEN,
                "escopo_insuficiente",
                format!("Este token não tem o escopo {}.", e.nome()),
            ))
        }
    }

    fn espaco_liberado(&self, espaco: &str) -> bool {
        self.espacos.as_ref().is_none_or(|s| s.contains(espaco))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Acesso {
    Nenhum,
    Ler,
    Escrever,
}

/// Fatos sobre um canal e a relação de alguém com ele.
#[derive(Debug, Clone, Default)]
pub struct Fatos<'a> {
    pub tipo: &'a str,
    pub arquivado: bool,
    /// Papel no espaço do canal (`admin`, `membro`, `convidado`), se for membro.
    pub papel_espaco: Option<&'a str>,
    /// Papel no canal (`dono`, `membro`, `leitor`), se estiver em `canal_membro`.
    pub papel_canal: Option<&'a str>,
}

/// A regra inteira. Mestre não passa por aqui (acessa tudo).
pub fn decidir(f: &Fatos, espaco_liberado: bool) -> Acesso {
    let Some(papel_espaco) = f.papel_espaco.filter(|_| espaco_liberado) else { return Acesso::Nenhum };
    let le = match f.tipo {
        // Privado: só quem está no canal. Admin do espaço não lê (decisão 8.2); só lista e arquiva.
        "privado" => f.papel_canal.is_some(),
        // Público e reunião: membro e admin do espaço leem; convidado só se foi posto no canal.
        _ => papel_espaco != "convidado" || f.papel_canal.is_some(),
    };
    if !le {
        return Acesso::Nenhum;
    }
    if f.arquivado || f.papel_canal == Some("leitor") {
        Acesso::Ler
    } else {
        Acesso::Escrever
    }
}

/// Acesso efetivo, já cortado pelos escopos do token.
pub fn acesso_canal(con: &Connection, p: &Perfil, canal: &str) -> Resultado<Acesso> {
    let linha: Option<(String, String, bool)> = con
        .query_row("SELECT espaco, tipo, arquivado IS NOT NULL FROM canal WHERE nome=?", [canal], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()
        .map_err(erro_db)?;
    let Some((espaco, tipo, arquivado)) = linha else { return Ok(Acesso::Nenhum) };
    let bruto = if p.mestre {
        if arquivado { Acesso::Ler } else { Acesso::Escrever }
    } else {
        let Some(nome) = p.nome.as_deref() else { return Ok(Acesso::Nenhum) };
        let papel_espaco: Option<String> = con
            .query_row("SELECT papel FROM espaco_membro WHERE espaco=? AND nome=?", params![espaco, nome], |r| r.get(0))
            .optional()
            .map_err(erro_db)?;
        let papel_canal: Option<String> = con
            .query_row("SELECT papel FROM canal_membro WHERE canal=? AND nome=?", params![canal, nome], |r| r.get(0))
            .optional()
            .map_err(erro_db)?;
        let f = Fatos {
            tipo: &tipo,
            arquivado,
            papel_espaco: papel_espaco.as_deref(),
            papel_canal: papel_canal.as_deref(),
        };
        decidir(&f, p.espaco_liberado(&espaco))
    };
    Ok(match bruto {
        Acesso::Escrever if p.tem(Escopo::CanalEscrever) && p.tem(Escopo::CanalLer) => Acesso::Escrever,
        Acesso::Escrever | Acesso::Ler if p.tem(Escopo::CanalLer) => Acesso::Ler,
        _ => Acesso::Nenhum,
    })
}

/// 404 quando não pode ler (não revela que o canal privado existe); 403 quando lê mas não pode escrever.
pub fn exigir_canal(con: &Connection, p: &Perfil, canal: &str, escrever: bool) -> Resultado<()> {
    match (acesso_canal(con, p, canal)?, escrever) {
        (Acesso::Nenhum, _) => Err(ErroHttp::novo(StatusCode::NOT_FOUND, "canal_inexistente", "Canal não encontrado.")),
        (Acesso::Ler, true) => Err(ErroHttp::novo(
            StatusCode::FORBIDDEN,
            "somente_leitura",
            "Você só pode ler este canal (arquivado, papel de leitor ou token sem canal:escrever).",
        )),
        _ => Ok(()),
    }
}

/// Canais que a pessoa lê, opcionalmente de um espaço só. Uma consulta, para listagens e filtros `sala IN (...)`.
pub fn canais_legiveis(con: &Connection, p: &Perfil, espaco: Option<&str>) -> Resultado<Vec<String>> {
    if !p.tem(Escopo::CanalLer) {
        return Ok(Vec::new());
    }
    let mut st = con
        .prepare(
            "SELECT c.nome, c.espaco, c.tipo, c.arquivado IS NOT NULL, em.papel, cm.papel
               FROM canal c
               LEFT JOIN espaco_membro em ON em.espaco = c.espaco AND em.nome = ?1
               LEFT JOIN canal_membro cm ON cm.canal = c.nome AND cm.nome = ?1
              WHERE (?2 IS NULL OR c.espaco = ?2)
              ORDER BY c.nome",
        )
        .map_err(erro_db)?;
    let nome = p.nome.as_deref().unwrap_or("");
    let linhas = st
        .query_map(params![nome, espaco], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, bool>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
            ))
        })
        .map_err(erro_db)?;
    let mut saida = Vec::new();
    for l in linhas {
        let (canal, esp, tipo, arquivado, pe, pc) = l.map_err(erro_db)?;
        let pode = p.mestre || {
            let f = Fatos { tipo: &tipo, arquivado, papel_espaco: pe.as_deref(), papel_canal: pc.as_deref() };
            decidir(&f, p.espaco_liberado(&esp)) != Acesso::Nenhum
        };
        if pode {
            saida.push(canal);
        }
    }
    Ok(saida)
}

/// Papel no espaço (para gerir membros, arquivar canal privado etc.).
pub fn papel_espaco(con: &Connection, p: &Perfil, espaco: &str) -> Resultado<Option<String>> {
    if p.mestre {
        return Ok(Some("admin".to_owned()));
    }
    let Some(nome) = p.nome.as_deref().filter(|_| p.espaco_liberado(espaco)) else { return Ok(None) };
    con.query_row("SELECT papel FROM espaco_membro WHERE espaco=? AND nome=?", params![espaco, nome], |r| r.get(0))
        .optional()
        .map_err(erro_db)
}

#[cfg(test)]
mod testes {
    use super::*;
    use crate::esquema::testes::migrado;

    fn quem(nome: &str) -> Quem {
        Quem { nome: Some(nome.into()), admin: false, via_cookie: false, mestre: false }
    }

    fn perfil(con: &Connection, nome: &str) -> Perfil {
        Perfil::carregar(con, &quem(nome)).unwrap()
    }

    fn f<'a>(tipo: &'a str, pe: Option<&'a str>, pc: Option<&'a str>) -> Fatos<'a> {
        Fatos { tipo, arquivado: false, papel_espaco: pe, papel_canal: pc }
    }

    #[test]
    fn regra_publico() {
        assert_eq!(decidir(&f("publico", Some("membro"), None), true), Acesso::Escrever);
        assert_eq!(decidir(&f("publico", Some("admin"), None), true), Acesso::Escrever);
        assert_eq!(decidir(&f("publico", None, None), true), Acesso::Nenhum);
        assert_eq!(decidir(&f("publico", Some("convidado"), None), true), Acesso::Nenhum);
        assert_eq!(decidir(&f("publico", Some("convidado"), Some("membro")), true), Acesso::Escrever);
        assert_eq!(decidir(&f("reuniao", Some("membro"), None), true), Acesso::Escrever);
    }

    #[test]
    fn regra_privado_admin_nao_le() {
        assert_eq!(decidir(&f("privado", Some("admin"), None), true), Acesso::Nenhum);
        assert_eq!(decidir(&f("privado", Some("membro"), Some("membro")), true), Acesso::Escrever);
        assert_eq!(decidir(&f("privado", Some("membro"), Some("leitor")), true), Acesso::Ler);
        // Saiu do espaço: perde o canal mesmo estando em canal_membro.
        assert_eq!(decidir(&f("privado", None, Some("dono")), true), Acesso::Nenhum);
    }

    #[test]
    fn regra_arquivado_e_espaco_fora_do_token() {
        let mut a = f("publico", Some("membro"), None);
        a.arquivado = true;
        assert_eq!(decidir(&a, true), Acesso::Ler);
        assert_eq!(decidir(&f("publico", Some("membro"), None), false), Acesso::Nenhum);
    }

    #[test]
    fn no_banco_privado_some_para_quem_nao_e_membro() {
        let con = migrado();
        con.execute_batch(
            "UPDATE canal SET tipo='privado' WHERE nome='front';
             INSERT INTO canal_membro (canal, nome, papel, entrou) VALUES ('front', 'joao', 'dono', 1);",
        )
        .unwrap();
        let jose = perfil(&con, "jose"); // admin do espaço
        let joao = perfil(&con, "joao");
        assert_eq!(acesso_canal(&con, &jose, "front").unwrap(), Acesso::Nenhum);
        assert_eq!(acesso_canal(&con, &joao, "front").unwrap(), Acesso::Escrever);
        assert!(!canais_legiveis(&con, &jose, None).unwrap().contains(&"front".to_owned()));
        assert!(canais_legiveis(&con, &joao, None).unwrap().contains(&"front".to_owned()));
        let e = exigir_canal(&con, &jose, "front", false).unwrap_err();
        assert_eq!(e.status, StatusCode::NOT_FOUND);
        assert_eq!(acesso_canal(&con, &jose, "nao-existe").unwrap(), Acesso::Nenhum);
    }

    #[test]
    fn mestre_le_tudo_inclusive_privado() {
        let con = migrado();
        con.execute("UPDATE canal SET tipo='privado' WHERE nome='front'", []).unwrap();
        let m = Perfil::carregar(&con, &Quem { nome: None, admin: true, via_cookie: false, mestre: true }).unwrap();
        assert_eq!(acesso_canal(&con, &m, "front").unwrap(), Acesso::Escrever);
        assert_eq!(canais_legiveis(&con, &m, None).unwrap().len(), 4);
    }

    #[test]
    fn escopos_cortam_o_acesso() {
        let con = migrado();
        con.execute("UPDATE agente SET escopos='[\"canal:ler\"]' WHERE nome='claude-jose'", []).unwrap();
        let p = perfil(&con, "claude-jose");
        assert!(p.restrito());
        assert_eq!(acesso_canal(&con, &p, "geral").unwrap(), Acesso::Ler);
        assert_eq!(exigir_canal(&con, &p, "geral", true).unwrap_err().codigo, "somente_leitura");
        assert_eq!(p.exigir(Escopo::CanalGerir).unwrap_err().codigo, "escopo_insuficiente");

        con.execute("UPDATE agente SET escopos='[]' WHERE nome='claude-jose'", []).unwrap();
        let nada = perfil(&con, "claude-jose");
        assert_eq!(acesso_canal(&con, &nada, "geral").unwrap(), Acesso::Nenhum);
        assert!(canais_legiveis(&con, &nada, None).unwrap().is_empty());
    }

    #[test]
    fn escopo_estrela_ou_nulo_e_sem_restricao_e_json_quebrado_fecha() {
        let con = migrado();
        assert!(!perfil(&con, "joao").restrito());
        con.execute("UPDATE agente SET escopos='[\"*\"]' WHERE nome='joao'", []).unwrap();
        assert!(!perfil(&con, "joao").restrito());
        con.execute("UPDATE agente SET escopos='lixo' WHERE nome='joao'", []).unwrap();
        let p = perfil(&con, "joao");
        assert!(p.restrito());
        assert!(!p.tem(Escopo::CanalLer));
    }

    #[test]
    fn sessao_de_navegador_ignora_escopos_do_agente() {
        let con = migrado();
        con.execute("UPDATE agente SET escopos='[]' WHERE nome='joao'", []).unwrap();
        let p = Perfil::carregar(&con, &Quem { nome: Some("joao".into()), admin: false, via_cookie: true, mestre: false })
            .unwrap();
        assert!(!p.restrito());
        assert_eq!(acesso_canal(&con, &p, "geral").unwrap(), Acesso::Escrever);
    }

    #[test]
    fn token_limitado_a_outro_espaco_nao_ve_o_padrao() {
        let con = migrado();
        con.execute("UPDATE agente SET espacos='[\"jose\"]' WHERE nome='joao'", []).unwrap();
        let p = perfil(&con, "joao");
        assert_eq!(acesso_canal(&con, &p, "geral").unwrap(), Acesso::Nenhum);
        assert_eq!(papel_espaco(&con, &p, "equipe").unwrap(), None);
    }

    #[test]
    fn valida_nomes_de_escopo() {
        assert!(validar_escopos(&["canal:ler".into(), "*".into()]).is_ok());
        assert!(validar_escopos(&["canal:tudo".into()]).is_err());
    }
}
