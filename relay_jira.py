"""Leitura de tickets do Jira Cloud para o relay (só stdlib, só leitura).

O servidor usa isto para o cartão de ticket na conversa e no topo da sala `dev-123`.
Credenciais só por ambiente (nunca no repo):
  RELAY_JIRA_SITE      ex.: minha-empresa.atlassian.net
  RELAY_JIRA_EMAIL     conta dona do token
  RELAY_JIRA_TOKEN     token de API (id.atlassian.com → Security → API tokens)
  RELAY_JIRA_PROJETOS  chaves aceitas, separadas por vírgula (padrão: DEV)
Sem site/e-mail/token a integração fica desligada e o front mostra só o link.
"""
from __future__ import annotations

import base64
import json
import os
import re
import threading
import time
import urllib.error
import urllib.request
from collections import OrderedDict
from collections.abc import Callable

CACHE_S = 300.0        # ticket encontrado
CACHE_AUSENTE_S = 60.0  # 404: não existe ou o token não enxerga
CACHE_MAX = 500
TIMEOUT_S = 8.0
CHAVE_RE = re.compile(r"^([A-Z][A-Z0-9_]{1,9})-([1-9]\d{0,6})$")
CAMPOS = "summary,status,issuetype,priority,assignee,updated"


class JiraIndisponivel(Exception):
    """Jira não respondeu direito (rede, 401/403, 5xx). Não vai para o cache."""


class Jira:
    def __init__(self, site: str, email: str, token: str, projetos: list[str],
                 buscar: Callable[[str], dict | None] | None = None) -> None:
        site = site.strip().rstrip("/")
        self.site = site if site.startswith("https://") else f"https://{site.removeprefix('http://')}"
        self._auth = "Basic " + base64.b64encode(f"{email}:{token}".encode()).decode()
        self.projetos = sorted({p.strip().upper() for p in projetos if p.strip()})
        self._buscar = buscar or self._http
        self._cache: OrderedDict[str, tuple[float, dict | None]] = OrderedDict()
        self._trava = threading.Lock()

    @classmethod
    def do_ambiente(cls) -> "Jira | None":
        site, email, token = (os.environ.get(f"RELAY_JIRA_{k}", "").strip() for k in ("SITE", "EMAIL", "TOKEN"))
        if not (site and email and token):
            return None
        return cls(site, email, token, os.environ.get("RELAY_JIRA_PROJETOS", "DEV").split(","))

    def chave_valida(self, chave: str) -> str | None:
        """Normaliza (maiúsculas) e devolve a chave se for de um projeto aceito."""
        chave = chave.strip().upper()
        m = CHAVE_RE.match(chave)
        return chave if m and m.group(1) in self.projetos else None

    def ticket(self, chave: str) -> dict | None:
        """Ticket resumido, ou None se não existe/não é visível. Levanta JiraIndisponivel em falha do Jira."""
        agora = time.monotonic()
        with self._trava:
            item = self._cache.get(chave)
            if item and item[0] > agora:
                self._cache.move_to_end(chave)
                return item[1]
        dados = self._buscar(chave)
        resumo = self._resumir(chave, dados) if dados is not None else None
        with self._trava:
            self._cache[chave] = (agora + (CACHE_S if resumo else CACHE_AUSENTE_S), resumo)
            self._cache.move_to_end(chave)
            while len(self._cache) > CACHE_MAX:
                self._cache.popitem(last=False)
        return resumo

    def _http(self, chave: str) -> dict | None:
        req = urllib.request.Request(
            f"{self.site}/rest/api/3/issue/{chave}?fields={CAMPOS}",
            headers={"Authorization": self._auth, "Accept": "application/json"},
        )
        try:
            with urllib.request.urlopen(req, timeout=TIMEOUT_S) as r:
                return json.load(r)
        except urllib.error.HTTPError as e:
            if e.code == 404:
                return None
            raise JiraIndisponivel(f"Jira respondeu {e.code}") from None
        except (urllib.error.URLError, TimeoutError, ValueError) as e:
            raise JiraIndisponivel(f"Jira inacessível: {getattr(e, 'reason', e)}") from None

    def _resumir(self, chave: str, dados: dict) -> dict:
        f = dados.get("fields") or {}
        status = f.get("status") or {}
        return {
            "chave": dados.get("key", chave),
            "titulo": str(f.get("summary") or ""),
            "status": str(status.get("name") or ""),
            # new | indeterminate | done: dá a cor do selo sem depender do nome do status (que é traduzido)
            "categoria": str((status.get("statusCategory") or {}).get("key") or ""),
            "tipo": str((f.get("issuetype") or {}).get("name") or ""),
            "prioridade": str((f.get("priority") or {}).get("name") or ""),
            "responsavel": str((f.get("assignee") or {}).get("displayName") or ""),
            "atualizado": str(f.get("updated") or ""),
            "url": f"{self.site}/browse/{dados.get('key', chave)}",
        }
