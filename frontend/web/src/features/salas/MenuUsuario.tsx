import { Link } from "@tanstack/react-router";
import { BellIcon, BellOffIcon, KeyRoundIcon, LogOutIcon, MonitorIcon, MoonIcon, PaletteIcon, SunIcon, UsersIcon } from "lucide-react";
import type { ReactElement, ReactNode } from "react";
import {
  DropdownMenu, DropdownMenuContent, DropdownMenuGroup, DropdownMenuItem, DropdownMenuLabel,
  DropdownMenuRadioGroup, DropdownMenuRadioItem, DropdownMenuSeparator, DropdownMenuTrigger,
} from "@/components/ui/dropdown-menu";
import { useSessao } from "@/features/auth/sessao";
import { useCasca } from "@/features/casca/contexto";
import { useTema, type Tema } from "@/shared/lib/tema";
import { textos } from "@/shared/lib/textos";

const ehTema = (v: unknown): v is Tema => v === "sistema" || v === "claro" || v === "escuro";

/** Menu da pessoa. `gatilho` é o botão que abre (linha na lateral, avatar no celular). */
export function MenuUsuario({ gatilho, lado, children }: { gatilho: ReactElement; lado: "top" | "bottom"; children: ReactNode }) {
  const { nome, admin, sair } = useSessao();
  const { notificacoes } = useCasca();
  const { tema, escolher } = useTema();
  return (
    <DropdownMenu>
      <DropdownMenuTrigger render={gatilho}>{children}</DropdownMenuTrigger>
      <DropdownMenuContent side={lado} align="end" className="min-w-60">
        <DropdownMenuGroup>
          <DropdownMenuLabel>{textos.sessao.conectadoComo(nome)}</DropdownMenuLabel>
        </DropdownMenuGroup>
        <DropdownMenuSeparator />
        <DropdownMenuGroup>
          <DropdownMenuLabel className="text-xs text-muted-foreground">{textos.tema.titulo}</DropdownMenuLabel>
          <DropdownMenuRadioGroup value={tema} onValueChange={(v: unknown) => { if (ehTema(v)) escolher(v); }}>
            <DropdownMenuRadioItem value="sistema"><MonitorIcon /> {textos.tema.sistema}</DropdownMenuRadioItem>
            <DropdownMenuRadioItem value="claro"><SunIcon /> {textos.tema.claro}</DropdownMenuRadioItem>
            <DropdownMenuRadioItem value="escuro"><MoonIcon /> {textos.tema.escuro}</DropdownMenuRadioItem>
          </DropdownMenuRadioGroup>
        </DropdownMenuGroup>
        <DropdownMenuSeparator />
        {notificacoes && (
          <DropdownMenuItem disabled={notificacoes.negadas} onClick={notificacoes.alternar}>
            {notificacoes.ativas ? <BellOffIcon /> : <BellIcon />}
            {notificacoes.negadas ? textos.avisos.bloqueadas : notificacoes.ativas ? textos.avisos.desativar : textos.avisos.ativar}
          </DropdownMenuItem>
        )}
        <DropdownMenuItem render={<Link to="/gerir" search={{}} />}><UsersIcon /> {textos.casca.pessoas}</DropdownMenuItem>
        {admin && <DropdownMenuItem render={<Link to="/config" />}><KeyRoundIcon /> {textos.config.abrir}</DropdownMenuItem>}
        <DropdownMenuItem render={<Link to="/ds" />}><PaletteIcon /> Design system</DropdownMenuItem>
        <DropdownMenuItem onClick={() => sair()}><LogOutIcon /> {textos.sessao.sair}</DropdownMenuItem>
      </DropdownMenuContent>
    </DropdownMenu>
  );
}
