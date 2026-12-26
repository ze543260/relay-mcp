// Roda antes de cada página da janela principal. Dá ao web do relay o que ele não tem no navegador; ele descobre que
// está no app por `window.relayDesktop` (frontend/web/src/shared/lib/desktop.ts).
(() => {
  if (window.top !== window || window.relayDesktop) return;
  const dados = __DADOS__;
  const interno = () => window.__TAURI_INTERNALS__;
  const chamar = (comando, args) => interno().invoke(comando, args);

  /** Ouve um evento do app; devolve a função que para de ouvir. */
  const ouvir = (evento, aoChegar) => {
    let ativo = true;
    const handler = interno().transformCallback((e) => { if (ativo) aoChegar(e.payload); });
    const registro = chamar("plugin:event|listen", { event: evento, target: { kind: "Any" }, handler });
    registro.catch((e) => console.error("relay: evento", evento, e));
    return () => {
      ativo = false;
      void registro.then((eventId) => chamar("plugin:event|unlisten", { event: evento, eventId }));
    };
  };

  Object.defineProperty(window, "relayDesktop", { value: Object.freeze({ ...dados, chamar, ouvir }) });

  // A tela de conexão (dentro do app) não recebe avisos nem links.
  if (!/^https?:$/.test(location.protocol) || location.hostname === "tauri.localhost") return;

  // Avisos pelo sistema: o do WebKitGTK não diz em qual aviso a pessoa clicou.
  const abertos = new Map();
  let ultimo = 0;
  class Aviso extends EventTarget {
    static permission = "granted";
    static requestPermission() { return Promise.resolve("granted"); }
    onclick = null;
    #id = ++ultimo;
    constructor(titulo, { body = "" } = {}) {
      super();
      abertos.set(this.#id, this);
      if (abertos.size > 50) abertos.delete(abertos.keys().next().value);
      chamar("avisar", { id: this.#id, titulo: String(titulo), corpo: String(body) }).catch((e) => console.error("relay: aviso", e));
    }
    close() { abertos.delete(this.#id); }
  }
  Object.defineProperty(window, "Notification", { value: Aviso, configurable: true, writable: true });
  ouvir("aviso-clicado", (id) => {
    const aviso = abertos.get(id);
    if (!aviso) return;
    const clique = new Event("click");
    aviso.onclick?.(clique);
    aviso.dispatchEvent(clique);
  });

  // Link `relay://`: troca de tela sem recarregar (o roteador do web ouve o histórico).
  ouvir("abrir", (caminho) => {
    history.pushState(null, "", caminho);
    window.dispatchEvent(new PopStateEvent("popstate"));
  });
})();
