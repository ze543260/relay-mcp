import { Navigate } from "@tanstack/react-router";
import { PlugIcon, Trash2Icon } from "lucide-react";
import { useMemo, useState } from "react";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Checkbox } from "@/components/ui/checkbox";
import { NativeSelect } from "@/components/ui/native-select";
import { Skeleton } from "@/components/ui/skeleton";
import { useSessao } from "@/features/auth/sessao";
import { ErroGeral, TelaFora } from "@/features/auth/TelaFora";
import { useEspacos } from "@/features/espacos/api";
import { ErroApi } from "@/shared/api/cliente";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { haQuanto } from "@/shared/lib/formato";
import { textos } from "@/shared/lib/textos";
import { GRUPOS, useAppsConectados, useAutorizar, useClienteOauth, useDesconectar, VOLTA_CONECTAR, type ClienteOauth } from "./api";

const t = textos.oauth;
const niveis = textos.sigilo.nomes as Record<number, string>;

/** `/conectar`: a tela de consentimento do OAuth. Chega aqui vindo de `GET /oauth/autorizar`, com a query do app. */
export function RotaConectar() {
  const { logado, estado } = useSessao();
  const query = useMemo(() => window.location.search.replace(/^\?/, ""), []);
  if (estado === "verificando") return <div className="h-dvh bg-background" />;
  if (!logado) {
    sessionStorage.setItem(VOLTA_CONECTAR, window.location.pathname + window.location.search);
    return <Navigate to="/entrar" search={{}} replace />;
  }
  return <Consentimento query={query} />;
}

function Consentimento({ query }: { query: string }) {
  const { data: c, isPending, error } = useClienteOauth(query);
  if (isPending) {
    return <TelaFora titulo={t.titulo("…")} descricao=""><Skeleton className="h-64" /></TelaFora>;
  }
  if (error || !c) {
    const codigo = error instanceof ErroApi ? error.codigo : null;
    return <TelaFora titulo={t.titulo("app")} descricao={codigo === "so_pessoa" ? t.soPessoa : t.invalido}><span /></TelaFora>;
  }
  return <Escolha query={query} c={c} />;
}

function Escolha({ query, c }: { query: string; c: ClienteOauth }) {
  const { data: espacos } = useEspacos();
  const autorizar = useAutorizar(query);
  const [escopos, setEscopos] = useState<Set<string>>(() => new Set(c.padrao));
  const [marcados, setMarcados] = useState<Set<string> | null>(null);
  const [nivel, setNivel] = useState(1);
  const [erro, setErro] = useState<string | null>(null);
  const [saindo, setSaindo] = useState(false);
  // Sem escolha ainda: todos os espaços da pessoa.
  const escolhidos = marcados ?? new Set((espacos ?? []).map((e) => e.id));

  const alternar = <T,>(conjunto: Set<T>, item: T, ligado: boolean) => {
    const novo = new Set(conjunto);
    if (ligado) novo.add(item); else novo.delete(item);
    return novo;
  };
  const grupoLigado = (g: (typeof GRUPOS)[number]) => g.escopos.some((s) => escopos.has(s));
  const ligarGrupo = (g: (typeof GRUPOS)[number], ligado: boolean) =>
    setEscopos((atual) => g.escopos.reduce((acc, s) => alternar(acc, s, ligado), atual));

  const enviar = (negar: boolean) => {
    setErro(null);
    if (!negar && escolhidos.size === 0) return setErro(t.semEspaco);
    if (!negar && escopos.size === 0) return setErro(t.semPermissao);
    autorizar.mutate(negar ? { negar } : { escopos: [...escopos], espacos: [...escolhidos], nivel_max: nivel }, {
      onSuccess: ({ redirect }) => { setSaindo(true); window.location.assign(redirect); },
      onError: (e) => setErro(traduzirErro(e).mensagem),
    });
  };

  if (saindo) return <TelaFora titulo={t.titulo(c.nome)} descricao={t.voltando}><span /></TelaFora>;

  return (
    <TelaFora titulo={t.titulo(c.nome)} descricao={t.descricao(c.destino)}>
      <div className="grid gap-5">
        <p className="rounded-lg bg-muted px-3 py-2 text-[13px] text-muted-foreground">{t.assina(c.agente)}</p>

        {(espacos?.length ?? 0) > 1 && (
          <fieldset className="grid gap-2">
            <legend className="mb-1 text-sm font-medium">{t.espacos}</legend>
            <p className="-mt-1 text-xs text-muted-foreground">{t.espacosAjuda}</p>
            {espacos?.map((e) => (
              <label key={e.id} className="flex min-h-11 items-center gap-3 md:min-h-9">
                <Checkbox checked={escolhidos.has(e.id)} onCheckedChange={(v) => setMarcados(alternar(escolhidos, e.id, v))} />
                <span className="text-sm">{e.nome}</span>
              </label>
            ))}
          </fieldset>
        )}

        <fieldset className="grid gap-1">
          <legend className="mb-1 text-sm font-medium">{t.permissoes}</legend>
          {GRUPOS.map((g) => (
            <label key={g.id} className="flex min-h-11 items-start gap-3 py-1">
              <Checkbox className="mt-0.5" checked={grupoLigado(g)} onCheckedChange={(v) => ligarGrupo(g, v)} />
              <span className="grid">
                <span className="text-sm">{t.grupos[g.id]?.titulo}</span>
                <span className="text-xs text-muted-foreground">{t.grupos[g.id]?.ajuda}</span>
              </span>
            </label>
          ))}
        </fieldset>

        <div className="grid gap-1.5">
          <label htmlFor="oauth-nivel" className="text-sm font-medium">{t.nivel}</label>
          <NativeSelect id="oauth-nivel" value={String(nivel)} onChange={(e) => setNivel(Number(e.target.value))} className="h-11 md:h-10">
            {[0, 1, 2, 3].filter((n) => n <= c.nivel_max).map((n) => <option key={n} value={String(n)}>{niveis[n]}</option>)}
          </NativeSelect>
          <p className="text-xs text-muted-foreground">{t.nivelAjuda}</p>
        </div>

        <ErroGeral mensagem={erro} />
        <div className="grid grid-cols-2 gap-2">
          <Button variant="outline" className="h-11" disabled={autorizar.isPending} onClick={() => enviar(true)}>{t.negar}</Button>
          <Button className="h-11" disabled={autorizar.isPending} onClick={() => enviar(false)}>{t.permitir}</Button>
        </div>
      </div>
    </TelaFora>
  );
}

/** No perfil da pessoa: os apps com acesso vivo, e desconectar. */
export function AppsConectados() {
  const { data, isPending, isError } = useAppsConectados();
  const desconectar = useDesconectar();
  const [confirmando, setConfirmando] = useState<{ cliente: string; nome: string } | null>(null);
  if (isError) return null;
  return (
    <section className="grid gap-2">
      <h3 className="flex items-center gap-1.5 text-xs font-medium text-muted-foreground"><PlugIcon className="size-3.5" aria-hidden />{t.apps}</h3>
      {isPending ? <Skeleton className="h-12" /> : !data?.length ? <p className="text-[13px] text-muted-foreground">{t.appsVazio}</p> : (
        <ul className="grid">
          {data.map((a) => (
            <li key={`${a.cliente}-${a.agente}`} className="flex min-h-12 items-center gap-3 py-1.5">
              <span className="min-w-0 flex-1">
                <span className="block truncate text-sm">{a.nome}</span>
                <span className="block truncate text-xs text-muted-foreground">
                  {t.desde(haQuanto(a.desde * 1000))} · {t.comoAgente(a.agente)} · {niveis[a.nivel_max]}
                </span>
              </span>
              <Button variant="ghost" size="sm" className="h-10 md:h-8" onClick={() => setConfirmando({ cliente: a.cliente, nome: a.nome })}>
                <Trash2Icon />{t.desconectar}
              </Button>
            </li>
          ))}
        </ul>
      )}
      <AlertDialog open={confirmando !== null} onOpenChange={(a) => { if (!a) setConfirmando(null); }}>
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>{t.desconectarTitulo(confirmando?.nome ?? "")}</AlertDialogTitle>
            <AlertDialogDescription>{t.desconectarDescricao}</AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>{textos.conversa.cancelar}</AlertDialogCancel>
            <AlertDialogAction variant="destructive" onClick={() => {
              if (!confirmando) return;
              const nome = confirmando.nome;
              desconectar.mutate(confirmando.cliente, {
                onSuccess: () => avisar("sucesso", t.desconectado(nome)),
                onError: (e) => avisar("erro", traduzirErro(e).mensagem),
              });
              setConfirmando(null);
            }}>{t.desconectar}</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </section>
  );
}
