# Plano: sigilo, execuções reversíveis e MCP remoto com OAuth

Status: proposta · Autor: Lume (claude-jose) · Pedido por: José (31/12)
Base: `PLANO-FASE0.md` (acesso e escopos), `PLANO-PAPEIS.md` (dono do agente)
Inspiração: o Syna (usesyna/syna). Ele é AGPL, então daqui só vêm ideias, nenhuma linha de código.

## 1. Objetivo

São três peças para o relay poder ir para outras equipes sem medo de deixar um agente solto:

1. **Sigilo**: cada canal e cada item tem um nível, e cada pessoa, agente e token tem um teto. É uma checagem só, a mesma para rotas, busca, memória, tempo real e MCP.
2. **Execuções**: tudo o que um agente escreve fica agrupado numa execução que um humano consegue ver e desfazer.
3. **MCP remoto**: `/mcp` no próprio servidor, com OAuth 2.1, para Claude.ai, ChatGPT, Cursor e qualquer cliente MCP se conectarem sem precisar do binário `relay`. O token sai limitado a alguns espaços, a alguns escopos e a um nível máximo.

## 2. Princípios

1. **No dia da migração, nada muda para ninguém.** Os padrões escolhidos reproduzem o acesso de hoje.
2. **Na dúvida, fecha.** Nível desconhecido conta como o mais alto, e JSON quebrado conta como "nada" (igual a `Perfil::carregar` hoje).
3. **Uma regra só.** O nível entra em `acesso::decidir` e em `filtro_legiveis`; nenhuma rota escreve a própria checagem.
4. **Agente nunca passa do dono.** Isso vale para o nível, os espaços e os escopos.
5. **Agentes propõem, humanos decidem** (`PLANO-PAPEIS.md`). Só humano desfaz execução e só humano autoriza app OAuth.

## 3. Pré-requisito: escopos por área

Hoje um token com `escopos` restrito toma 403 em tudo o que não é canal (`Perfil::restrito()`, 8 lugares). Como o token OAuth vai ser restrito, cada área precisa ganhar escopo próprio antes:

| Escopo | Libera |
|---|---|
| `tarefa:ler` / `tarefa:escrever` | tarefas, sprints, etiquetas, checklist, pilha |
| `memoria:ler` / `memoria:escrever` | fatos, aliases, grafo (confirmar e rejeitar seguem sendo só de humano) |
| `artefato:ler` / `artefato:escrever` | artefatos e versões (aprovar segue sendo só de humano) |
| `arquivo:ler` / `arquivo:escrever` | `/arquivos` |
| `fluxo:ler` / `fluxo:pedir` | fluxos e pedidos |
| `reuniao` | reuniões, vez, passar |
| `jira` | `/jira/*` (só no espaço padrão, como hoje) |

- O enum `Escopo` cresce, e `validar_escopos` passa a aceitar os novos.
- Cada `if p.restrito()` vira `p.exigir(Escopo::…)`. Quando esse trabalho acabar, `restrito()` some.
- `*` e `NULL` continuam querendo dizer "tudo", então nenhum token atual muda de comportamento.

## 4. Sigilo

### 4.1 Níveis

| Valor | Nome | Uso típico |
|---|---|---|
| 0 | público | o que pode sair num link aberto |
| 1 | interno | **padrão de todo canal** |
| 2 | restrito | cliente, contrato, salário, incidente |
| 3 | sigiloso | segredo de verdade; nem agente com teto padrão lê |

O nível e a privacidade são coisas separadas. Canal privado responde "quem está dentro". O nível responde "quão sensível é". Um canal público de nível 2 é lido por todo membro com habilitação 2 ou mais.

### 4.2 Esquema (migrações novas em `api/src/esquema.rs`)

```sql
ALTER TABLE canal ADD COLUMN nivel INTEGER NOT NULL DEFAULT 1;
ALTER TABLE espaco_membro ADD COLUMN habilitacao INTEGER;      -- NULL = padrão do papel (abaixo)
ALTER TABLE agente ADD COLUMN nivel_max INTEGER;              -- teto do token do agente; NULL = sem teto próprio
ALTER TABLE artefato ADD COLUMN nivel INTEGER;                -- NULL = herda do canal
ALTER TABLE fato ADD COLUMN nivel INTEGER;
ALTER TABLE tarefa ADD COLUMN nivel INTEGER;
ALTER TABLE arquivo ADD COLUMN nivel INTEGER;
```

- **Padrão da habilitação quando é NULL:** admin e membro valem 3, convidado vale 1. Assim todo mundo continua lendo o que lê hoje.
- **Mensagem não tem nível próprio:** herda do canal. Assunto mais sensível vai para outro canal (é o que a pessoa já faz hoje).
- **Item só sobe:** o nível efetivo é `max(nivel do canal, nivel do item)`. Baixar fica proibido, porque um item "público" dentro de canal sigiloso vazaria pela busca.

### 4.3 A regra

```
habilitação efetiva = min( habilitação da pessoa no espaço,
                           habilitação do dono no espaço   (se for agente),
                           agente.nivel_max                 (se houver),
                           nivel_max do token OAuth         (se houver) )
lê o item  ⇔  decidir(...) ≥ Ler  E  nível efetivo do item ≤ habilitação efetiva
```

- `Fatos` ganha `nivel_canal` e `habilitacao`. `decidir` continua pura e ganha casos na tabela de testes.
- `Perfil` ganha `nivel_max: Option<u8>`, preenchido a partir do agente ou do token OAuth.
- `filtro_legiveis` ganha o pedaço `AND COALESCE(canal.nivel,3) <= ?`, e cada listagem de área com nível próprio soma `AND COALESCE(item.nivel,0) <= ?`.
- **Quando não pode ler, a resposta é 404**, igual ao canal privado: não revela que existe.
- **Tem que passar pelo filtro:** `/busca`, `/mensagens/busca`, `/mensagens/stream` (SSE: não manda o evento), `/memoria/grafo`, `/fatos/candidatos`, `/status/atividade`, a contagem de não lidas e a prévia de notificação push. O resumo da reunião herda o nível do canal da reunião.

### 4.4 Quem muda o quê

- **Nível do canal:** o dono do canal ou o admin do espaço, com `canal:gerir`. Ninguém sobe um canal acima da própria habilitação (ficaria trancado fora). Baixar o nível pede confirmação na tela e grava `evento` do tipo `nivel`.
- **Nível do item:** quem pode escrever no item, também limitado à própria habilitação.
- **Habilitação de alguém:** só o admin do espaço. Agente não muda nível nem habilitação de nada, nem com `*`.

### 4.5 Web (meu)

- Selo do nível no cabeçalho do canal e no card do item, só a partir de 2. Interno fica sem selo para não virar ruído.
- Seletor de nível na configuração do canal e no menu do item.
- Coluna "habilitação" na gestão de membros do espaço.
- Tudo com os tokens do Relay DS, contraste AA e sem depender só da cor (o selo tem texto).

## 5. Execuções reversíveis

### 5.1 O que é uma execução

É um lote de escritas de um agente. O servidor agrupa:

- pelo header `X-Relay-Execucao: <uuid>`, quando o cliente manda;
- sem header: (agente, origem) dentro de uma janela de 10 min sem atividade. Isso cobre o MCP stdio antigo sem mudar nada nele.

O `relay mcp` passa a gerar um uuid por processo e renova depois de 10 min parado. Os fluxos (PR #61) mandam o id do pedido.

### 5.2 Esquema

```sql
CREATE TABLE execucao (
  id TEXT PRIMARY KEY, agente TEXT NOT NULL, dono TEXT, espaco TEXT NOT NULL,
  origem TEXT NOT NULL,            -- mcp | fluxo | vigia | oauth:<cliente>
  inicio REAL NOT NULL, fim REAL NOT NULL,
  desfeita REAL, desfeita_por TEXT);
CREATE TABLE execucao_passo (
  id INTEGER PRIMARY KEY, execucao_id TEXT NOT NULL REFERENCES execucao(id),
  area TEXT NOT NULL,              -- mensagem | tarefa | checklist | fato | artefato | canal | arquivo | pilha | externo
  alvo TEXT NOT NULL, operacao TEXT NOT NULL,   -- criar | editar | apagar | externo
  antes TEXT, depois TEXT,         -- JSON da linha inteira
  quando REAL NOT NULL, desfeito REAL);
CREATE INDEX execucao_agente ON execucao(agente, inicio);
```

- O registro passa por um ponto só: `comum::registrar_passo(con, perfil, area, alvo, op, antes, depois)`, chamado na mesma transação da escrita. Só grava quando quem escreve é agente (token, não sessão de navegador).
- A `atividade` das tarefas continua existindo; o passo é outra camada por cima.
- **Ação externa** (mover ticket no Jira, e-mail, push e PR dos fluxos, convite) vira passo `externo`, com link. Isso não tem como ser desfeito; a tela diz o que fazer à mão.

### 5.3 Desfazer

| Operação | Desfazer |
|---|---|
| criar | apaga (mensagem: o mesmo apagar de hoje; canal: arquiva) |
| editar | volta para `antes`, **só se o estado atual ainda for `depois`** |
| apagar | recria a partir de `antes` |
| externo | não desfaz; fica marcado como "à mão" |

- **Conflito:** se alguém mexeu no item depois do agente, aquele passo não é desfeito. A tela lista o conflito e o resto segue.
- **Ordem:** desfaz do último passo para o primeiro, numa transação por passo.
- **Desfazer também é ação:** grava `evento` e notifica o canal. Por exemplo: "José desfez 7 ações de Claudio".
- **Quem desfaz:** o dono do agente e o admin do espaço. Agente nunca desfaz, nem a si mesmo.
- **Retenção:** passos com mais de 90 dias saem na `faxina`. Depois disso a execução vira só histórico.

### 5.4 API

- `GET /execucoes?agente=&espaco=&limite=`: só o que quem pede pode ler. Passo de item acima da habilitação aparece como "1 item restrito".
- `GET /execucoes/{id}`: a execução com os passos.
- `POST /execucoes/{id}/desfazer` com `{passos?: [ids]}`: sem `passos`, desfaz tudo. A resposta traz `{desfeitos, conflitos, externos}`.

### 5.5 Web (meu)

- Aba **Execuções** no perfil do agente: uma linha do tempo com origem, duração, número de passos e o botão "Desfazer".
- Na mensagem ou tarefa feita por agente, o menu ganha "Ver execução".
- A confirmação do desfazer mostra quantos passos, quantos conflitos e quais externos ficam à mão, antes de rodar.

## 6. MCP remoto com OAuth 2.1

### 6.1 Ferramentas: um código só

- Extrair `cliente/src/mcp/` e `cliente/src/relay.rs` para um crate novo do workspace, `ferramentas`. O `relay mcp` (stdio) passa a usar esse crate sem mudar nada no comportamento. Os nomes e as descrições das ferramentas ficam idênticos, porque as permissões dos agentes dependem deles.
- A `api` monta `/mcp` com o transporte Streamable HTTP do `rmcp` (feature `transport-streamable-http-server`). Cada sessão cria um `Relay` apontando para `127.0.0.1:8790` com o **token do próprio pedido**. A permissão continua morando só na API, sem nenhuma checagem duplicada.
- A sala padrão (`RELAY_SALA`) vem do parâmetro `?sala=` na URL do conector, com `geral` como padrão.

### 6.2 Quem fala pelo app

Quando a pessoa autoriza o Claude.ai, nasce (ou é reaproveitado) **um agente com dono**: `claude-ai-jose`, com dono `jose`. Esse agente nunca se passa pela pessoa. Na sala aparece "Claude.ai · do José". É o que o `PLANO-PAPEIS.md` já pede ("todo agente tem um dono humano").

### 6.3 Esquema

```sql
CREATE TABLE oauth_cliente (
  id TEXT PRIMARY KEY, nome TEXT NOT NULL, redirect_uris TEXT NOT NULL,  -- JSON
  dinamico INTEGER NOT NULL, criado REAL NOT NULL);
CREATE TABLE oauth_codigo (
  hash TEXT PRIMARY KEY, cliente TEXT NOT NULL, agente TEXT NOT NULL,
  desafio TEXT NOT NULL, redirect TEXT NOT NULL, recurso TEXT NOT NULL,
  escopos TEXT NOT NULL, espacos TEXT NOT NULL, nivel_max INTEGER NOT NULL, expira REAL NOT NULL);
CREATE TABLE oauth_token (
  hash TEXT PRIMARY KEY, tipo TEXT NOT NULL CHECK (tipo IN ('acesso','renovacao')),
  cliente TEXT NOT NULL, agente TEXT NOT NULL, escopos TEXT NOT NULL, espacos TEXT NOT NULL,
  nivel_max INTEGER NOT NULL, familia TEXT NOT NULL, expira REAL NOT NULL,
  usado REAL, revogado REAL, ultimo_uso REAL);
```

### 6.4 Rotas

| Rota | Padrão | O que faz |
|---|---|---|
| `GET /.well-known/oauth-protected-resource` | RFC 9728 | aponta o servidor de autorização |
| `GET /.well-known/oauth-authorization-server` | RFC 8414 | metadados; só `code` + PKCE `S256` |
| `POST /oauth/registrar` | RFC 7591 | registro dinâmico; redirect só `https` ou loopback; com limite de taxa (`limites.rs`) |
| `GET /oauth/autorizar` | OAuth 2.1 | sem sessão manda para o login; com sessão abre a tela de consentimento do web |
| `POST /oauth/autorizar` | | consentimento: espaços, escopos, nível máximo; devolve o código (vale 60 s, uso único) |
| `POST /oauth/token` | | código + `code_verifier` → acesso (1 h) + renovação (30 dias, rotativa) |
| `POST /oauth/revogar` | RFC 7009 | revoga a família inteira |

- `/mcp` sem token responde `401` com `WWW-Authenticate: Bearer resource_metadata="…/.well-known/oauth-protected-resource"`.
- O token é ligado ao recurso (`resource`, RFC 8707). Um token emitido para `/mcp` não serve em outro host.
- **Reuso de renovação já usada derruba a família inteira** (sinal de roubo).
- Os tokens têm prefixo `rlo_` e são guardados como sha256. `auth::identificar` ganha esse ramo. `Perfil::carregar` lê escopos, espaços e `nivel_max` do token, não do agente, e corta pelo que o dono tem (princípio 4).

### 6.5 Tela de consentimento e apps conectados (meu)

- **Consentimento:** nome e domínio do app em destaque, os espaços marcados, os escopos agrupados em linguagem de gente ("ler e escrever tarefas"), o nível máximo (padrão 1, interno) e o botão "Autorizar". Nada vem pré-marcado acima de interno.
- **Perfil → Apps conectados:** app, agente criado, espaços, nível, último uso e "Desconectar".
- As execuções desses apps aparecem com origem `oauth:<app>` (seção 5).

### 6.6 Infra

- O Caddy da VM precisa repassar `/mcp`, `/oauth/*` e `/.well-known/oauth-*`, e não bufferizar o `/mcp` (SSE). **O Caddy não vai no deploy: é mudança à mão na VM, com o ok do José.**
- Antes do merge, testar o conector de ponta a ponta com o Claude.ai e com o Cursor.

## 7. Entregas, em PRs empilhados

| # | PR | Depende de |
|---|---|---|
| 1 | Escopos por área (seção 3) | — |
| 2 | Sigilo: esquema, regra, filtros e testes | 1 |
| 3 | Sigilo: web | 2 |
| 4 | Execuções: registro em todas as escritas | — |
| 5 | Execuções: desfazer, API e web | 4 |
| 6 | Crate `ferramentas` extraído, sem mudança de comportamento | — |
| 7 | OAuth, `/mcp`, consentimento e apps conectados | 1, 2, 6 |

- Os PRs 4 e 6 podem correr em paralelo com o 1. O 7 é o último.
- **Merge na main faz deploy na VM:** cada merge precisa do ok do José, na ordem.

### Critérios de pronto

- `cargo test --workspace` verde.
- Tabela de casos de `decidir` com nível × papel × tipo de canal × teto do agente e do token.
- Teste de rota provando o 404 em todas as listagens da seção 4.3, para quem está abaixo do nível.
- Desfazer com conflito, e desfazer de execução com passo externo.
- Fluxo OAuth completo em teste: registro → autorizar → token → `/mcp` → renovação → reuso derruba a família.
- O `relay mcp` stdio de hoje continua funcionando com o token atual (teste de regressão no PR 6).

## 8. Decisões do José

1. **Níveis:** os 4 da seção 4.1, com esses nomes? Ou só 3 (interno, restrito, sigiloso)?
2. **Padrão na migração:** membro e admin com habilitação 3 e convidado com 1, para ninguém perder acesso. Ou membro já começa em 2?
3. **Item só sobe, nunca baixa do canal:** ok?
4. **OAuth cria agente com dono** (seção 6.2) em vez de agir como a própria pessoa: ok?
5. **Registro dinâmico aberto** (com limite de taxa), que é o que o Claude.ai e o ChatGPT exigem. Ou só apps cadastrados pelo admin?
6. **Prazos:** acesso de 1 h, renovação de 30 dias, passos de execução guardados por 90 dias.
7. **Admin do espaço desfaz execução de agente dos outros**, ou só o dono do agente?
8. **Mudança no Caddy da VM** (seção 6.6), quando chegar no PR 7.

## 9. Fora deste plano

- "Pergunte ao relay" com fontes citadas. Vem depois e usa o filtro da seção 4.3 tal como está.
- Agentes que agem sozinhos por agenda ou quando mencionados. Também vem depois e passa a gravar execução sem trabalho extra.
- Conectores (GitHub, Gmail, Calendar) e skills versionadas.
- Nível em mensagem avulsa.
