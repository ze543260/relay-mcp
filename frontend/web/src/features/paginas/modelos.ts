import { BookCheckIcon, ClipboardListIcon, FileIcon, FileTextIcon, GavelIcon, SirenIcon, type LucideIcon } from "lucide-react";
import { textos } from "@/shared/lib/textos";

export const MODELOS = ["branco", "adr", "spec", "runbook", "postmortem", "ata"] as const;
export type Modelo = (typeof MODELOS)[number];

export const ICONES_MODELO: Record<Modelo, LucideIcon> = {
  branco: FileIcon, adr: GavelIcon, spec: FileTextIcon, runbook: BookCheckIcon, postmortem: SirenIcon, ata: ClipboardListIcon,
};

const hoje = (): string => new Date().toLocaleDateString("sv-SE");

/** Conteúdo inicial de cada modelo. O servidor não aceita conteúdo vazio: "Em branco" leva o título. */
export function conteudoDoModelo(modelo: Modelo, titulo: string, autor: string): string {
  const topo = `# ${titulo}\n\n`;
  const meta = `> ${autor} · ${hoje()}\n\n`;
  switch (modelo) {
    case "branco":
      return topo;
    case "adr":
      return `${topo}${meta}**Status:** proposta\n\n## Contexto\n\nQue problema ou força leva a esta decisão?\n\n## Decisão\n\nO que foi decidido, em uma ou duas frases.\n\n## Alternativas consideradas\n\n- **Opção A:** prós e contras\n- **Opção B:** prós e contras\n\n## Consequências\n\nO que fica mais fácil, o que fica mais difícil e o que precisa ser feito.\n\n## Relacionadas\n\n- [[Outra página]]\n`;
    case "spec":
      return `${topo}${meta}## Problema\n\nQuem sofre com o quê, hoje.\n\n## Objetivo\n\nComo saber que deu certo (métrica ou comportamento).\n\n## Escopo\n\n**Dentro:**\n\n- \n\n**Fora:**\n\n- \n\n## Requisitos\n\n- [ ] \n\n## Desenho\n\nComo funciona. Diagramas podem ir num artefato Mermaid ligado aqui.\n\n## Riscos e perguntas abertas\n\n- \n`;
    case "runbook":
      return `${topo}${meta}## Quando usar\n\nAlerta, sintoma ou pedido que leva a este runbook.\n\n## Diagnóstico\n\n1. \n\n## Passos\n\n1. \n\n## Como voltar atrás\n\n1. \n\n## Quem acionar\n\n- \n`;
    case "postmortem":
      return `${topo}${meta}**Severidade:** \n**Duração:** \n\n## Resumo\n\nO que aconteceu, em três frases.\n\n## Impacto\n\nQuem foi afetado e quanto.\n\n## Linha do tempo\n\n| Hora | O quê |\n|---|---|\n| | |\n\n## Causa raiz\n\n## O que funcionou\n\n## Ações\n\n- [ ] \n`;
    case "ata":
      return `${topo}${meta}## Participantes\n\n- \n\n## Pauta\n\n1. \n\n## Decisões\n\n- \n\n## Próximos passos\n\n- [ ] @responsavel: \n`;
  }
}

export const nomeDoModelo = (m: Modelo): string => textos.paginas.modelosNomes[m];
