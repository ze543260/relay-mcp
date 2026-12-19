import type { ReactNode } from "react";
import { Card, CardContent, CardDescription, CardHeader, CardTitle } from "@/components/ui/card";

/** Altura e fonte dos campos das telas de fora (toque confortável no celular). */
export const CAMPO = "h-11 text-base md:h-10 md:text-sm";

/** Moldura das telas de fora (entrar, convite, senha nova). */
export function TelaFora({ titulo, descricao, children }: { titulo: string; descricao: string; children: ReactNode }) {
  return (
    <main className="grid min-h-dvh place-items-center bg-background p-4">
      <Card className="w-full max-w-sm">
        <CardHeader>
          <CardTitle className="text-lg">{titulo}</CardTitle>
          <CardDescription>{descricao}</CardDescription>
        </CardHeader>
        <CardContent>{children}</CardContent>
      </Card>
    </main>
  );
}

export function ErroGeral({ mensagem }: { mensagem?: string | null }) {
  return mensagem ? <p role="alert" className="text-sm text-destructive">{mensagem}</p> : null;
}

