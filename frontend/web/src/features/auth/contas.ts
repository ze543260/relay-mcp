import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect } from "react";
import { api } from "@/shared/api/cliente";

// Contas com usuário e senha (relay-api, /conta*). Cadastro só por convite de admin.

export interface RespostaLogin {
  nome: string;
  admin: boolean;
}

export interface Convite {
  id: number;
  email: string;
  /** Convite que dá senha a um nome que já existe. */
  nome: string | null;
  admin: boolean;
  por: string;
  criado: number;
  expira: number;
}

export interface ContaSenha {
  nome: string;
  email: string;
}

/** Token do link (vem no fragmento `#…`, que não vai ao servidor nem a logs). Sem efeito colateral: o StrictMode
 * roda inicializadores duas vezes. */
export const tokenDoLink = (): string => decodeURIComponent(window.location.hash.replace(/^#/, "")).trim();

/** Tira o token da barra de endereço (e do histórico) depois de lido. */
export function useLimparLink(): void {
  useEffect(() => {
    if (window.location.hash) window.history.replaceState(window.history.state, "", window.location.pathname);
  }, []);
}

export const verConvite = (token: string, sinal?: AbortSignal) =>
  api<{ email: string; nome: string | null }>("/conta/convite", { metodo: "POST", corpo: { token }, sinal });

export const aceitarConvite = (token: string, nome: string, senha: string) =>
  api<RespostaLogin>("/conta/convite/aceitar", { metodo: "POST", corpo: { token, nome, senha } });

export const pedirNovaSenha = (email: string) => api<{ ok: true }>("/conta/esqueci", { metodo: "POST", corpo: { email } });

export const redefinirSenha = (token: string, senha: string) =>
  api<RespostaLogin>("/conta/redefinir", { metodo: "POST", corpo: { token, senha } });

export function useConvites(ativo: boolean) {
  return useQuery({
    queryKey: ["convites"],
    queryFn: ({ signal }) => api<{ convites: Convite[] }>("/conta/convites", { sinal: signal }).then((r) => r.convites),
    enabled: ativo,
  });
}

export function useContasSenha(ativo: boolean) {
  return useQuery({
    queryKey: ["contas-senha"],
    queryFn: ({ signal }) => api<{ contas: ContaSenha[] }>("/conta/contas", { sinal: signal }).then((r) => r.contas),
    enabled: ativo,
  });
}

export function useConvidar() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (dados: { email: string; nome: string | null; admin: boolean }) =>
      api<Convite>("/conta/convites", { metodo: "POST", corpo: dados }),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["convites"] }),
  });
}

export function useCancelarConvite() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (id: number) => api<void>(`/conta/convites/${id}`, { metodo: "DELETE" }),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["convites"] }),
  });
}
