import { chamadaNativa, desktop } from "@/shared/lib/desktop";
import { gravar, ler } from "@/shared/lib/armazenamento";
import type { Entrada } from "./api";
import { urlLiveKit } from "./api";
import type { Fase, PessoaNaChamada } from "./estado";
import { ajustesVoz, modoSom, PRESETS_CAMERA, PRESETS_TELA, type QualidadeCamera, type QualidadeTela } from "./qualidade";
import { type VolumePessoa, volumeVoz } from "./volumes";

// A chamada feita pelo app de computador (frontend/desktop/src/chamada), onde o webview não tem WebRTC. O app conecta,
// captura e toca o som; daqui saem os comandos, e de lá vêm o estado e os quadros de vídeo.

type FalhaNativa = "conexao" | "microfone" | "camera" | "tela" | "fora_da_chamada";
const FALHAS: readonly unknown[] = ["conexao", "microfone", "camera", "tela", "fora_da_chamada"] satisfies FalhaNativa[];
export const ehFalhaNativa = (e: unknown): e is FalhaNativa => FALHAS.includes(e);

interface ImagemNativa {
  identidade: string;
  nome: string;
  trilha: string;
}

export interface RetratoNativo {
  fase: Exclude<Fase, "conectando">;
  sala: string | null;
  /** Por que acabou, quando não foi a pessoa que saiu. */
  fim: "outro_aparelho" | "caiu" | null;
  pessoas: PessoaNaChamada[];
  microfone: boolean;
  /** O computador não acompanhou o filtro completo da voz. */
  vozBasica: boolean;
  camera: boolean;
  compartilhando: boolean;
  telas: ImagemNativa[];
  cameras: ImagemNativa[];
  metadados: string;
}

function chamar<T = void>(comando: string, args?: Record<string, unknown>): Promise<T> {
  const ponte = desktop();
  return ponte ? ponte.chamar<T>(comando, args) : Promise.reject(new Error("fora do app"));
}

/** Um vídeo que o app recebe. Pede um quadro por vez e só pede outro depois de desenhar: não acumula atraso. */
export class TrilhaNativa {
  readonly id: string;
  constructor(id: string) { this.id = id; }

  /** Desenha no canvas até o sinal abortar ou o vídeo acabar. */
  async desenhar(canvas: HTMLCanvasElement, sinal: AbortSignal): Promise<void> {
    const ctx = canvas.getContext("2d", { alpha: false });
    if (!ctx) return;
    let visto = 0;
    while (!sinal.aborted) {
      // Escondido (a versão de celular do palco, uma aba minimizada): não gasta rede nem CPU.
      if (canvas.clientWidth === 0 || document.hidden) { await new Promise((r) => setTimeout(r, ESCONDIDO_MS)); continue; }
      const escala = window.devicePixelRatio || 1;
      const lugar = {
        largura: Math.ceil(canvas.clientWidth * escala), altura: Math.ceil(canvas.clientHeight * escala),
        cobrir: getComputedStyle(canvas).objectFit === "cover",
      };
      let quadro: ArrayBuffer;
      try {
        quadro = await chamar<ArrayBuffer>("chamada_quadro", { trilha: this.id, visto, lugar });
      } catch {
        return; // o vídeo acabou; o próximo estado tira o quadro da tela
      }
      if (quadro.byteLength <= CABECALHO) continue;
      const dados = new DataView(quadro);
      visto = dados.getUint32(0, true);
      const giro = dados.getUint16(4, true);
      const imagem = await createImageBitmap(new Blob([new Uint8Array(quadro, CABECALHO)], { type: "image/jpeg" })).catch(() => null);
      if (!imagem) continue;
      if (!sinal.aborted) pintar(ctx, imagem, giro);
      imagem.close();
    }
  }
}

const ESCONDIDO_MS = 400;
/** Número do quadro (u32) e giro em graus (u16), antes do JPEG. */
const CABECALHO = 6;

/** Celular em pé manda a imagem deitada e diz quanto girar. */
function pintar(ctx: CanvasRenderingContext2D, imagem: ImageBitmap, giro: number): void {
  const deitado = giro % 180 !== 0;
  const [l, a] = deitado ? [imagem.height, imagem.width] : [imagem.width, imagem.height];
  const { canvas } = ctx;
  if (canvas.width !== l || canvas.height !== a) { canvas.width = l; canvas.height = a; }
  ctx.setTransform(1, 0, 0, 1, l / 2, a / 2);
  ctx.rotate((giro * Math.PI) / 180);
  ctx.drawImage(imagem, -imagem.width / 2, -imagem.height / 2);
}

// A mesma trilha precisa ser o mesmo objeto a cada estado, senão o React remonta o vídeo.
const trilhas = new Map<string, TrilhaNativa>();
export function trilhasDe(r: RetratoNativo): { telas: { identidade: string; nome: string; trilha: TrilhaNativa }[]; cameras: { identidade: string; nome: string; trilha: TrilhaNativa }[] } {
  const vivas = new Set([...r.telas, ...r.cameras].map((x) => x.trilha));
  for (const id of trilhas.keys()) if (!vivas.has(id)) trilhas.delete(id);
  const com = ({ trilha: id, ...resto }: ImagemNativa) => {
    const trilha = trilhas.get(id) ?? new TrilhaNativa(id);
    trilhas.set(id, trilha);
    return { ...resto, trilha };
  };
  return { telas: r.telas.map(com), cameras: r.cameras.map(com) };
}

const paraOApp = (v: VolumePessoa) => ({ voz: volumeVoz(v), tela: v.tela });

export const entrarNativa = (canal: string, entrada: Entrada, volumes: Record<string, VolumePessoa>): Promise<void> =>
  chamar("chamada_entrar", {
    entrada: {
      canal, url: urlLiveKit(entrada.url), token: entrada.token,
      volumes: Object.fromEntries(Object.entries(volumes).map(([id, v]) => [id, paraOApp(v)])),
    },
  });
export const sairNativa = (): Promise<void> => chamar("chamada_sair");
export const microfoneNativo = (ligar: boolean): Promise<void> => chamar("chamada_microfone", { ligar, modo: modoSom(), ajustes: ajustesVoz() });
export const cameraNativa = (q: QualidadeCamera | null): Promise<void> => chamar("chamada_camera", { preset: q && PRESETS_CAMERA[q] });
export const telaNativa = (q: QualidadeTela | null): Promise<void> =>
  chamar("chamada_tela", { preset: q && PRESETS_TELA[q], texto: q !== null && PRESETS_TELA[q].dica === "text", som: somDoComputador() });
export const volumeNativo = (identidade: string, v: VolumePessoa): Promise<void> => chamar("chamada_volume", { identidade, volume: paraOApp(v) });

/** Acompanha a chamada do app; começa pelo estado atual, porque ela sobrevive a recarregar a página. */
export function acompanharNativa(aoMudar: (r: RetratoNativo) => void): void {
  if (!chamadaNativa()) return;
  desktop()?.ouvir<RetratoNativo>("chamada", aoMudar);
  void chamar<RetratoNativo>("chamada_estado").then((r) => { if (r.fase !== "ociosa") aoMudar(r); }).catch(() => undefined);
}

// Som do computador junto com a tela: desligado até a pessoa pedir, porque leva o som de todos os programas.
const CHAVE_SOM = "relay-chamada-som-do-computador";
export const somDoComputador = (): boolean => ler(CHAVE_SOM) === "1";
export const gravarSomDoComputador = (ligado: boolean): void => gravar(CHAVE_SOM, ligado ? "1" : null);
