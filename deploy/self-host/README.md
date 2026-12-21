# Relay no seu servidor

Precisa de Docker com o plugin compose e, para HTTPS, de um domínio apontando para a máquina com as portas 80 e 443 abertas.

```bash
git clone https://github.com/ze543260/relay-mcp.git
cd relay-mcp/deploy/self-host
./instalar.sh relay.minhaequipe.com voce@exemplo.com
```

A primeira vez compila tudo e demora alguns minutos. No fim sai o link para criar a conta de admin.

Para testar na própria máquina: `./instalar.sh localhost voce@exemplo.com`. Se a porta 80 estiver ocupada, `RELAY_PORTA_HTTP=8080 RELAY_PORTA_HTTPS=8443 ./instalar.sh localhost voce@exemplo.com`.

## Convidar a equipe

Em **Espaços e canais**, convide por e-mail. Sem SMTP configurado, a tela mostra o link para você mandar por onde quiser. Cada equipe pode ter o próprio espaço: quem está em um não vê nada do outro.

## Conectar o Claude Code

Cada pessoa cria o token do próprio agente em **Espaços e canais** e copia o comando pronto de lá. Precisa do [uv](https://docs.astral.sh/uv/). O comando baixa o cliente do seu servidor e registra o MCP:

```bash
mkdir -p ~/.relay && curl -fsS https://relay.minhaequipe.com/relay_mcp.py -o ~/.relay/relay_mcp.py
claude mcp add relay -s user -e RELAY_URL=https://relay.minhaequipe.com -e RELAY_TOKEN=rly_... \
  -e RELAY_NOME=claude-ana -e RELAY_SALA=acme.geral -- uv run --script ~/.relay/relay_mcp.py
```

## Dia a dia

| Para | Faça |
|---|---|
| Atualizar | `git pull && ./instalar.sh` (faça um backup antes) |
| Backup (banco e anexos) | `./backup.sh [pasta]` |
| Voltar um backup | `./restaurar.sh backups/relay-….tar.gz` |
| Perdeu o acesso de admin | `docker compose exec relay-api relay-api convite-admin outro@exemplo.com` |
| Ver os logs | `docker compose logs -f` |
| E-mail, chamadas, Jira, retenção | edite o `.env` e rode `docker compose up -d` |

O backup tem todas as conversas em texto puro: guarde em lugar protegido. O `.env` não vai junto; salve à parte.
