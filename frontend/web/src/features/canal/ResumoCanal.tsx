import { useContext, useMemo, useState, type ReactNode } from "react";
import { Skeleton } from "@/components/ui/skeleton";
import { useAgentes } from "@/features/agentes/useAgentes";
import { useTarefas, type Tarefa } from "@/features/equipe/api";
import { useMembrosCanal, type Canal } from "@/features/espacos/api";
import { AvatarPessoa } from "@/features/identidade/AvatarPessoa";
import { useIdentidades } from "@/features/identidade/identidade";
import { useFatos } from "@/features/memoria/api";
import { AbrirPerfilContexto } from "@/features/perfil/api";
import { useSalas } from "@/features/salas/useSalas";
import { cn } from "@/lib/utils";
import { textos } from "@/shared/lib/textos";

const t = textos.resumo;
const LINHA = "-mx-2 flex min-h-10 w-[calc(100%+1rem)] items-center gap-2.5 rounded-lg px-2 text-left transition-colors hover:bg-muted md:min-h-8";

/** Em andamento = alguém fazendo ou esperando revisão. */
export const emAndamento = (tarefas: Tarefa[] | undefined): Tarefa[] =>
  (tarefas ?? []).filter((x) => x.status === "fazendo" || x.status === "revisao");

function Bloco({ titulo, children }: { titulo: string; children: ReactNode }) {
  return (
    <section className="grid grid-cols-1 gap-2 border-b px-4.5 py-4">
      <h2 className="text-sm font-semibold">{titulo}</h2>
      {children}
    </section>
  );
}

const Vazio = ({ children }: { children: string }) => <p className="text-[13px] text-muted-foreground">{children}</p>;

function VerMais({ n, onClick }: { n: number; onClick: () => void }) {
  return <button type="button" onClick={onClick} className={cn(LINHA, "text-[13px] font-medium text-muted-foreground")}>{t.verMais(n)}</button>;
}

interface Props {
  /** Canal de verdade: numa reunião, é o de origem. */
  sala: string;
  canal: Canal | undefined;
  abrirTarefa: (id: number) => void;
  abrirMemoria: () => void;
  /** No celular: seções e ações do canal, antes do resumo. */
  topo?: ReactNode;
  rodape?: ReactNode;
}

/** O que se perderia lendo só a conversa: quem está fazendo o quê, o que já foi decidido e quem está aqui. */
export function ResumoCanal({ sala, canal, abrirTarefa, abrirMemoria, topo, rodape }: Props) {
  const { data: tarefas, isPending: carregandoTarefas } = useTarefas(sala);
  const { data: fatos, isPending: carregandoFatos } = useFatos(sala, "", false);
  const [todasTarefas, setTodasTarefas] = useState(false);
  const andando = emAndamento(tarefas);
  // Confirmado por gente vem antes do que um agente só registrou.
  const decisoes = [...(fatos ?? [])].sort((a, b) => Number(!!b.confirmado_por) - Number(!!a.confirmado_por));

  return (
    <>
      {topo}
      <Bloco titulo={t.tarefas}>
        {carregandoTarefas ? <Skeleton className="h-8" /> : andando.length === 0 ? <Vazio>{t.semTarefas}</Vazio> : (
          <ul>
            {(todasTarefas ? andando : andando.slice(0, 5)).map((x) => (
              <li key={x.id}>
                <button type="button" onClick={() => abrirTarefa(x.id)} className={LINHA}>
                  {x.responsavel ? <AvatarPessoa nome={x.responsavel} tamanho={24} />
                    : <span aria-hidden className="size-6 flex-none rounded-full border border-dashed border-input" />}
                  <span className="min-w-0 flex-1 truncate" title={x.titulo}>{x.titulo}</span>
                  <span className="flex-none text-xs text-muted-foreground">{x.responsavel ? textos.equipe.colunas[x.status] : t.livre}</span>
                </button>
              </li>
            ))}
            {!todasTarefas && andando.length > 5 && <li><VerMais n={andando.length - 5} onClick={() => setTodasTarefas(true)} /></li>}
          </ul>
        )}
      </Bloco>
      <Bloco titulo={t.decisoes}>
        {carregandoFatos ? <Skeleton className="h-10" /> : decisoes.length === 0 ? <Vazio>{t.semDecisoes}</Vazio> : (
          <ul className="grid gap-2.5">
            {decisoes.slice(0, 4).map((f) => (
              <li key={f.id}>
                <p className="line-clamp-3 [overflow-wrap:anywhere]">{f.sujeito} {f.predicado} {f.objeto}</p>
                <p className="text-xs text-muted-foreground">{f.confirmado_por ? t.confirmado(f.confirmado_por) : t.registrado(f.autor)}</p>
              </li>
            ))}
            {decisoes.length > 4 && <li><VerMais n={decisoes.length - 4} onClick={abrirMemoria} /></li>}
          </ul>
        )}
      </Bloco>
      <NoCanal sala={sala} canal={canal} />
      {rodape}
    </>
  );
}

/** Pessoas com os agentes delas na mesma linha. Canal privado: quem é membro; público: quem já escreveu. */
function NoCanal({ sala, canal }: { sala: string; canal: Canal | undefined }) {
  const { data: salas } = useSalas();
  const { data: membros } = useMembrosCanal(canal?.tipo === "privado" ? canal.nome : undefined);
  const { data: agentes } = useAgentes();
  const identidade = useIdentidades();
  const abrirPerfil = useContext(AbrirPerfilContexto);
  const [todos, setTodos] = useState(false);
  const nomes = canal?.tipo === "privado" ? membros?.map((m) => m.nome) : salas?.find((s) => s.sala === sala)?.agentes;
  const rotulo = useMemo(() => {
    const apelidos = new Map((agentes ?? []).map((a) => [a.nome, a.apelido]));
    return (n: string) => apelidos.get(n) ?? n;
  }, [agentes]);

  const grupos = new Map<string, string[]>();
  for (const n of [...new Set(nomes ?? [])].filter((x) => x && x !== "relay").sort()) {
    const { dono } = identidade(n);
    if (dono) grupos.set(dono, [...(grupos.get(dono) ?? []), n]);
    else if (!grupos.has(n)) grupos.set(n, []);
  }
  const lista = [...grupos];
  return (
    <Bloco titulo={t.pessoas}>
      {lista.length === 0 ? <Vazio>{t.ninguem}</Vazio> : (
        <ul>
          {(todos ? lista : lista.slice(0, 8)).map(([pessoa, dela]) => (
            <li key={pessoa} className="flex min-h-10 flex-wrap items-center gap-x-2.5 gap-y-1 md:min-h-9">
              <button type="button" onClick={() => abrirPerfil(pessoa)} className="flex min-w-0 flex-1 items-center gap-2.5 rounded-lg text-left hover:underline">
                <AvatarPessoa nome={pessoa} tamanho={28} />
                <span className="truncate font-medium">{rotulo(pessoa)}</span>
              </button>
              {dela.map((a) => (
                <button key={a} type="button" onClick={() => abrirPerfil(a)} className="flex min-w-0 items-center gap-2 rounded-lg text-left text-[13px] text-muted-foreground hover:underline">
                  <AvatarPessoa nome={a} tamanho={24} />
                  <span className="truncate">{rotulo(a)}</span>
                </button>
              ))}
            </li>
          ))}
          {!todos && lista.length > 8 && <li><VerMais n={lista.length - 8} onClick={() => setTodos(true)} /></li>}
        </ul>
      )}
    </Bloco>
  );
}
