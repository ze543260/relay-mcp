import { useCallback, useEffect, useRef, useState } from "react";
import type { Mensagem } from "@/shared/api/tipos";
import { gravar, ler } from "./armazenamento";
import { desktop } from "./desktop";
import { resumo } from "./formato";

const CHAVE = "relay-notificacoes";
const suportado = typeof window !== "undefined" && "Notification" in window;

/** No app, a janela em outra área de trabalho continua "visível": vale o foco. */
const ausente = (): boolean => document.hidden || (desktop() !== null && !document.hasFocus());

/** No navegador os avisos são pedidos pela pessoa; quem instalou o app já os espera. */
const querAvisos = (): boolean => (desktop() ? ler(CHAVE) !== "0" : ler(CHAVE) === "1");

/**
 * Aba em segundo plano: contador no título e notificação do sistema para
 * menção (@eu) ou mensagem privada para mim. Liga e desliga pelo menu do usuário.
 */
export function useAvisos(eu: string, titulo: string, abrirSala: (sala: string) => void) {
  const [ativas, setAtivas] = useState(() => suportado && Notification.permission === "granted" && querAvisos());
  const naoVistas = useRef(0);

  const atualizarTitulo = useCallback(() => {
    document.title = `${naoVistas.current > 0 ? `(${naoVistas.current}) ` : ""}${titulo} · Relay`;
  }, [titulo]);

  useEffect(() => {
    const aoVoltar = () => { if (!ausente()) { naoVistas.current = 0; atualizarTitulo(); } };
    document.addEventListener("visibilitychange", aoVoltar);
    window.addEventListener("focus", aoVoltar);
    atualizarTitulo();
    return () => {
      document.removeEventListener("visibilitychange", aoVoltar);
      window.removeEventListener("focus", aoVoltar);
    };
  }, [atualizarTitulo]);

  const aoChegar = useCallback((novas: Mensagem[], sala: string) => {
    if (!ausente()) return;
    const deOutros = novas.filter((m) => m.de !== eu);
    if (!deOutros.length) return;
    naoVistas.current += deOutros.length;
    atualizarTitulo();
    if (!ativas) return;
    const mencao = new RegExp(`@${eu.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\b`, "i");
    for (const m of deOutros.filter((x) => x.para === eu || mencao.test(x.texto))) {
      const n = new Notification(`${m.de}${m.para ? " (privado)" : ""} em #${sala}`, {
        body: resumo(m.texto, 160), tag: `relay-${m.id}`, icon: "/icone.svg",
      });
      n.onclick = () => { window.focus(); abrirSala(sala); n.close(); };
    }
  }, [eu, ativas, atualizarTitulo, abrirSala]);

  const alternar = useCallback(async () => {
    if (!suportado) return;
    if (ativas) { setAtivas(false); gravar(CHAVE, "0"); return; }
    const p = Notification.permission === "default" ? await Notification.requestPermission() : Notification.permission;
    const ok = p === "granted";
    setAtivas(ok);
    gravar(CHAVE, ok ? "1" : null);
  }, [ativas]);

  return { aoChegar, ativas, alternar, suportado, negadas: suportado && Notification.permission === "denied" };
}
