// Roda no AudioWorklet: junta o microfone em quadros de 10 ms e passa cada um pela cadeia de voz em WebAssembly
// (código em frontend/voz). Custa 10 ms de espera, mais os 30 ms do modelo.
import { type AvisoProcessador, NOME_PROCESSADOR, type OpcoesProcessador } from "./mensagens";

// O TypeScript não traz os tipos do AudioWorkletGlobalScope.
declare class AudioWorkletProcessor {
  readonly port: MessagePort;
}
declare function registerProcessor(nome: string, classe: new (o: { processorOptions: OpcoesProcessador }) => AudioWorkletProcessor): void;

/** A interface do voz.wasm (`extern "C"` em frontend/voz/src/lib.rs). */
interface CadeiaDeVoz {
  memory: WebAssembly.Memory;
  reservar(bytes: number): number;
  criar(modelo: number, bytes: number, nivelar: number): number;
  quadro(voz: number): number;
  processar(voz: number): number;
}

const QUADRO = 480;
const MS_POR_QUADRO = 10;
/** Quanto do tempo real o tratamento pode gastar: na partida, com folga; com a chamada andando, até perto do limite. */
const CUSTO_NA_PARTIDA = 0.4;
const CUSTO_ANDANDO = 0.75;
const QUADROS_DE_AQUECIMENTO = 40;
const QUADROS_POR_MEDIDA = 500;

class ProcessadorDeVoz extends AudioWorkletProcessor {
  #cadeia: CadeiaDeVoz;
  #voz: number;
  #entrada = new Float32Array(QUADRO);
  #pronto = new Float32Array(QUADRO);
  #posicao = 0;
  #tratando = true;
  #vivo = true;
  #gasto = 0;
  #medidos = 0;

  constructor({ processorOptions: { codigo, modelo, nivel } }: { processorOptions: OpcoesProcessador }) {
    super();
    this.#cadeia = new WebAssembly.Instance(codigo).exports as unknown as CadeiaDeVoz;
    const bytes = modelo?.byteLength ?? 0;
    const endereco = this.#cadeia.reservar(bytes);
    if (modelo) new Uint8Array(this.#cadeia.memory.buffer, endereco, bytes).set(new Uint8Array(modelo));
    this.#voz = this.#cadeia.criar(endereco, bytes, Number(nivel));
    if (!this.#voz) throw new Error("O modelo de voz não abriu");
    this.port.onmessage = () => { this.#vivo = false; };
    this.#avisar(this.#aquecer() > CUSTO_NA_PARTIDA ? "lento" : "pronto");
  }

  #avisar(aviso: AvisoProcessador): void {
    this.port.postMessage(aviso);
  }

  /** Mede o custo com um chiado baixinho, que não conta como fala. A primeira metade é o navegador otimizando o código. */
  #aquecer(): number {
    let inicio = Date.now();
    for (let i = 0; i < QUADROS_DE_AQUECIMENTO; i++) {
      if (i === QUADROS_DE_AQUECIMENTO / 2) inicio = Date.now();
      this.#entrada.forEach((_, j, x) => { x[j] = (Math.random() - 0.5) * 0.003; });
      this.#tratar();
    }
    this.#entrada.fill(0);
    this.#pronto.fill(0);
    return (Date.now() - inicio) / (QUADROS_DE_AQUECIMENTO / 2) / MS_POR_QUADRO;
  }

  /** `#entrada` → `#pronto`. A memória do WebAssembly pode mudar de lugar ao crescer: a janela é refeita a cada vez. */
  #tratar(): void {
    const quadro = () => new Float32Array(this.#cadeia.memory.buffer, this.#cadeia.quadro(this.#voz), QUADRO);
    quadro().set(this.#entrada);
    if (!this.#cadeia.processar(this.#voz)) throw new Error("O tratamento da voz falhou");
    this.#pronto.set(quadro());
  }

  #quadroCheio(): void {
    if (!this.#tratando) {
      this.#pronto.set(this.#entrada);
      return;
    }
    const inicio = Date.now();
    try {
      this.#tratar();
    } catch {
      // Melhor a voz crua do que o silêncio, até a página trocar a captura.
      this.#tratando = false;
      this.#pronto.set(this.#entrada);
      this.#avisar("falhou");
      return;
    }
    // O relógio aqui só marca milissegundos inteiros; na soma de 5 s o erro some.
    this.#gasto += Date.now() - inicio;
    if (++this.#medidos < QUADROS_POR_MEDIDA) return;
    if (this.#gasto / QUADROS_POR_MEDIDA / MS_POR_QUADRO > CUSTO_ANDANDO) this.#avisar("lento");
    this.#gasto = 0;
    this.#medidos = 0;
  }

  process([entrada]: Float32Array[][], [saida]: Float32Array[][]): boolean {
    const microfone = entrada?.[0];
    const destino = saida?.[0];
    if (!destino) return this.#vivo;
    for (let i = 0; i < destino.length; i++) {
      destino[i] = this.#pronto[this.#posicao] ?? 0;
      this.#entrada[this.#posicao] = microfone?.[i] ?? 0;
      if (++this.#posicao === QUADRO) {
        this.#posicao = 0;
        this.#quadroCheio();
      }
    }
    return this.#vivo;
  }
}

registerProcessor(NOME_PROCESSADOR, ProcessadorDeVoz);
