import { useContext, useState, type ReactNode } from "react";
import {
  AlertDialog, AlertDialogAction, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from "@/components/ui/alert-dialog";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { NativeSelect } from "@/components/ui/native-select";
import { Skeleton } from "@/components/ui/skeleton";
import { useAgentes } from "@/features/agentes/useAgentes";
import { AvatarPessoa } from "@/features/identidade/AvatarPessoa";
import { useIdentidades } from "@/features/identidade/identidade";
import { AbrirPerfilContexto } from "@/features/perfil/api";
import type { Nivel } from "@/features/sigilo/api";
import { SeloNivel } from "@/features/sigilo/Nivel";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { haQuanto } from "@/shared/lib/formato";
import { textos } from "@/shared/lib/textos";
import {
  ACESSOS, acessoDe, useCancelarConviteEspaco, useConvitesEspaco, useMembrosEspaco, useMeusAgentes, useMudarAcesso, useMudarPapel,
  useRevogarMeuAgente, useTirarDoEspaco, type Acesso, type ConviteEspaco, type Espaco, type Membro, type MeuAgente, type PapelEspaco,
} from "./api";
import { ConectarAgente, ConvidarPessoa } from "./Entradas";

const t = textos.gente;
const te = textos.espacos;
const PAPEIS: PapelEspaco[] = ["membro", "admin", "convidado"];
const falhou = (e: unknown) => avisar("erro", traduzirErro(e).mensagem);
const ACAO = "h-11 px-3.5 md:h-9";

/** Cada pessoa com os agentes dela logo abaixo: quem responde por cada um fica à vista. */
export function Equipe({ espaco, eu }: { espaco: Espaco; eu: string }) {
  const admin = espaco.papel === "admin";
  const { data: membros, isPending } = useMembrosEspaco(espaco.id);
  const { data: convites } = useConvitesEspaco(espaco.id, admin);
  const { data: meus } = useMeusAgentes(espaco.id, espaco.papel !== "convidado");
  const identidade = useIdentidades();
  const [janela, setJanela] = useState<"conectar" | "convidar" | null>(null);
  const [pessoa, setPessoa] = useState<Membro<PapelEspaco> | null>(null);
  const [agente, setAgente] = useState<string | null>(null);

  const gente = (membros ?? []).filter((m) => !identidade(m.nome).ia);
  const nomes = new Set(gente.map((m) => m.nome));
  const agentes = (membros ?? []).filter((m) => identidade(m.nome).ia);
  const orfaos = agentes.filter((m) => !nomes.has(identidade(m.nome).dono ?? ""));
  const linha = (nome: string) => {
    const meu = meus?.find((a) => a.nome === nome);
    return <LinhaAgente key={nome} nome={nome} meu={meu} aoAbrir={meu || admin ? () => setAgente(nome) : undefined} />;
  };

  return (
    <>
      <header className="flex flex-wrap items-center gap-2.5">
        <div className="min-w-0 flex-[1_1_300px]">
          <h1 className="text-[26px] leading-8 font-semibold tracking-[-0.01em]">{textos.casca.pessoas}</h1>
          <p className="text-[15px] text-muted-foreground">{t.subtitulo}</p>
        </div>
        {espaco.papel !== "convidado" && <Button variant="outline" className="h-11 px-3.5 md:h-10" onClick={() => setJanela("conectar")}>{te.conectar}</Button>}
        {admin && <Button className="h-11 px-3.5 md:h-10" onClick={() => setJanela("convidar")}>{textos.config.convidarTitulo}</Button>}
      </header>

      {isPending && [0, 1].map((i) => <Skeleton key={i} className="h-34 rounded-xl" />)}
      {gente.map((m) => {
        const dela = agentes.filter((a) => identidade(a.nome).dono === m.nome);
        return (
          <Grupo key={m.nome} titulo={m.nome} subtitulo={`${t.papelNoEspaco[m.papel]}${m.nome === eu ? `, ${t.voce}` : ""}`} avatar={m.nome}
            selo={m.habilitacao != null ? <SeloNivel nivel={m.habilitacao} /> : undefined}
            acao={admin && m.nome !== eu && <Button variant="outline" className={ACAO} onClick={() => setPessoa(m)}>{t.mudarPapel}</Button>}>
            {dela.map((a) => linha(a.nome))}
          </Grupo>
        );
      })}
      {orfaos.length > 0 && <Grupo titulo={t.semDono} subtitulo={t.semDonoAjuda}>{orfaos.map((a) => linha(a.nome))}</Grupo>}
      {(convites ?? []).map((c) => <Convite key={c.id} c={c} />)}

      <Dialog open={janela !== null} onOpenChange={(a) => { if (!a) setJanela(null); }}>
        <DialogContent className="sm:max-w-xl">
          {janela === "conectar" && <ConectarAgente espaco={espaco} eu={eu} fechar={() => setJanela(null)} />}
          {janela === "convidar" && <ConvidarPessoa espaco={espaco} fechar={() => setJanela(null)} />}
        </DialogContent>
      </Dialog>
      {pessoa && <PapelDaPessoa key={pessoa.nome} espaco={espaco} m={pessoa} fechar={() => setPessoa(null)} />}
      {agente && <PermissoesDoAgente key={agente} espaco={espaco} nome={agente} meu={meus?.find((a) => a.nome === agente)} fechar={() => setAgente(null)} />}
    </>
  );
}

function Grupo({ titulo, subtitulo, avatar, acao, selo, children }: {
  titulo: string; subtitulo: string; avatar?: string; acao?: ReactNode; selo?: ReactNode; children: ReactNode;
}) {
  const abrirPerfil = useContext(AbrirPerfilContexto);
  return (
    <section aria-label={titulo} className="rounded-xl border bg-card">
      <div className="flex items-center gap-3.5 px-4 py-3.5 md:px-4.5">
        {avatar && <AvatarPessoa nome={avatar} tamanho={40} />}
        <div className="min-w-0 flex-1">
          <h2 className="truncate text-[15px] font-semibold">
            {avatar ? <button type="button" onClick={() => abrirPerfil(avatar)} className="hover:underline">{titulo}</button> : titulo}
          </h2>
          <p className="flex flex-wrap items-center gap-2 text-muted-foreground">{subtitulo}{selo}</p>
        </div>
        {acao}
      </div>
      <ul className="ml-4 md:ml-9.5">{children}</ul>
    </section>
  );
}

function LinhaAgente({ nome, meu, aoAbrir }: { nome: string; meu: MeuAgente | undefined; aoAbrir?: () => void }) {
  const { data: agentes } = useAgentes();
  const abrirPerfil = useContext(AbrirPerfilContexto);
  const a = agentes?.find((x) => x.nome === nome);
  const visto = a?.online ? t.ativoAgora : a?.visto_em ? t.ativoHa(haQuanto(Date.parse(a.visto_em))) : t.nuncaAtivo;
  return (
    <li className="flex flex-wrap items-center gap-x-3.5 gap-y-2 border-t py-3 pr-4 md:pr-4.5">
      <AvatarPessoa nome={nome} tamanho={32} />
      <div className="min-w-0 flex-[1_1_150px]">
        <button type="button" onClick={() => abrirPerfil(nome)} className="block max-w-full truncate font-semibold hover:underline">{a?.apelido ?? nome}</button>
        <p className="text-[13px] text-muted-foreground">{visto}</p>
      </div>
      {/* O que cada token alcança só o dono sabe: a API não conta o dos outros. */}
      {meu && <p className="order-last min-w-0 flex-[1_1_100%] text-[13px] md:order-none md:flex-[2_1_260px]">{te.acessosAjuda[acessoDe(meu.escopos)]}</p>}
      {aoAbrir && <Button variant="outline" className={ACAO} onClick={aoAbrir}>{t.permissoes}</Button>}
    </li>
  );
}

function Convite({ c }: { c: ConviteEspaco }) {
  const cancelar = useCancelarConviteEspaco();
  const dias = Math.max(1, Math.ceil((c.expira * 1000 - Date.now()) / 86_400_000));
  return (
    <section className="flex flex-wrap items-center gap-3.5 rounded-xl border border-dashed border-input px-4 py-3.5 md:px-4.5">
      <div className="min-w-0 flex-[1_1_240px]">
        <h2 className="font-semibold [overflow-wrap:anywhere]">{t.conviteDe(c.email)}</h2>
        <p className="text-muted-foreground">{t.conviteDetalhe(te.papeis[c.papel ?? "membro"], dias === 1 ? "1 dia" : `${dias} dias`)}</p>
      </div>
      <Button variant="outline" className={ACAO} disabled={cancelar.isPending} onClick={() => cancelar.mutate(c.id, { onError: falhou })}>{textos.config.cancelarConvite}</Button>
    </section>
  );
}

/** Confirmação das ações que cortam acesso. */
function Confirmar({ aberto, titulo, descricao, acao, fechar, confirmar }: {
  aberto: boolean; titulo: string; descricao: string; acao: string; fechar: () => void; confirmar: () => void;
}) {
  return (
    <AlertDialog open={aberto} onOpenChange={(a) => { if (!a) fechar(); }}>
      <AlertDialogContent>
        <AlertDialogHeader>
          <AlertDialogTitle>{titulo}</AlertDialogTitle>
          <AlertDialogDescription>{descricao}</AlertDialogDescription>
        </AlertDialogHeader>
        <AlertDialogFooter>
          <AlertDialogCancel>{textos.conversa.cancelar}</AlertDialogCancel>
          <AlertDialogAction variant="destructive" onClick={confirmar}>{acao}</AlertDialogAction>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}

function PapelDaPessoa({ espaco, m, fechar }: { espaco: Espaco; m: Membro<PapelEspaco>; fechar: () => void }) {
  const mudar = useMudarPapel();
  const tirar = useTirarDoEspaco();
  const [papel, setPapel] = useState(m.papel);
  const [habilitacao, setHabilitacao] = useState<Nivel | null>(m.habilitacao ?? null);
  const [tirando, setTirando] = useState(false);
  const mudou = papel !== m.papel || habilitacao !== (m.habilitacao ?? null);
  return (
    <Dialog open onOpenChange={(a) => { if (!a) fechar(); }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t.papelDe(m.nome)}</DialogTitle>
          <DialogDescription>{te.papeisAjuda[papel]}</DialogDescription>
        </DialogHeader>
        <NativeSelect aria-label={te.papel} value={papel} onChange={(e) => setPapel(e.target.value as PapelEspaco)} className="w-full [&>select]:h-11 md:[&>select]:h-10">
          {PAPEIS.map((p) => <option key={p} value={p}>{te.papeis[p]}</option>)}
        </NativeSelect>
        <div className="grid gap-1.5">
          <p className="text-sm font-medium">{textos.sigilo.habilitacao}</p>
          <NativeSelect aria-label={textos.sigilo.habilitacao} value={habilitacao === null ? "" : String(habilitacao)}
            onChange={(e) => setHabilitacao(e.target.value === "" ? null : (Number(e.target.value) as Nivel))}
            className="w-full [&>select]:h-11 md:[&>select]:h-10">
            <option value="">{textos.sigilo.habilitacaoPadrao(textos.sigilo.nomes[papel === "convidado" ? 1 : 3])}</option>
            {([0, 1, 2, 3] as const).map((n) => <option key={n} value={n}>{textos.sigilo.nomes[n]}</option>)}
          </NativeSelect>
          <p className="text-xs text-muted-foreground">{textos.sigilo.habilitacaoAjuda}</p>
        </div>
        <DialogFooter className="sm:justify-between">
          <Button variant="ghost" className="text-destructive" onClick={() => setTirando(true)}>{te.tirarDoEspaco}</Button>
          <Button disabled={!mudou || mudar.isPending}
            onClick={() => mudar.mutate({ espaco: espaco.id, nome: m.nome, papel, habilitacao }, { onSuccess: fechar, onError: falhou })}>{t.salvar}</Button>
        </DialogFooter>
        <Confirmar aberto={tirando} titulo={te.tirarTitulo(m.nome, espaco.nome)} descricao={te.tirarDescricao} acao={te.tirarDoEspaco}
          fechar={() => setTirando(false)} confirmar={() => tirar.mutate({ espaco: espaco.id, nome: m.nome }, { onSuccess: fechar, onError: falhou })} />
      </DialogContent>
    </Dialog>
  );
}

/** O dono escolhe o alcance do token ou revoga; quem administra o espaço pode tirar o agente dele. */
function PermissoesDoAgente({ espaco, nome, meu, fechar }: { espaco: Espaco; nome: string; meu: MeuAgente | undefined; fechar: () => void }) {
  const mudar = useMudarAcesso();
  const revogar = useRevogarMeuAgente();
  const tirar = useTirarDoEspaco();
  const [acesso, setAcesso] = useState<Acesso>(acessoDe(meu?.escopos ?? null));
  const [teto, setTeto] = useState<Nivel | null>(meu?.nivel_max ?? null);
  const [cortando, setCortando] = useState(false);
  const mudou = meu !== undefined && (acesso !== acessoDe(meu.escopos) || teto !== (meu.nivel_max ?? null));
  return (
    <Dialog open onOpenChange={(a) => { if (!a) fechar(); }}>
      <DialogContent>
        <DialogHeader>
          <DialogTitle>{t.permissoesDe(nome)}</DialogTitle>
          <DialogDescription>{meu ? te.acessosAjuda[acesso] : t.soODono}</DialogDescription>
        </DialogHeader>
        {meu && (
          <NativeSelect aria-label={te.acesso} value={acesso} onChange={(e) => setAcesso(e.target.value as Acesso)} className="w-full [&>select]:h-11 md:[&>select]:h-10">
            {(Object.keys(ACESSOS) as Acesso[]).map((a) => <option key={a} value={a}>{te.acessos[a]}</option>)}
          </NativeSelect>
        )}
        {meu && (
          <div className="grid gap-1.5">
            <p className="text-sm font-medium">{textos.sigilo.teto}</p>
            <NativeSelect aria-label={textos.sigilo.teto} value={teto === null ? "" : String(teto)}
              onChange={(e) => setTeto(e.target.value === "" ? null : (Number(e.target.value) as Nivel))}
              className="w-full [&>select]:h-11 md:[&>select]:h-10">
              <option value="">{textos.sigilo.semTeto}</option>
              {([0, 1, 2, 3] as const).map((n) => <option key={n} value={n}>{textos.sigilo.nomes[n]}</option>)}
            </NativeSelect>
            <p className="text-xs text-muted-foreground">{textos.sigilo.tetoAjuda}</p>
          </div>
        )}
        <DialogFooter className="sm:justify-between">
          <Button variant="ghost" className="text-destructive" onClick={() => setCortando(true)}>{meu ? textos.config.revogar : te.tirarDoEspaco}</Button>
          {meu && <Button disabled={!mudou || mudar.isPending}
            onClick={() => mudar.mutate({ nome, acesso, nivelMax: teto }, { onSuccess: fechar, onError: falhou })}>{t.salvar}</Button>}
        </DialogFooter>
        <Confirmar aberto={cortando} titulo={meu ? textos.config.revogarTitulo(nome) : te.tirarTitulo(nome, espaco.nome)}
          descricao={meu ? te.revogarDescricao : t.tirarAgente} acao={meu ? textos.config.revogar : te.tirarDoEspaco} fechar={() => setCortando(false)}
          confirmar={() => (meu ? revogar : tirar).mutate({ espaco: espaco.id, nome }, { onSuccess: fechar, onError: falhou })} />
      </DialogContent>
    </Dialog>
  );
}
