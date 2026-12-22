import { FaixaChamada } from "@/features/chamadas/Chamada";
import { useSessao } from "@/features/auth/sessao";
import { useCasca } from "@/features/casca/contexto";
import { useEspacos } from "@/features/espacos/api";
import { Canais } from "@/features/espacos/Canais";
import { Equipe } from "@/features/espacos/Equipe";
import { Skeleton } from "@/components/ui/skeleton";
import { textos } from "@/shared/lib/textos";
import { rotaPessoas } from "../router";

const t = textos.espacos;

/** Pessoas e agentes do espaço aberto; com `?ver=canais`, os canais dele. */
export function RotaPessoas() {
  const { ver } = rotaPessoas.useSearch();
  const { nome, logado } = useSessao();
  const { espaco } = useCasca();
  const { isPending, isError } = useEspacos(logado);
  return (
    <>
      <FaixaChamada salaAtual="" />
      <main className="min-h-0 flex-1 overflow-y-auto">
        <div className="mx-auto grid w-full max-w-[1180px] grid-cols-[minmax(0,1fr)] gap-6 px-4 pt-[calc(1.25rem+env(safe-area-inset-top))] pb-8 md:px-10 md:pt-8 md:pb-12">
          {isPending ? <Skeleton className="h-48" />
            : isError ? <p role="alert" className="text-destructive">{t.erroLista}</p>
            : !espaco ? <p className="text-muted-foreground">{t.semEspaco}</p>
            : ver === "canais" ? (
              <>
                <header>
                  <h1 className="text-[26px] leading-8 font-semibold tracking-[-0.01em]">{t.canais}</h1>
                  <p className="text-[15px] text-muted-foreground">{t.canaisDescricao}</p>
                </header>
                <Canais key={espaco.id} espaco={espaco} />
              </>
            ) : <Equipe key={espaco.id} espaco={espaco} eu={nome} />}
        </div>
      </main>
    </>
  );
}
