import type { ReactNode } from "react";
import { Avatar, AvatarFallback } from "@/components/ui/avatar";
import { FotoPerfil } from "@/features/perfil/FotoPerfil";
import { cn } from "@/lib/utils";
import { siglaDe } from "@/shared/lib/formato";
import { useIdentidade } from "./identidade";

/**
 * Gente = quadrado cheio; agente = círculo vazado. A cor é sempre a da pessoa: o agente usa a de quem responde por ele,
 * então dá para ver de quem ele é sem ler o nome.
 */
export function AvatarPessoa({ nome, tamanho = 36, className, title, children }: {
  nome: string; tamanho?: number; className?: string; title?: string; children?: ReactNode;
}) {
  const { ia, cor } = useIdentidade(nome);
  const forma = ia ? "rounded-full" : "rounded-[25%]";
  return (
    <Avatar aria-hidden={title ? undefined : true} title={title} className={cn("after:hidden", forma, className)} style={{ width: tamanho, height: tamanho }}>
      <FotoPerfil nome={nome} className={forma} />
      <AvatarFallback className={cn("font-semibold", forma, ia && "border-2 bg-card")}
        style={{ fontSize: Math.max(9, Math.round(tamanho / 3)), ...(ia ? { borderColor: cor, color: cor } : { background: cor, color: "var(--agente-texto)" }) }}>
        {siglaDe(nome)}
      </AvatarFallback>
      {children}
    </Avatar>
  );
}
