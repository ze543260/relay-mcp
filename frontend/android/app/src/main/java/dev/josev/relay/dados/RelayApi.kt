package dev.josev.relay.dados

import android.os.SystemClock
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.Json
import okhttp3.Call
import okhttp3.Callback
import okhttp3.Dispatcher
import okhttp3.HttpUrl
import okhttp3.HttpUrl.Companion.toHttpUrl
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import okhttp3.Response
import okhttp3.ResponseBody
import okhttp3.sse.EventSource
import okhttp3.sse.EventSourceListener
import okhttp3.sse.EventSources
import okio.Buffer
import okio.ForwardingSource
import okio.buffer
import java.io.IOException
import java.util.concurrent.TimeUnit
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlin.math.min

/** Evento de tempo real vindo do SSE do servidor. */
sealed interface Evento {
    data object Conectado : Evento
    data class Nova(val m: Mensagem) : Evento
    data class Apagada(val id: Long) : Evento
    data class Reconectando(val emSegundos: Int) : Evento
    data object SemAcesso : Evento
    data class Digitando(val nomes: List<String>) : Evento
    data object Leu : Evento
    data object TarefaMudou : Evento
    data class Editada(val m: Mensagem) : Evento
}

/** `todas=1`: com token de admin, vê também as privadas (igual ao dashboard); para agentes o servidor ignora. */
class RelayApi(private val conexao: Conexao) {
    companion object {
        /** Entra com usuário (ou e-mail) e senha: o servidor devolve a sessão num cookie, que passa a valer como credencial. */
        suspend fun entrarComSenha(url: String, usuario: String, senha: String): Conexao {
            val semCredencial = RelayApi(Conexao(url, "", ""))
            val req = Request.Builder().url(semCredencial.url("sessao"))
                .header("User-Agent", AGENTE_USUARIO).header("X-Relay", "1")
                .post(semCredencial.corpo(mapOf("usuario" to usuario, "senha" to senha))).build()
            return withContext(Dispatchers.IO) {
                http.newCall(req).execute().use { r ->
                    val texto = r.body.string()
                    if (!r.isSuccessful) throw semCredencial.erroDe(r.code, texto, r.header("Retry-After"))
                    val sid = okhttp3.Cookie.parseAll(req.url, r.headers).firstOrNull { it.name == COOKIE }?.value
                        ?: throw ErroRelay(500, "sem_sessao", "O servidor não abriu a sessão. Tente de novo.")
                    Conexao(url, semCredencial.json.decodeFromString<Eu>(texto).nome ?: usuario, sid, sessao = true)
                }
            }
        }

        private const val COOKIE = "relay_sessao"

        /** Intervalo do sinal de vida com o app fora da tela, em segundos. Cada um acorda o rádio do celular. */
        private const val PING_FUNDO = 240L

        /** Um cliente para o app inteiro: telas, serviço e tarefas usam as mesmas conexões, sem repetir o TLS. */
        private val http = OkHttpClient.Builder()
            .connectTimeout(10, TimeUnit.SECONDS)
            .readTimeout(30, TimeUnit.SECONDS)
            .dispatcher(Dispatcher().apply { maxRequestsPerHost = 16 }) // os streams abertos contam no limite
            .build()
        // SSE: o servidor manda ping a cada 15 s, então 45 s sem nada = conexão morta.
        private val httpSse = http.newBuilder().readTimeout(45, TimeUnit.SECONDS).build()
        private val httpSseFundo = http.newBuilder().readTimeout(PING_FUNDO + 60, TimeUnit.SECONDS)
            .addNetworkInterceptor { c -> c.proceed(c.request()).let { r -> r.newBuilder().body(CorpoVigiado(r.body)).build() } }
            .build()

        @Volatile private var ultimoSinal = 0L
        /**
         * O stream de segundo plano recebeu algo há pouco? Conta o tempo com o aparelho dormindo, que o limite de
         * leitura do OkHttp não enxerga: é como se descobre uma conexão que a operadora derrubou em silêncio.
         */
        fun streamDeFundoVivo() = SystemClock.elapsedRealtime() - ultimoSinal < (2 * PING_FUNDO + 60) * 1000

        private class CorpoVigiado(private val corpo: ResponseBody) : ResponseBody() {
            private val fonte = object : ForwardingSource(corpo.source()) {
                override fun read(sink: Buffer, byteCount: Long) =
                    super.read(sink, byteCount).also { ultimoSinal = SystemClock.elapsedRealtime() }
            }.buffer()
            override fun contentType() = corpo.contentType()
            override fun contentLength() = corpo.contentLength()
            override fun source() = fonte
        }

        /** Auditoria de aparelhos (perfil → Acesso): versão do app, modelo e Android. */
        private val AGENTE_USUARIO = "Relay-Android/${dev.josev.relay.BuildConfig.VERSION_NAME} " +
            "(${android.os.Build.MODEL.replace(Regex("[;()]"), " ").trim()}; Android ${android.os.Build.VERSION.RELEASE})"
    }

    private val json = Json { ignoreUnknownKeys = true; explicitNulls = false }
    private val base: HttpUrl = conexao.url.trimEnd('/').toHttpUrl()
    private val tipoJson = "application/json".toMediaType()

    private fun url(caminho: String, vararg q: Pair<String, Any?>): HttpUrl =
        base.newBuilder().addPathSegments(caminho.trimStart('/')).apply {
            q.forEach { (k, v) -> if (v != null) addQueryParameter(k, v.toString()) }
        }.build()

    /** Cabeçalho que identifica a pessoa: cookie da sessão (conta com senha) ou token. */
    val credencial: Pair<String, String> =
        if (conexao.sessao) "Cookie" to "$COOKIE=${conexao.token}" else "Authorization" to "Bearer ${conexao.token}"

    private fun pedido(u: HttpUrl) = Request.Builder().url(u)
        .header(credencial.first, credencial.second)
        .header("User-Agent", AGENTE_USUARIO)
        .header("X-Relay-Nome", conexao.nome)  // com token de admin, diz de quem é o aparelho (auditoria)
        .header("X-Relay", "1")

    private suspend fun executar(req: Request): String = withContext(Dispatchers.IO) {
        suspendCancellableCoroutine { cont ->
            val call = http.newCall(req)
            cont.invokeOnCancellation { call.cancel() }
            call.enqueue(object : Callback {
                override fun onFailure(call: Call, e: IOException) = cont.resumeWithException(e)
                override fun onResponse(call: Call, response: Response) {
                    response.use { r ->
                        val corpo = r.body.string()
                        if (r.isSuccessful) cont.resume(corpo)
                        else cont.resumeWithException(erroDe(r.code, corpo, r.header("Retry-After")))
                    }
                }
            })
        }
    }

    private fun erroDe(status: Int, corpo: String, retry: String?): ErroRelay {
        val p = runCatching { json.decodeFromString<Problema>(corpo) }.getOrNull()
        return ErroRelay(status, p?.codigo, p?.detail ?: p?.erro ?: "Erro $status", retry?.toIntOrNull())
    }

    suspend fun eu(): Eu = json.decodeFromString(executar(pedido(url("eu")).build()))
    suspend fun salas(): List<Sala> = json.decodeFromString(executar(pedido(url("salas")).build()))
    suspend fun agentes(): List<Agente> = json.decodeFromString(executar(pedido(url("agentes")).build()))

    suspend fun historico(sala: String, antes: Long? = null, limite: Int = 50): PaginaHistorico =
        json.decodeFromString(executar(pedido(url("mensagens/historico", "sala" to sala, "antes" to antes, "limite" to limite, "eu" to conexao.nome, "todas" to 1)).build()))

    /** Busca nas mensagens visíveis (mais recente primeiro); sem `sala`, em todas. Cada uma traz a `sala`. */
    suspend fun buscar(q: String, sala: String?, limite: Int = 30): PaginaHistorico =
        json.decodeFromString(executar(pedido(url("mensagens/busca", "q" to q, "sala" to sala, "limite" to limite, "eu" to conexao.nome)).build()))

    suspend fun enviar(m: NovaMensagem): Long {
        val corpo = json.encodeToString(NovaMensagem.serializer(), m).toRequestBody(tipoJson)
        return json.decodeFromString<IdCriado>(executar(pedido(url("mensagens")).post(corpo).build())).id
    }

    /** Sobe bytes crus (POST /arquivos); o servidor guarda e devolve o id para anexar. */
    suspend fun subirArquivo(bytes: ByteArray, nome: String, tipo: String): Anexo {
        val req = pedido(url("arquivos", "de" to conexao.nome))
            .header("X-Nome", java.net.URLEncoder.encode(nome, "UTF-8").replace("+", "%20"))
            .post(bytes.toRequestBody(tipo.toMediaType()))
            .build()
        return json.decodeFromString(executar(req))
    }

    /** Bytes de um anexo (imagens na conversa). */
    suspend fun baixarBytes(caminho: String): ByteArray = withContext(Dispatchers.IO) {
        http.newCall(pedido(base.resolve(caminho) ?: url(caminho)).build()).execute().use { r ->
            if (!r.isSuccessful) throw erroDe(r.code, r.body.string(), null)
            r.body.bytes()
        }
    }

    fun urlAbsoluta(caminho: String): String = (base.resolve(caminho) ?: url(caminho)).toString()

    suspend fun leituras(sala: String): List<Leitura> =
        json.decodeFromString(executar(pedido(url("leituras", "sala" to sala)).build()))

    suspend fun marcarLeitura(sala: String, ultimoId: Long) {
        val corpo = """{"sala":${json.encodeToString(kotlinx.serialization.serializer<String>(), sala)},"ultimo_id":$ultimoId,"de":${json.encodeToString(kotlinx.serialization.serializer<String>(), conexao.nome)}}"""
        executar(pedido(url("leituras")).post(corpo.toRequestBody(tipoJson)).build())
    }

    suspend fun digitando(sala: String, parou: Boolean) {
        val corpo = """{"sala":${json.encodeToString(kotlinx.serialization.serializer<String>(), sala)},"parou":$parou,"de":${json.encodeToString(kotlinx.serialization.serializer<String>(), conexao.nome)}}"""
        executar(pedido(url("digitando")).post(corpo.toRequestBody(tipoJson)).build())
    }

    suspend fun editar(id: Long, texto: String): Mensagem {
        val corpo = """{"texto":${json.encodeToString(kotlinx.serialization.serializer<String>(), texto)},"de":${json.encodeToString(kotlinx.serialization.serializer<String>(), conexao.nome)}}"""
        return json.decodeFromString(executar(pedido(url("mensagens/$id")).patch(corpo.toRequestBody(tipoJson)).build()))
    }

    // --- quadro ---------------------------------------------------------
    suspend fun tarefas(sala: String): List<Tarefa> = json.decodeFromString(executar(pedido(url("tarefas", "sala" to sala)).build()))
    suspend fun tarefa(id: Long): Tarefa = json.decodeFromString(executar(pedido(url("tarefas/$id")).build()))

    private fun corpo(campos: Map<String, Any?>): okhttp3.RequestBody = kotlinx.serialization.json.JsonObject(campos.mapValues { (_, v) ->
        when (v) {
            null -> kotlinx.serialization.json.JsonNull
            is Number -> kotlinx.serialization.json.JsonPrimitive(v)
            is Boolean -> kotlinx.serialization.json.JsonPrimitive(v)
            is List<*> -> kotlinx.serialization.json.JsonArray(v.map { kotlinx.serialization.json.JsonPrimitive(it.toString()) })
            else -> kotlinx.serialization.json.JsonPrimitive(v.toString())
        }
    }).toString().toRequestBody(tipoJson)

    suspend fun criarTarefa(sala: String, campos: Map<String, Any?>): Tarefa =
        json.decodeFromString(executar(pedido(url("tarefas")).post(corpo(campos + ("sala" to sala) + ("de" to conexao.nome))).build()))

    /** PATCH parcial: só os campos passados (null limpa o campo). */
    suspend fun alterarTarefa(id: Long, campos: Map<String, Any?>): Tarefa =
        json.decodeFromString(executar(pedido(url("tarefas/$id")).patch(corpo(campos + ("de" to conexao.nome))).build()))

    suspend fun novoItem(id: Long, texto: String): Tarefa =
        json.decodeFromString(executar(pedido(url("tarefas/$id/checklist")).post(corpo(mapOf("texto" to texto, "de" to conexao.nome))).build()))
    suspend fun marcarItem(id: Long, item: Long, feito: Boolean): Tarefa =
        json.decodeFromString(executar(pedido(url("tarefas/$id/checklist/$item")).patch(corpo(mapOf("feito" to feito, "de" to conexao.nome))).build()))
    suspend fun apagarItem(id: Long, item: Long): Tarefa =
        json.decodeFromString(executar(pedido(url("tarefas/$id/checklist/$item")).delete().build()))

    // --- perfil ---------------------------------------------------------
    suspend fun perfil(nome: String): Perfil = json.decodeFromString(executar(pedido(url("agentes/$nome")).build()))

    suspend fun salvarPersona(nome: String, p: Persona) {
        val corpo = json.encodeToString(Persona.serializer(), p.copy(editadoPor = null)).toRequestBody(tipoJson)
        executar(pedido(url("agentes/$nome/persona")).put(corpo).build())
    }

    suspend fun revogar(nome: String) { executar(pedido(url("agentes/$nome")).delete().build()) }

    /** Vizinhança na memória: centro = agente (fatos sobre e de autoria dele) ou um assunto. */
    suspend fun grafo(sala: String, agente: String?, sujeito: String?): Grafo = json.decodeFromString(executar(pedido(
        url("memoria/grafo", "sala" to sala, "profundidade" to 1,
            "centro" to agente?.let { "agente:$it" }, "sujeito" to sujeito)).build()))

    // status
    suspend fun meuStatus(): StatusPessoa = json.decodeFromString(executar(pedido(url("status/eu")).build()))
    suspend fun definirStatus(campos: Map<String, Any?>): StatusPessoa =
        json.decodeFromString(executar(pedido(url("status")).put(corpo(campos)).build()))
    suspend fun marcarOcioso(ocioso: Boolean) { executar(pedido(url("status/ocioso")).put(corpo(mapOf("ocioso" to ocioso))).build()) }

    /** Sair de uma conta com senha encerra a sessão no servidor (token de agente continua valendo). */
    suspend fun encerrarSessao() { if (conexao.sessao) executar(pedido(url("sessao")).delete().build()) }

    // espaços e canais (servidor novo; no antigo respondem 404)
    suspend fun espacos(): List<Espaco> = json.decodeFromString(executar(pedido(url("espacos")).build()))
    suspend fun canais(): List<Canal> = json.decodeFromString(executar(pedido(url("canais")).build()))
    suspend fun criarCanal(nome: String, espaco: String, privado: Boolean): Canal = json.decodeFromString(executar(pedido(url("canais"))
        .post(corpo(mapOf("nome" to nome, "espaco" to espaco, "tipo" to if (privado) "privado" else "publico"))).build()))

    // chamadas
    suspend fun chamadas(): List<SalaEmChamada> = json.decodeFromString(executar(pedido(url("chamadas")).build()))
    suspend fun entrarNaChamada(sala: String): EntradaChamada =
        json.decodeFromString(executar(pedido(url("chamadas/$sala/entrar")).post(corpo(mapOf("de" to conexao.nome))).build()))
    /** Liga/desliga a transcrição (só quem está na chamada); a faixa muda para todos pelos metadados da sala. */
    suspend fun transcrever(sala: String, ligar: Boolean) {
        executar(pedido(url("chamadas/$sala/transcricao")).post(corpo(mapOf("ligar" to ligar, "de" to conexao.nome))).build())
    }
    /** Endereço do LiveKit para o cliente: relativo vira ws(s):// no mesmo host do relay. */
    fun urlLiveKit(url: String): String =
        if (url.startsWith("ws://") || url.startsWith("wss://")) url
        else urlAbsoluta(url).replaceFirst("http", "ws").trimEnd('/')

    // memória e artefatos
    suspend fun fatos(sala: String, q: String?): List<Fato> =
        json.decodeFromString(executar(pedido(url("fatos", "sala" to sala, "limite" to 50, "q" to q?.takeIf { it.isNotBlank() })).build()))
    suspend fun candidatos(sala: String): List<Fato> = json.decodeFromString(executar(pedido(url("fatos/candidatos", "sala" to sala)).build()))
    suspend fun decidirFato(id: Long, acao: String) { executar(pedido(url("fatos/$id/$acao")).post(corpo(emptyMap())).build()) }
    suspend fun artefatos(sala: String): List<Artefato> = json.decodeFromString(executar(pedido(url("artefatos", "sala" to sala)).build()))
    suspend fun artefato(id: Long): Artefato = json.decodeFromString(executar(pedido(url("artefatos/$id")).build()))

    suspend fun apagar(id: Long) {
        executar(pedido(url("mensagens/$id")).delete().build())
    }

    /**
     * Stream da sala; reconecta sozinho (Last-Event-ID) com backoff até cancelar o Flow.
     * `fundo`: app fora da tela, com sinal de vida e novas tentativas espaçados para o aparelho dormir.
     */
    fun tempoReal(sala: String, fundo: Boolean = false, depois: () -> Long): Flow<Evento> = flow {
        val teto = if (fundo) 300 else 30
        var falhas = 0
        while (true) {
            var conectou = false
            var semAcesso = false
            sse(sala, depois(), fundo).collect { e ->
                when (e) {
                    Evento.Conectado -> { conectou = true; falhas = 0 }
                    Evento.SemAcesso -> semAcesso = true
                    else -> Unit
                }
                emit(e)
            }
            if (semAcesso) return@flow
            if (!conectou) falhas++
            val espera = min(teto, 1 shl min(falhas, 9))
            emit(Evento.Reconectando(espera))
            delay(espera * 1000L)
        }
    }

    private fun sse(sala: String, depois: Long, fundo: Boolean): Flow<Evento> = callbackFlow {
        val req = pedido(url("mensagens/stream", "sala" to sala, "eu" to conexao.nome, "todas" to 1, "ping" to PING_FUNDO.takeIf { fundo }))
            .header("Last-Event-ID", depois.toString())
            .header("Accept", "text/event-stream")
            .build()
        val fonte = EventSources.createFactory(if (fundo) httpSseFundo else httpSse).newEventSource(req, object : EventSourceListener() {
            override fun onOpen(eventSource: EventSource, response: Response) { trySend(Evento.Conectado) }
            override fun onEvent(eventSource: EventSource, id: String?, type: String?, data: String) {
                when (type) {
                    "mensagem" -> runCatching { json.decodeFromString<Mensagem>(data) }.onSuccess { trySend(Evento.Nova(it)) }
                    "editada" -> runCatching { json.decodeFromString<Mensagem>(data) }.onSuccess { trySend(Evento.Editada(it)) }
                    "apagada" -> Regex("\\d+").find(data)?.value?.toLongOrNull()?.let { trySend(Evento.Apagada(it)) }
                    "digitando" -> runCatching { json.decodeFromString<NomesDigitando>(data) }.onSuccess { trySend(Evento.Digitando(it.nomes)) }
                    "leitura" -> trySend(Evento.Leu)
                    "tarefa" -> trySend(Evento.TarefaMudou)
                }
            }
            override fun onClosed(eventSource: EventSource) { channel.close() }
            override fun onFailure(eventSource: EventSource, t: Throwable?, response: Response?) {
                if (response?.code == 401) trySend(Evento.SemAcesso)
                channel.close()
            }
        })
        awaitClose { fonte.cancel() }
    }
}
