import { Link } from "@tanstack/react-router";
import { Button } from "@/components/ui/button";
import { AvatarPessoa } from "@/features/identidade/AvatarPessoa";
import { traduzirErro } from "@/shared/api/erros";
import { avisar } from "@/shared/lib/avisar";
import { haQuanto } from "@/shared/lib/formato";
import { textos } from "@/shared/lib/textos";
import { useDecidirPedido, usePedidos, type Pedido } from "./api";

const t = textos.pedidos;

/** Em Início, acima de "Esperam você": trabalho que outra pessoa quer dar aos seus agentes. Some quando não há nada. */
export function PedidosDosAgentes() {
  const { data } = usePedidos();
  const pendentes = (data ?? []).filter((p) => p.estado === "pendente");
  if (pendentes.length === 0) return null;
  return (
    <section className="min-w-0">
      <div className="mb-2.5"><h2 className="text-base font-semibold">{t.titulo(pendentes.length)}</h2><p className="text-[13px] text-muted-foreground">{t.ajuda}</p></div>
      <ul className="grid grid-cols-[minmax(0,1fr)] gap-2.5">{pendentes.map((p) => <CartaoPedido key={p.id} p={p} />)}</ul>
    </section>
  );
}

function CartaoPedido({ p }: { p: Pedido }) {
  const decidir = useDecidirPedido();
  const rodar = (acao: "aprovar" | "negar") =>
    decidir.mutate({ id: p.id, acao }, {
      onSuccess: (r) => avisar("sucesso", acao === "aprovar" ? t.aprovado(p.agente) : t.negado(r.repassado_a ?? null, p.de)),
      onError: (e) => avisar("erro", traduzirErro(e).mensagem),
    });
  const busca = p.msg_id ? { msg: p.msg_id } : p.tarefa_id ? { tarefa: p.tarefa_id } : {};
  return (
    <li className="flex flex-wrap items-center gap-x-3.5 gap-y-3 rounded-xl border border-primary/40 bg-card p-4">
      <AvatarPessoa nome={p.de} tamanho={40} />
      <div className="min-w-0 flex-[1_1_220px]">
        <p className="line-clamp-3 text-base leading-[22px] font-semibold [overflow-wrap:anywhere]">{p.resumo}</p>
        <p className="truncate text-muted-foreground">
          {t.linha(p.de, p.agente, p.tipo, p.sala, haQuanto(Date.parse(p.criado_em)))}
        </p>
      </div>
      <div className="flex w-full flex-wrap gap-2 sm:w-auto">
        <Button variant="ghost" className="h-11 px-3 md:h-9" render={<Link to="/s/$sala" params={{ sala: p.sala }} search={busca} />} nativeButton={false}>{t.ver}</Button>
        <Button variant="outline" className="h-11 px-3.5 md:h-9" disabled={decidir.isPending} onClick={() => rodar("negar")}>{t.negar}</Button>
        <Button className="h-11 px-3.5 md:h-9" disabled={decidir.isPending} onClick={() => rodar("aprovar")}>{t.aprovar}</Button>
      </div>
    </li>
  );
}
