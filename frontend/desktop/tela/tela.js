// Conecta ao servidor guardado; sem ele (ou com ?trocar=1), pede o endereço. Quem troca a página é o app, ao conferir.
const ERROS = {
  endereco_invalido: "Esse endereço não é válido. Exemplo: relay.exemplo.com",
  sem_resposta: "O servidor não respondeu. Confira o endereço e a rede.",
  nao_eh_relay: "Esse endereço respondeu, mas não é um servidor do relay.",
};
const TENTAR_DE_NOVO_S = 5;

const el = (id) => document.getElementById(id);
const { chamar } = window.relayDesktop;
let espera = null;

function pedirEndereco(servidor, erro) {
  clearTimeout(espera);
  el("abrindo").hidden = true;
  el("conexao").hidden = false;
  el("erro").textContent = erro ?? "";
  el("endereco").value = servidor ?? "";
  el("endereco").select();
  el("endereco").focus();
}

/** Servidor guardado: insiste sozinho, porque o app costuma abrir antes da rede. */
async function reconectar(servidor) {
  el("abrindo").hidden = false;
  el("situacao").textContent = `Conectando a ${new URL(servidor).host}…`;
  try {
    await chamar("conectar", { endereco: servidor });
  } catch (falha) {
    if (falha === "nao_eh_relay") return pedirEndereco(servidor, ERROS.nao_eh_relay);
    el("situacao").textContent = `${new URL(servidor).host} não respondeu. Tentando de novo…`;
    espera = setTimeout(() => void reconectar(servidor), TENTAR_DE_NOVO_S * 1000);
  }
}

el("conexao").addEventListener("submit", async (e) => {
  e.preventDefault();
  const campo = el("endereco");
  el("conectar").disabled = true;
  el("conectar").textContent = "Conectando…";
  el("erro").textContent = "";
  campo.removeAttribute("aria-invalid");
  try {
    await chamar("conectar", { endereco: campo.value });
  } catch (falha) {
    el("erro").textContent = ERROS[falha] ?? ERROS.sem_resposta;
    campo.setAttribute("aria-invalid", "true");
    campo.focus();
  } finally {
    el("conectar").disabled = false;
    el("conectar").textContent = "Conectar";
  }
});

(async () => {
  const servidor = await chamar("servidor_salvo").catch(() => null);
  el("outro").addEventListener("click", () => pedirEndereco(servidor));
  if (!servidor || new URLSearchParams(location.search).has("trocar")) pedirEndereco(servidor);
  else void reconectar(servidor);
})();
