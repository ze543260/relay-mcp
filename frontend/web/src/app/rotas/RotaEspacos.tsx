import { Link, Navigate } from "@tanstack/react-router";
import { ArrowLeftIcon, PlusIcon } from "lucide-react";
import { useState, type FormEvent } from "react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogContent, DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Skeleton } from "@/components/ui/skeleton";
import { useSessao } from "@/features/auth/sessao";
import { useCriarEspaco, useEspacos } from "@/features/espacos/api";
import { Canais } from "@/features/espacos/Canais";
import { MeusAgentes } from "@/features/espacos/MeusAgentes";
import { Pessoas } from "@/features/espacos/Pessoas";
import { cn } from "@/lib/utils";
import { traduzirErro } from "@/shared/api/erros";
import { ler } from "@/shared/lib/armazenamento";
import { textos } from "@/shared/lib/textos";

const t = textos.espacos;

/** "Acme Dev" → "acme-dev": o endereço do espaço só tem letras minúsculas, números e hífen. */
const enderecoDe = (nome: string): string =>
  nome.normalize("NFD").replace(/\p{Diacritic}/gu, "").toLowerCase().replace(/[^a-z0-9]+/g, "-").slice(0, 24).replace(/^-+|-+$/g, "");

export function RotaEspacos() {
  const { estado, logado, nome: eu, admin } = useSessao();
  const { data: espacos, isPending, isError } = useEspacos(logado);
  const [escolhido, setEscolhido] = useState<string | null>(null);
  const [criando, setCriando] = useState(false);
  if (estado === "fora") return <Navigate to="/entrar" replace />;
  const espaco = espacos?.find((e) => e.id === escolhido) ?? espacos?.[0];

  return (
    <main className="h-dvh overflow-y-auto bg-background">
      <div className="mx-auto grid max-w-3xl gap-6 px-4 pt-[calc(1.5rem+env(safe-area-inset-top))] pb-10 md:px-6">
        <header className="flex items-center gap-3">
          <Button variant="ghost" size="icon" aria-label={textos.config.voltar}
            render={<Link to="/s/$sala" params={{ sala: ler("relay-sala") ?? "geral" }} />}>
            <ArrowLeftIcon />
          </Button>
          <div>
            <h1 className="text-xl font-semibold tracking-tight">{t.titulo}</h1>
            <p className="text-sm text-muted-foreground">{t.subtitulo}</p>
          </div>
        </header>

        <nav aria-label={t.lista} className="flex flex-wrap gap-2">
          {espacos?.map((e) => (
            <button key={e.id} type="button" aria-pressed={e.id === espaco?.id} onClick={() => setEscolhido(e.id)}
              className={cn("min-h-11 rounded-lg border px-4 text-sm transition-colors md:min-h-9",
                e.id === espaco?.id ? "border-primary bg-primary text-primary-foreground" : "text-muted-foreground hover:text-foreground")}>
              {e.nome}
            </button>
          ))}
          {admin && <Button variant="ghost" className="h-11 md:h-9" onClick={() => setCriando(true)}><PlusIcon /> {t.novo}</Button>}
        </nav>

        {isPending && <Skeleton className="h-48" />}
        {isError && <p role="alert" className="text-sm text-destructive">{t.erroLista}</p>}
        {espacos?.length === 0 && <p className="text-sm text-muted-foreground">{t.semEspaco}</p>}
        {espaco && (
          <div key={espaco.id} className="grid gap-6">
            <Canais espaco={espaco} />
            {espaco.papel !== "convidado" && <MeusAgentes espaco={espaco} eu={eu} />}
            <Pessoas espaco={espaco} eu={eu} />
          </div>
        )}
      </div>
      <Dialog open={criando} onOpenChange={setCriando}>
        <DialogContent><NovoEspaco aoCriar={(id) => { setEscolhido(id); setCriando(false); }} /></DialogContent>
      </Dialog>
    </main>
  );
}

function NovoEspaco({ aoCriar }: { aoCriar: (id: string) => void }) {
  const criar = useCriarEspaco();
  const [nome, setNome] = useState("");
  const [endereco, setEndereco] = useState<string | null>(null);
  const id = endereco ?? enderecoDe(nome);
  const enviar = (e: FormEvent) => {
    e.preventDefault();
    criar.mutate({ id, nome: nome.trim() }, { onSuccess: () => aoCriar(id) });
  };
  return (
    <>
      <DialogHeader>
        <DialogTitle>{t.novo}</DialogTitle>
        <DialogDescription>{t.novoDescricao}</DialogDescription>
      </DialogHeader>
      <form onSubmit={enviar} className="grid gap-3" noValidate>
        <label className="grid gap-1.5 text-sm font-medium">{t.nomeEspaco}
          <Input value={nome} maxLength={60} onChange={(e) => setNome(e.target.value)} className="h-10 font-normal" />
        </label>
        <label className="grid gap-1.5 text-sm font-medium">{t.endereco}
          <Input value={id} maxLength={24} onChange={(e) => setEndereco(e.target.value.toLowerCase())} className="h-10 font-mono font-normal" />
          <span className="text-xs font-normal text-muted-foreground">{t.enderecoAjuda(id || "acme")}</span>
        </label>
        {criar.isError && <p role="alert" className="text-sm text-destructive">{traduzirErro(criar.error).mensagem}</p>}
        <Button type="submit" className="h-10" disabled={!nome.trim() || id.length < 2 || criar.isPending}>{t.criarEspaco}</Button>
      </form>
    </>
  );
}
