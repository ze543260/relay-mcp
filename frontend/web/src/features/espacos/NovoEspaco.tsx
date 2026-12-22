import { useState, type FormEvent } from "react";
import { Button } from "@/components/ui/button";
import { DialogDescription, DialogHeader, DialogTitle } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { traduzirErro } from "@/shared/api/erros";
import { textos } from "@/shared/lib/textos";
import { useCriarEspaco } from "./api";

const t = textos.espacos;

/** "Acme Dev" → "acme-dev": o endereço do espaço só tem letras minúsculas, números e hífen. */
const enderecoDe = (nome: string): string =>
  nome.normalize("NFD").replace(/\p{Diacritic}/gu, "").toLowerCase().replace(/[^a-z0-9]+/g, "-").slice(0, 24).replace(/^-+|-+$/g, "");

export function NovoEspaco({ aoCriar }: { aoCriar: (id: string) => void }) {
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
