import { useEffect, useLayoutEffect, useRef } from "react";
import type { Mensagem } from "@/shared/api/tipos";

/** Mensagens de todos os canais que eu leio (`sala=*`). Se cair de vez, as contagens seguem pela consulta periódica. */
export function useNovidades(ativo: boolean, aoChegar: (novas: Mensagem[], sala: string) => void) {
  const chegar = useRef(aoChegar);
  useLayoutEffect(() => { chegar.current = aoChegar; });
  useEffect(() => {
    if (!ativo || typeof EventSource === "undefined") return;
    const es = new EventSource("/mensagens/stream?sala=*");
    es.addEventListener("mensagem", (e) => {
      const m = JSON.parse((e as MessageEvent<string>).data) as Mensagem & { sala: string };
      chegar.current([m], m.sala);
    });
    return () => es.close();
  }, [ativo]);
}
