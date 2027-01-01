//! O participante "Transcrição": entra na chamada, grava as falas de cada microfone e sai.
//!
//! Quem manda são os metadados da sala, que o servidor do relay muda quando alguém liga ou desliga a transcrição: sem a
//! marca, nada é gravado.
//!
//! Com agente acompanhando (`transcricao.acompanham` nos metadados), cada fala também é transcrita assim que fecha e vai
//! para `POST /chamadas/{sala}/falas` no relay, onde o agente a lê. A ata do fim sai do mesmo jeito.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use livekit::prelude::*;
use livekit::webrtc::audio_stream::native::{NativeAudioStream, NativeAudioStreamOptions};
use livekit_api::access_token::{AccessToken, VideoGrants};
use serde_json::{json, Value};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tokio::sync::watch;
use tokio_stream::{StreamExt, StreamMap};
use tracing::{error, info};

use crate::ata::{Faixa, Registro};
use crate::corte::{Cortador, Trecho, TAXA};
use crate::whisper::limpar;
use crate::{agora, caractere_simples, Escriba, Resultado};

/// Como o escriba entra na chamada; para as pessoas ele aparece como "Transcrição".
const IDENTIDADE: &str = "transcricao";

/// Fica na chamada até desligarem a transcrição, a chamada acabar ou o serviço parar.
pub async fn participar(escriba: &Escriba, sala: &str) -> Resultado<()> {
    let mut parar = escriba.parar.subscribe();
    let inicio = agora();
    let permissoes = VideoGrants {
        room_join: true,
        room: sala.to_owned(),
        can_subscribe: Some(true),
        can_publish: Some(false),
        can_publish_data: Some(true),
        ..Default::default()
    };
    let token = AccessToken::with_api_key(&escriba.chave, &escriba.segredo)
        .with_identity(IDENTIDADE)
        .with_name("Transcrição")
        .with_grants(permissoes)
        .to_jwt()?;
    let mut opcoes = RoomOptions::default();
    opcoes.auto_subscribe = false;
    let (chamada, eventos) = Room::connect(&escriba.livekit, &token, opcoes).await?;
    let gravou = gravar(escriba, sala, inicio, &chamada, eventos, &mut parar).await;
    // À parte, porque demora: quem religar a transcrição agora já ganha outra sessão. O serviço espera por `parar`.
    tokio::spawn(async move {
        let _ = chamada.close().await;
        drop(parar);
    });
    gravou
}

async fn gravar(
    escriba: &Escriba, sala: &str, inicio: f64, chamada: &Room, mut eventos: UnboundedReceiver<RoomEvent>,
    parar: &mut watch::Receiver<bool>,
) -> Resultado<()> {
    if let Some(motivo) = motivo_para_sair(chamada) {
        info!("{sala}: saiu sem gravar: {motivo}");
        return Ok(());
    }
    let ligada_por = quem_ligou(&chamada.metadata()).unwrap_or_default();
    info!("{sala}: gravando (ligada por {ligada_por})");
    let registro = Registro { sala: sala.to_owned(), inicio, fim: None, ligada_por, faixas: Vec::new() };
    let mut gravacao = Gravacao::nova(&escriba.dados, registro)?;
    let (ao_vivo, falas) = mpsc::unbounded_channel();
    gravacao.ao_vivo = acompanhada(&chamada.metadata()).then(|| ao_vivo.clone());
    let (fim, acabou) = watch::channel(false);
    let mut audios = StreamMap::new();
    ouvir_todos(chamada);
    let gravar = async {
    let motivo = loop {
        tokio::select! {
            // Nesta ordem: desligada a transcrição, o áudio que ainda não foi lido fica de fora.
            biased;
            _ = parar.wait_for(|parar| *parar) => break "o serviço vai parar",
            evento = eventos.recv() => {
                match evento {
                    Some(RoomEvent::TrackPublished { publication, .. }) => ouvir(&publication),
                    Some(RoomEvent::TrackSubscribed { track: RemoteTrack::Audio(faixa), publication, participant }) => {
                        // Zero é fila sem limite: com a máquina ocupada, o áudio atrasa em vez de se perder.
                        let fila = NativeAudioStreamOptions { queue_size_frames: Some(0) };
                        let audio = NativeAudioStream::with_options(faixa.rtc_track(), TAXA as i32, 1, fila);
                        audios.insert(publication.sid(), audio);
                        gravacao.abrir(publication.sid(), &participant, escriba.limiar);
                    }
                    Some(RoomEvent::TrackUnsubscribed { publication, .. }) => {
                        audios.remove(&publication.sid());
                        gravacao.fechar(&publication.sid());
                    }
                    // Quando a conexão é refeita do zero, o que foi pedido no meio do caminho se perdeu com a antiga.
                    Some(RoomEvent::Reconnected) => ouvir_todos(chamada),
                    Some(RoomEvent::RoomMetadataChanged { metadata, .. }) => {
                        gravacao.ao_vivo = acompanhada(&metadata).then(|| ao_vivo.clone());
                    }
                    Some(RoomEvent::Disconnected { .. }) | None => break "a chamada acabou",
                    Some(_) => {}
                }
                if let Some(motivo) = motivo_para_sair(chamada) {
                    break motivo;
                }
            }
            Some((sid, quadro)) = audios.next() => gravacao.escrever(&sid, &quadro.data),
        }
    };
    info!("{sala}: {motivo}");
    let _ = fim.send(true);
    gravacao.ao_vivo = None;
    escriba.fila.acrescentar(gravacao.encerrar());
    };
    tokio::join!(gravar, narrar(escriba, sala, falas, acabou));
    Ok(())
}

/// Algum agente acompanha a chamada: as falas saem ao vivo.
fn acompanhada(metadados: &str) -> bool {
    serde_json::from_str::<Value>(metadados)
        .ok()
        .and_then(|d| d.pointer("/transcricao/acompanham").and_then(Value::as_array).map(|a| !a.is_empty()))
        .unwrap_or(false)
}

/// Transcreve cada fala fechada, uma de cada vez, e manda ao relay. Para quando a gravação acaba: o que ficou na fila
/// entra só na ata.
async fn narrar(escriba: &Escriba, sala: &str, mut falas: UnboundedReceiver<(Faixa, PathBuf)>, mut acabou: watch::Receiver<bool>) {
    let rota = format!("/chamadas/{sala}/falas");
    loop {
        let (faixa, wav) = tokio::select! {
            biased;
            _ = acabou.wait_for(|a| *a) => return,
            fala = falas.recv() => match fala { Some(f) => f, None => return },
        };
        let texto = match escriba.motor.transcrever(std::slice::from_ref(&wav)).await {
            Ok(t) => t.segmentos.into_iter().flatten().map(|s| s.texto).collect::<Vec<_>>().join(" "),
            Err(e) => {
                error!("{sala}: fala ao vivo não transcrita: {e}");
                continue;
            }
        };
        let Some(texto) = limpar(&texto) else { continue };
        let corpo = json!({ "quem": faixa.identidade, "nome": faixa.nome, "texto": texto, "inicio": faixa.inicio });
        if let Err(e) = escriba.postar(&rota, corpo).await {
            error!("{sala}: fala ao vivo não chegou ao relay: {e}");
        }
    }
}

fn ouvir_todos(chamada: &Room) {
    for pessoa in chamada.remote_participants().into_values() {
        pessoa.track_publications().values().for_each(ouvir);
    }
}

/// Só microfone: o som de uma tela compartilhada não é fala de quem compartilha.
fn ouvir(publicacao: &RemoteTrackPublication) {
    if publicacao.source() == TrackSource::Microphone {
        publicacao.set_subscribed(true);
    }
}

fn motivo_para_sair(chamada: &Room) -> Option<&'static str> {
    if quem_ligou(&chamada.metadata()).is_none() {
        return Some("a transcrição está desligada");
    }
    // Numa reconexão a lista de participantes fica vazia por um instante, com todos ainda na chamada.
    let conectado = chamada.connection_state() == ConnectionState::Connected;
    let sozinho = chamada.remote_participants().keys().all(|identidade| identidade.as_str() == IDENTIDADE);
    (conectado && sozinho).then_some("não há mais ninguém na chamada")
}

/// Quem ligou a transcrição, pelos metadados da sala; `None` com ela desligada.
fn quem_ligou(metadados: &str) -> Option<String> {
    let dados: Value = serde_json::from_str(metadados).ok()?;
    let transcricao = dados.get("transcricao")?.as_object().filter(|t| !t.is_empty())?;
    Some(transcricao.get("por").and_then(Value::as_str).unwrap_or_default().to_owned())
}

struct Microfone {
    identidade: String,
    nome: String,
    cortador: Cortador,
    /// Os arquivos deste microfone são `{prefixo}-{trecho}.wav`.
    prefixo: String,
    trechos: usize,
}

/// O que já foi gravado da chamada, em disco a cada trecho: numa queda, perde-se só a fala que estava aberta.
struct Gravacao {
    pasta: PathBuf,
    registro: Registro,
    microfones: HashMap<TrackSid, Microfone>,
    /// Quantos microfones já abriram, para os arquivos de um não tomarem o nome dos de outro.
    abertos: usize,
    /// Com agente acompanhando: cada trecho gravado vai para `narrar`.
    ao_vivo: Option<UnboundedSender<(Faixa, PathBuf)>>,
}

impl Gravacao {
    fn nova(dados: &Path, registro: Registro) -> Resultado<Self> {
        let Registro { sala, inicio, .. } = &registro;
        let pasta = dados.join(format!("{sala}-{}-{:06x}", inicio.floor(), (inicio.fract() * 1e6) as u32));
        fs::create_dir(&pasta)?;
        registro.gravar(&pasta)?;
        Ok(Self { pasta, registro, microfones: HashMap::new(), abertos: 0, ao_vivo: None })
    }

    fn abrir(&mut self, sid: TrackSid, pessoa: &RemoteParticipant, limiar: f64) {
        let identidade = pessoa.identity().to_string();
        let nome = Some(pessoa.name()).filter(|n| !n.is_empty()).unwrap_or_else(|| identidade.clone());
        let prefixo = format!("{:02}-{}", self.abertos, identidade.replace(|c| !caractere_simples(c), "_"));
        self.abertos += 1;
        self.microfones.insert(sid, Microfone { identidade, nome, cortador: Cortador::novo(limiar), prefixo, trechos: 0 });
    }

    fn escrever(&mut self, sid: &TrackSid, pcm: &[i16]) {
        let Some(microfone) = self.microfones.get_mut(sid) else { return };
        if let Some(trecho) = microfone.cortador.escrever(pcm, agora()) {
            let faixa = microfone.faixa(&trecho);
            self.guardar(faixa, &trecho);
        }
    }

    fn fechar(&mut self, sid: &TrackSid) {
        let Some(mut microfone) = self.microfones.remove(sid) else { return };
        if let Some(trecho) = microfone.cortador.fechar() {
            self.guardar(microfone.faixa(&trecho), &trecho);
        }
    }

    fn guardar(&mut self, faixa: Faixa, trecho: &Trecho) {
        if let Err(e) = trecho.gravar(&self.pasta.join(&faixa.arquivo)) {
            error!("{}: um trecho se perdeu: {e}", self.registro.sala);
            return;
        }
        if let Some(ao_vivo) = &self.ao_vivo {
            let _ = ao_vivo.send((faixa.clone(), self.pasta.join(&faixa.arquivo)));
        }
        self.registro.faixas.push(faixa);
        self.salvar();
    }

    fn salvar(&self) {
        if let Err(e) = self.registro.gravar(&self.pasta) {
            error!("{}: não deu para atualizar o registro: {e}", self.registro.sala);
        }
    }

    /// Devolve a pasta, pronta para a fila.
    fn encerrar(mut self) -> PathBuf {
        for sid in self.microfones.keys().cloned().collect::<Vec<_>>() {
            self.fechar(&sid);
        }
        self.registro.fim = Some(agora());
        self.salvar();
        self.pasta
    }
}

impl Microfone {
    fn faixa(&mut self, trecho: &Trecho) -> Faixa {
        let arquivo = format!("{}-{:05}.wav", self.prefixo, self.trechos);
        self.trechos += 1;
        Faixa { arquivo, identidade: self.identidade.clone(), nome: self.nome.clone(), inicio: trecho.inicio }
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn metadados_da_sala() {
        let ligada = r#"{"transcricao": {"por": "José", "desde": 1797685200.5}}"#;
        assert_eq!(quem_ligou(ligada).as_deref(), Some("José"));
        assert_eq!(quem_ligou(r#"{"transcricao": {"desde": 1}}"#).as_deref(), Some(""));
        for desligada in ["", "{}", "null", "[]", r#"{"transcricao": null}"#, r#"{"transcricao": {}}"#] {
            assert_eq!(quem_ligou(desligada), None, "{desligada}");
        }
    }
}
