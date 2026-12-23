import type { ReactNode } from "react";
import { useSessao } from "@/features/auth/sessao";
import { AvatarPessoa } from "@/features/identidade/AvatarPessoa";
import { MenuUsuario } from "@/features/salas/MenuUsuario";
import { cn } from "@/lib/utils";
import { textos } from "@/shared/lib/textos";

interface Props {
  titulo: string;
  descricao?: string;
  /** Ações à direita do título (desktop e celular). */
  acoes?: ReactNode;
  /** Largura máxima do conteúdo. */
  largura?: "texto" | "larga";
  children: ReactNode;
}

/** Tela de página inteira fora de um canal (Atividade, Busca): rolagem, margens e cabeçalho iguais ao Início. */
export function Pagina({ titulo, descricao, acoes, largura = "texto", children }: Props) {
  const { nome } = useSessao();
  return (
    <main className="min-h-0 flex-1 overflow-y-auto">
      <div className={cn("mx-auto grid w-full grid-cols-[minmax(0,1fr)] content-start gap-5 px-4 pt-[calc(1.25rem+env(safe-area-inset-top))] pb-8 md:gap-6 md:px-10 md:pt-8 md:pb-12",
        largura === "texto" ? "max-w-[880px]" : "max-w-[1180px]")}>
        <header className="flex items-start gap-3">
          <div className="min-w-0 flex-1">
            <h1 className="text-[26px] leading-8 font-semibold tracking-[-0.01em]">{titulo}</h1>
            {descricao && <p className="text-[15px] text-muted-foreground">{descricao}</p>}
          </div>
          {acoes}
          <div className="md:hidden">
            <MenuUsuario lado="bottom" gatilho={<button type="button" aria-label={textos.casca.conta} className="grid size-11 place-items-center rounded-lg" />}>
              <AvatarPessoa nome={nome} tamanho={40} />
            </MenuUsuario>
          </div>
        </header>
        {children}
      </div>
    </main>
  );
}
