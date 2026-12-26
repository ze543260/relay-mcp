import type { AudioProcessorOptions, Track, TrackProcessor } from "livekit-client";
import { type AjustesVoz, type AvisoProcessador, NOME_PROCESSADOR, type OpcoesProcessador } from "./mensagens";
import urlModelo from "./modelo.bin?url";
import urlProcessador from "./processador.ts?worker&url";
import urlCodigo from "./voz.bin?url";

// Trata a voz antes de ela sair do navegador: tira o ruído e nivela o volume. São ~11 MB, baixados do próprio relay na
// primeira chamada e guardados pelo navegador. Se algo aqui falhar, quem chama volta aos filtros do navegador.

const TAXA = 48_000;
/** Folga do áudio, em segundos: o modelo gasta o tempo dele de uma vez, a cada 10 ms. */
const FOLGA = 0.02;
const ESPERA_CONTEXTO = 1_500;
const ESPERA_PARTIDA = 10_000;

/** Baixa uma vez só; se falhar, a próxima chamada tenta de novo. */
function umaVez<T>(buscar: () => Promise<T>): () => Promise<T> {
  let guardado: Promise<T> | null = null;
  return () => (guardado ??= buscar().catch((e: unknown) => { guardado = null; throw e; }));
}

async function baixar(url: string): Promise<Response> {
  const r = await fetch(url);
  if (!r.ok) throw new Error(`${url}: ${r.status}`);
  return r;
}

const codigo = umaVez(async () => {
  const comprimido = (await baixar(urlCodigo)).body;
  if (!comprimido) throw new Error(`${urlCodigo}: vazio`);
  return WebAssembly.compile(await new Response(comprimido.pipeThrough(new DecompressionStream("gzip"))).arrayBuffer());
});
const modelo = umaVez(async () => (await baixar(urlModelo)).arrayBuffer());

async function opcoes(a: AjustesVoz): Promise<OpcoesProcessador> {
  const [c, m] = await Promise.all([codigo(), a.ruido ? modelo() : null]);
  return { codigo: c, modelo: m, nivel: a.nivel };
}

function prazo<T>(p: Promise<T>, ms: number, oque: string): Promise<T> {
  let relogio: ReturnType<typeof setTimeout> | undefined;
  const estouro = new Promise<never>((_, falhar) => { relogio = setTimeout(() => falhar(new Error(`${oque}: demorou demais`)), ms); });
  return Promise.race([p, estouro]).finally(() => clearTimeout(relogio));
}

class TratamentoDeVoz implements TrackProcessor<Track.Kind.Audio, AudioProcessorOptions> {
  readonly name = NOME_PROCESSADOR;
  processedTrack?: MediaStreamTrack;
  #opcoes: OpcoesProcessador;
  #aoFalhar: () => void;
  #contexto: AudioContext | null = null;
  #no: AudioWorkletNode | null = null;
  #microfone: MediaStreamAudioSourceNode | null = null;
  #saida: MediaStreamAudioDestinationNode | null = null;

  constructor(o: OpcoesProcessador, aoFalhar: () => void) {
    this.#opcoes = o;
    this.#aoFalhar = aoFalhar;
  }

  // Contexto próprio, e não o da sala: o modelo só entende 48 kHz e quer mais folga do que o som que se ouve.
  init = async ({ track }: AudioProcessorOptions): Promise<void> => {
    try {
      const contexto = new AudioContext({ sampleRate: TAXA, latencyHint: FOLGA });
      this.#contexto = contexto;
      // Parado, ele mandaria silêncio no lugar da voz.
      await prazo(contexto.resume(), ESPERA_CONTEXTO, "áudio");
      await contexto.audioWorklet.addModule(urlProcessador);
      const no = new AudioWorkletNode(contexto, NOME_PROCESSADOR, {
        numberOfInputs: 1, numberOfOutputs: 1, outputChannelCount: [1], channelCount: 1, channelCountMode: "explicit", processorOptions: this.#opcoes,
      });
      this.#no = no;
      await prazo(this.#partida(no), ESPERA_PARTIDA, "tratamento de voz");
      // Uma ligação no telefone, por exemplo, suspende o contexto; ele precisa voltar sozinho.
      contexto.addEventListener("statechange", () => {
        if (contexto.state !== "running" && contexto.state !== "closed") void contexto.resume().catch(() => {});
      });
      this.#ligar(track);
    } catch (e) {
      await this.destroy();
      throw e;
    }
  };

  /** Trocou de microfone, ou ele foi reaberto. */
  restart = async ({ track }: AudioProcessorOptions): Promise<void> => this.#ligar(track);

  destroy = async (): Promise<void> => {
    this.#microfone?.disconnect();
    if (this.#no) {
      this.#no.port.onmessage = null;
      this.#no.onprocessorerror = null;
      this.#no.port.postMessage("fim");
      this.#no.disconnect();
    }
    this.processedTrack?.stop();
    const contexto = this.#contexto;
    this.#contexto = this.#no = this.#microfone = this.#saida = null;
    if (contexto && contexto.state !== "closed") await contexto.close();
  };

  /** Espera o "pronto"; dali em diante, qualquer aviso é problema. */
  #partida(no: AudioWorkletNode): Promise<void> {
    return new Promise((pronto, falhar) => {
      no.onprocessorerror = () => falhar(new Error("o processador de voz parou"));
      no.port.onmessage = ({ data }: MessageEvent<AvisoProcessador>) => {
        if (data !== "pronto") { falhar(new Error(`tratamento de voz: ${data}`)); return; }
        no.onprocessorerror = no.port.onmessage = () => this.#aoFalhar();
        pronto();
      };
    });
  }

  #ligar(trilha: MediaStreamTrack): void {
    if (!this.#contexto || !this.#no) throw new Error("tratamento de voz já encerrado");
    this.#microfone?.disconnect();
    this.#microfone = this.#contexto.createMediaStreamSource(new MediaStream([trilha]));
    this.#microfone.connect(this.#no);
    if (this.processedTrack?.readyState === "live") return;
    if (this.#saida) this.#no.disconnect(this.#saida);
    this.#saida = new MediaStreamAudioDestinationNode(this.#contexto, { channelCount: 1 });
    this.#no.connect(this.#saida);
    this.processedTrack = this.#saida.stream.getAudioTracks()[0];
  }
}

/** `aoFalhar`: o tratamento parou no meio da chamada (aparelho lento, erro no modelo). */
export async function prepararTratamento(a: AjustesVoz, aoFalhar: () => void): Promise<TratamentoDeVoz> {
  return new TratamentoDeVoz(await opcoes(a), aoFalhar);
}
