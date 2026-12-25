import type { Artefato } from "@/features/artefatos/api";

/** Página = artefato Markdown que não foi arquivado. */
export const ehPagina = (a: Artefato): boolean => a.tipo === "markdown" && a.estado !== "arquivado";

// [[Título]], [[Título|texto]] ou [[artefato:12]] (o marcador que o servidor já usa nas mensagens).
const WIKILINK = /\[\[([^\]|\n]{1,120})(?:\|([^\]\n]{1,120}))?\]\]/g;

const chaveTitulo = (s: string): string => s.normalize("NFD").replace(/\p{M}/gu, "").trim().toLowerCase().replace(/\s+/g, " ");

export interface Indice {
  porId: ReadonlyMap<number, Artefato>;
  porTitulo: ReadonlyMap<string, Artefato>;
}

/** Títulos repetidos em canais diferentes: vale o editado por último (o mais provável de ser o citado). */
export function indexar(paginas: readonly Artefato[]): Indice {
  const porTitulo = new Map<string, Artefato>();
  for (const p of [...paginas].sort((a, b) => Date.parse(a.atualizado_em) - Date.parse(b.atualizado_em))) porTitulo.set(chaveTitulo(p.titulo), p);
  return { porId: new Map(paginas.map((p) => [p.id, p])), porTitulo };
}

export function resolver(alvo: string, indice: Indice): Artefato | undefined {
  const marcador = /^artefato:(\d+)$/.exec(alvo.trim());
  return marcador ? indice.porId.get(Number(marcador[1])) : indice.porTitulo.get(chaveTitulo(alvo));
}

/** Ids das páginas que o texto cita, sem repetir e sem a própria. */
export function linksDe(conteudo: string, indice: Indice, proprio?: number): number[] {
  const ids = new Set<number>();
  for (const m of conteudo.matchAll(WIKILINK)) {
    const alvo = resolver(m[1] ?? "", indice);
    if (alvo && alvo.id !== proprio) ids.add(alvo.id);
  }
  return [...ids];
}

/** Prévia em texto puro: [[artefato:1]] some, [[Título|texto]] vira texto e [[Título]] vira Título. */
export const semWikilinks = (texto: string): string =>
  texto.replace(WIKILINK, (_, alvo: string, rotulo?: string) => (rotulo ?? (/^artefato:\d+$/.test(alvo.trim()) ? "" : alvo))).replace(/ {2,}/g, " ");

/** O título já está no cabeçalho da página: um `# Título` igual no começo do conteúdo não se repete. */
export function semTituloRepetido(conteudo: string, titulo: string): string {
  const m = /^\s*#[ \t]+(.+?)[ \t]*#*[ \t]*(?:\n|$)/.exec(conteudo);
  return m && chaveTitulo(m[1] ?? "") === chaveTitulo(titulo) ? conteudo.slice(m[0].length) : conteudo;
}

/** Link interno de uma página (usado no Markdown e no "copiar link"). */
export const hrefPagina = (id: number): string => `/paginas?id=${id}`;

/**
 * Troca os wikilinks por links Markdown comuns, fora de blocos de código.
 * O que não resolve vira texto em itálico, para quem lê ver que falta a página.
 */
export function comLinks(conteudo: string, indice: Indice): string {
  return conteudo.split(/(```[\s\S]*?```|`[^`\n]*`)/g).map((trecho, i) => (i % 2 === 1 ? trecho : trecho.replace(WIKILINK, (_, alvo: string, texto?: string) => {
    const p = resolver(alvo, indice);
    const rotulo = (texto ?? p?.titulo ?? alvo).replace(/[[\]]/g, "");
    return p ? `[${rotulo}](${hrefPagina(p.id)})` : `*${rotulo}*`;
  }))).join("");
}

export interface Secao {
  nivel: 2 | 3;
  texto: string;
}

/** Compara o texto de um título renderizado com o do sumário (o Markdown não gera âncoras). */
export const mesmoTitulo = (a: string, b: string): boolean => chaveTitulo(a) === chaveTitulo(b);

/** Sumário (## e ###), fora de blocos de código. */
export function sumario(conteudo: string): Secao[] {
  const semCodigo = conteudo.replace(/```[\s\S]*?```/g, "");
  return [...semCodigo.matchAll(/^(#{2,3})\s+(.+?)\s*#*\s*$/gm)].map((m) => {
    const texto = (m[2] ?? "").replace(/[*_`[\]]/g, "").trim();
    return { nivel: (m[1]?.length === 2 ? 2 : 3) as 2 | 3, texto };
  });
}
