import { LockIcon, ShieldAlertIcon } from "lucide-react";
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuLabel, DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { NativeSelect } from "@/components/ui/native-select";
import { cn } from "@/lib/utils";
import { textos } from "@/shared/lib/textos";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { NIVEIS, useMudarNivel, type AreaComNivel, type Nivel } from "./api";

const t = textos.sigilo;

/** Selo do nível. Interno (1) e público (0) ficam sem selo para não virar ruído; o texto vai junto, nunca só a cor. */
export function SeloNivel({ nivel, className }: { nivel: Nivel | null | undefined; className?: string }) {
  if (nivel == null || nivel < 2) return null;
  const Icone = nivel === 3 ? ShieldAlertIcon : LockIcon;
  return (
    <span title={t.ajuda[nivel]}
      className={cn(
        "inline-flex h-5 flex-none items-center gap-1 rounded-full border px-2 text-xs font-medium whitespace-nowrap",
        nivel === 3 ? "border-destructive/40 bg-destructive/10 text-destructive" : "border-primary/30 bg-acento-fundo text-primary",
        className,
      )}>
      <Icone aria-hidden className="size-3" />
      {t.nomes[nivel]}
    </span>
  );
}

/** Escolha de nível até `maximo` (a habilitação de quem muda). `herdar`: mostra a opção de seguir o canal (item). */
export function SeletorNivel({ valor, mudar, maximo = 3, herdar, rotulo, desabilitado }: {
  valor: Nivel | null; mudar: (n: Nivel | null) => void; maximo?: number; herdar?: boolean; rotulo?: string; desabilitado?: boolean;
}) {
  return (
    <NativeSelect aria-label={rotulo ?? t.nivel} value={valor === null ? "" : String(valor)} disabled={desabilitado}
      onChange={(e) => mudar(e.target.value === "" ? null : (Number(e.target.value) as Nivel))}
      className="w-full [&>select]:h-11 md:[&>select]:h-10">
      {herdar && <option value="">{t.herdar}</option>}
      {NIVEIS.filter((n) => n <= maximo).map((n) => <option key={n} value={n}>{t.nomes[n]}</option>)}
    </NativeSelect>
  );
}

/** Menu compacto para linhas de lista (fatos): o selo, quando há, é o próprio gatilho. */
export function MenuNivel({ area, id, nivel }: { area: AreaComNivel; id: number; nivel: Nivel | null | undefined }) {
  const mudar = useMudarNivel();
  const atual = nivel ?? null;
  return (
    <DropdownMenu>
      <DropdownMenuTrigger render={
        <button type="button" aria-label={t.nivel} title={t.nivel}
          className="inline-flex min-h-6 items-center rounded-md px-1 text-[11px] text-muted-foreground outline-none hover:bg-muted focus-visible:ring-3 focus-visible:ring-ring" />
      }>
        {atual !== null && atual >= 2 ? <SeloNivel nivel={atual} /> : <><LockIcon aria-hidden className="mr-1 size-3" />{t.nivel}</>}
      </DropdownMenuTrigger>
      <DropdownMenuContent align="end">
        <DropdownMenuGroup>
          <DropdownMenuLabel>{t.nivel}</DropdownMenuLabel>
          <DropdownMenuRadioGroup value={atual === null ? "" : String(atual)}
            onValueChange={(v) => mudar.mutate({ area, id, nivel: v === "" ? null : (Number(v) as Nivel) },
              { onError: (e) => avisar("erro", traduzirErro(e).mensagem) })}>
            <DropdownMenuRadioItem value="" closeOnClick>{t.herdar}</DropdownMenuRadioItem>
            {NIVEIS.map((n) => <DropdownMenuRadioItem key={n} value={String(n)} closeOnClick>{t.nomes[n]}</DropdownMenuRadioItem>)}
          </DropdownMenuRadioGroup>
        </DropdownMenuGroup>
        <p className="max-w-64 px-2 pt-1 pb-1.5 text-xs text-muted-foreground">{t.itemAjuda}</p>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
