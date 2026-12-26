package dev.josev.relay.chamadas

import android.Manifest
import android.annotation.SuppressLint
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.hardware.display.DisplayManager
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.util.DisplayMetrics
import android.util.Log
import android.view.Display
import androidx.core.content.ContextCompat
import com.twilio.audioswitch.AudioDevice
import dev.josev.relay.dados.ErroRelay
import dev.josev.relay.dados.RelayApi
import io.livekit.android.LiveKit
import io.livekit.android.RoomOptions
import io.livekit.android.audio.ScreenAudioCapturer
import io.livekit.android.events.DisconnectReason
import io.livekit.android.events.RoomEvent
import io.livekit.android.events.collect
import io.livekit.android.room.Room
import io.livekit.android.room.participant.AudioTrackPublishDefaults
import io.livekit.android.room.participant.AudioTrackPublishOptions
import io.livekit.android.room.participant.BackupVideoCodec
import io.livekit.android.room.participant.Participant
import io.livekit.android.room.participant.RemoteParticipant
import io.livekit.android.room.participant.VideoTrackPublishDefaults
import io.livekit.android.room.participant.VideoTrackPublishOptions
import io.livekit.android.room.track.CameraPosition
import io.livekit.android.room.track.CustomVideoPreset
import io.livekit.android.room.track.LocalAudioTrack
import io.livekit.android.room.track.LocalAudioTrackOptions
import io.livekit.android.room.track.LocalScreencastVideoTrack
import io.livekit.android.room.track.LocalTrackPublication
import io.livekit.android.room.track.LocalVideoTrack
import io.livekit.android.room.track.LocalVideoTrackOptions
import io.livekit.android.room.track.RemoteAudioTrack
import io.livekit.android.room.track.Track
import io.livekit.android.room.track.VideoCaptureParameter
import io.livekit.android.room.track.VideoCodec
import io.livekit.android.room.track.VideoEncoding
import io.livekit.android.room.track.VideoPreset169
import io.livekit.android.room.track.VideoTrack
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.channels.BufferOverflow
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableSharedFlow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharedFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asSharedFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.contentOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import java.io.IOException

enum class Fase { OCIOSA, CONECTANDO, CONECTADA, RECONECTANDO }

data class Pessoa(
    val id: String, val nome: String, val eu: Boolean, val falando: Boolean, val microfone: Boolean,
    val camera: VideoTrack?, val tela: VideoTrack?, val somTela: Boolean, val volume: Volume,
)

/** Transcrição ligada nesta chamada (vem dos metadados da sala; todos recebem igual). `desde` em segundos. */
data class Transcricao(val por: String, val desde: Long)

data class Saida(val nome: String, val tipo: Tipo, val dispositivo: AudioDevice) {
    enum class Tipo { ALTO_FALANTE, FONE, BLUETOOTH, OUVIDO }
}

data class EstadoChamada(
    val fase: Fase = Fase.OCIOSA,
    val sala: String = "",
    val titulo: String = "",
    val pessoas: List<Pessoa> = emptyList(),
    val microfone: Boolean = false,
    val camera: Boolean = false,
    val cameraFrontal: Boolean = true,
    val compartilhando: Boolean = false,
    val transcricao: Transcricao? = null,
    val saidas: List<Saida> = emptyList(),
    val saidaAtual: Saida.Tipo? = null,
    /** Esta chamada está em [ModoSom.ALTA]; sem fone ela fica em voz, mesmo com a alta escolhida. */
    val somAlto: Boolean = false,
) {
    val ativa get() = fase != Fase.OCIOSA
    /** Há vídeo para ver: a minha câmera, a de alguém ou a tela de alguém. */
    val comVideo get() = pessoas.any { it.camera != null || (it.tela != null && !it.eu) }
}

/**
 * Uma chamada por vez, fora das telas: continua ao trocar de sala, de aba ou de app (o [ServicoChamada] segura o
 * processo). Tudo roda na thread principal; quem chama não espera.
 */
@SuppressLint("StaticFieldLeak") // só guarda o contexto do aplicativo
object Chamadas {
    private const val TAG = "RelayChamada"
    private val escopo = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private val json = Json { ignoreUnknownKeys = true }

    private val _estado = MutableStateFlow(EstadoChamada())
    val estado: StateFlow<EstadoChamada> = _estado.asStateFlow()

    private val _avisos = MutableSharedFlow<String>(extraBufferCapacity = 4, onBufferOverflow = BufferOverflow.DROP_OLDEST)
    /** Mensagens de erro para mostrar à pessoa. */
    val avisos: SharedFlow<String> = _avisos.asSharedFlow()

    /** Sala do LiveKit em uso: as telas precisam dela para desenhar os vídeos. */
    var room: Room? = null
        private set
    private lateinit var ctx: Context
    private lateinit var prefs: PreferenciasChamada
    private var api: RelayApi? = null
    private var entrada: Job? = null
    private var eventos: Job? = null
    private var tela: LocalScreencastVideoTrack? = null
    private var somTela: ScreenAudioCapturer? = null
    private var iniciandoTela = false
    /** Abrir, fechar e republicar o microfone, um de cada vez. */
    private val microfone = Mutex()
    /** Tirou o fone em alta qualidade: o som vai para o alto-falante e voltaria como eco. */
    private val aoMudarFone = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(novos: Array<out AudioDeviceInfo>) = ajustarFiltros()
        override fun onAudioDevicesRemoved(tirados: Array<out AudioDeviceInfo>) = ajustarFiltros()
    }

    private fun tem(permissao: String) = ContextCompat.checkSelfPermission(ctx, permissao) == PackageManager.PERMISSION_GRANTED

    // --- entrar e sair --------------------------------------------------------

    /** Precisa ser chamada com o app na tela (o Android só deixa abrir o microfone assim). */
    fun entrar(contexto: Context, relay: RelayApi, sala: String, titulo: String) {
        val atual = _estado.value
        if (atual.ativa && atual.sala == sala) return
        sair()
        ctx = contexto.applicationContext
        prefs = PreferenciasChamada(ctx)
        ligar(relay, sala, titulo, comMicrofone = true)
    }

    private fun ligar(relay: RelayApi, sala: String, titulo: String, comMicrofone: Boolean) {
        val alta = prefs.modoSom == ModoSom.ALTA && Som.temFone(ctx)
        api = relay
        _estado.value = EstadoChamada(fase = Fase.CONECTANDO, sala = sala, titulo = titulo, somAlto = alta)
        ServicoChamada.iniciar(ctx)
        entrada = escopo.launch {
            try {
                val e = relay.entrarNaChamada(sala)
                val r = LiveKit.create(ctx, RoomOptions(
                    adaptiveStream = true, dynacast = true,
                    audioTrackCaptureDefaults = if (alta) Som.SEM_FILTROS else Som.VOZ,
                    audioTrackPublishDefaults = if (alta) Som.ENVIO_ALTA else Som.ENVIO_VOZ,
                    videoTrackCaptureDefaults = LocalVideoTrackOptions(captureParams = CAPTURA_CAMERA),
                ), Som.sobrescritas(alta))
                room = r
                if (alta) ctx.getSystemService(AudioManager::class.java).registerAudioDeviceCallback(aoMudarFone, null)
                eventos = escopo.launch { r.events.collect { ev -> if (r === room) aoEvento(r, ev) } }
                r.connect(relay.urlLiveKit(e.url), e.token)
                r.audioSwitchHandler?.registerAudioDeviceChangeListener { lista, escolhida -> escopo.launch { if (r === room) guardarSaidas(lista, escolhida) } }
                _estado.update { it.copy(fase = Fase.CONECTADA) }
                r.remoteParticipants.values.forEach(::aplicarVolume)
                sincronizar(r)
                // Sem microfone a pessoa fica só ouvindo; pode liberar depois pelo botão.
                if (!comMicrofone) return@launch
                if (tem(Manifest.permission.RECORD_AUDIO)) microfone.withLock { abrirMicrofone(r) } else _avisos.tryEmit("Você entrou só ouvindo: o Relay está sem acesso ao microfone.")
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Log.w(TAG, "não entrou em $sala", e)
                encerrar()
                _avisos.tryEmit(erroAoEntrar(e))
            }
        }
    }

    private fun erroAoEntrar(e: Exception): String = when {
        e is ErroRelay && e.status == 404 && e.codigo == "rota" -> "Este servidor não tem chamadas."
        e is ErroRelay && e.status >= 500 -> "As chamadas estão indisponíveis agora. Tente de novo em instantes."
        e is ErroRelay -> e.message ?: "Não deu para entrar na chamada."
        e is IOException -> "Sem conexão com o relay."
        else -> "Não deu para conectar na chamada. Confira a rede e tente de novo."
    }

    fun sair() {
        entrada?.cancel(); entrada = null
        encerrar()
    }

    private fun encerrar() {
        api = null
        _estado.value = EstadoChamada()
        soltarSala()
        if (::ctx.isInitialized) ServicoChamada.parar(ctx)
    }

    private fun soltarSala() {
        val r = room
        room = null
        eventos?.cancel(); eventos = null
        soltarTela()
        if (r != null) {
            ctx.getSystemService(AudioManager::class.java).unregisterAudioDeviceCallback(aoMudarFone)
            runCatching { r.disconnect() }
            // As telas ainda estão largando os vídeos: os recursos nativos saem um instante depois.
            escopo.launch { delay(1_000); runCatching { r.release() } }
        }
    }

    // --- eventos --------------------------------------------------------------

    private fun aoEvento(r: Room, ev: RoomEvent) {
        when (ev) {
            is RoomEvent.Reconnecting -> _estado.update { it.copy(fase = Fase.RECONECTANDO) }
            is RoomEvent.Reconnected -> { _estado.update { it.copy(fase = Fase.CONECTADA) }; sincronizar(r) }
            is RoomEvent.Disconnected -> if (_estado.value.fase != Fase.CONECTANDO) {
                encerrar()
                when (ev.reason) {
                    DisconnectReason.CLIENT_INITIATED -> Unit
                    DisconnectReason.DUPLICATE_IDENTITY -> _avisos.tryEmit("Você entrou nesta chamada por outro aparelho.")
                    else -> _avisos.tryEmit("A chamada caiu.")
                }
            }
            is RoomEvent.TrackSubscribed -> { (ev.participant as? RemoteParticipant)?.let(::aplicarVolume); sincronizar(r) }
            is RoomEvent.DataReceived, is RoomEvent.ConnectionQualityChanged -> Unit
            else -> sincronizar(r)
        }
    }

    private fun Participant.aberta(fonte: Track.Source) = getTrackPublication(fonte)?.let { !it.muted } == true
    private fun Participant.video(fonte: Track.Source) = getTrackPublication(fonte)?.takeIf { !it.muted }?.track as? VideoTrack
    private val Participant.id get() = identity?.value.orEmpty()

    private fun pessoa(p: Participant, eu: Boolean) = Pessoa(
        id = p.id, nome = p.name?.ifBlank { null } ?: p.id, eu = eu, falando = p.isSpeaking,
        microfone = p.aberta(Track.Source.MICROPHONE),
        camera = p.video(Track.Source.CAMERA), tela = p.video(Track.Source.SCREEN_SHARE),
        somTela = p.getTrackPublication(Track.Source.SCREEN_SHARE_AUDIO) != null,
        volume = if (eu) Volume() else prefs.volume(p.id),
    )

    private fun sincronizar(r: Room) {
        if (r !== room) return
        val eu = r.localParticipant
        _estado.update { antes ->
            antes.copy(
                pessoas = listOf(pessoa(eu, true)) + r.remoteParticipants.values.map { pessoa(it, false) },
                microfone = eu.aberta(Track.Source.MICROPHONE),
                camera = eu.aberta(Track.Source.CAMERA),
                compartilhando = tela != null,
                transcricao = lerTranscricao(r.metadata),
            )
        }
    }

    /** Lê `{"transcricao": {...}}` dos metadados da sala. Qualquer coisa estranha = desligada. */
    private fun lerTranscricao(metadados: String?): Transcricao? = runCatching {
        json.parseToJsonElement(metadados.orEmpty()).jsonObject["transcricao"]?.jsonObject?.let {
            Transcricao(it["por"]?.jsonPrimitive?.contentOrNull.orEmpty(), it["desde"]?.jsonPrimitive?.doubleOrNull?.toLong() ?: 0)
        }
    }.getOrNull()

    /** Executa uma ação da chamada em andamento; falha vira aviso, e o estado volta a refletir a sala. */
    private fun naChamada(falha: String, acao: suspend (Room) -> Unit) {
        val r = room ?: return
        escopo.launch {
            try {
                acao(r)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                Log.w(TAG, falha, e)
                if (r === room) _avisos.tryEmit(falha)
            }
            sincronizar(r)
        }
    }

    // --- microfone, câmera e som ----------------------------------------------

    private suspend fun abrirMicrofone(r: Room) {
        ServicoChamada.atualizar()
        if (!r.localParticipant.setMicrophoneEnabled(true)) throw IOException("microfone não publicado")
        sincronizar(r)
    }

    fun alternarMicrofone() = naChamada("Não deu para mudar o microfone.") { r ->
        microfone.withLock {
            if (r.localParticipant.aberta(Track.Source.MICROPHONE)) r.localParticipant.setMicrophoneEnabled(false) else abrirMicrofone(r)
        }
    }

    private fun trilhaMicrofone(r: Room) = r.localParticipant.getTrackPublication(Track.Source.MICROPHONE)?.track as? LocalAudioTrack

    /** Troca os filtros na hora e republica, que é o único jeito de mudar taxa e DTX. Microfone fechado continua fechado. */
    private suspend fun republicarMicrofone(r: Room, filtros: LocalAudioTrackOptions, envio: AudioTrackPublishDefaults) = microfone.withLock {
        val mic = trilhaMicrofone(r) ?: return@withLock
        val fechado = !r.localParticipant.aberta(Track.Source.MICROPHONE)
        mic.applyOptions(filtros).onFailure { Log.w(TAG, "filtros não mudaram", it) }
        r.localParticipant.unpublishTrack(mic, stopOnUnpublish = false)
        if (!r.localParticipant.publishAudioTrack(mic, AudioTrackPublishOptions(base = envio))) throw IOException("microfone não republicado")
        if (fechado) (r.localParticipant.getTrackPublication(Track.Source.MICROPHONE) as? LocalTrackPublication)?.muted = true
    }

    private fun ajustarFiltros() {
        val r = room ?: return
        if (_estado.value.somAlto) trilhaMicrofone(r)?.applyOptions(if (Som.temFone(ctx)) Som.SEM_FILTROS else Som.VOZ)
    }

    /**
     * Captura e saída de som nascem com a conexão: trocar o modo reconecta a pessoa por um instante. A chamada segue
     * para os outros; câmera e tela precisam ser religadas.
     */
    fun definirModoSom(m: ModoSom) {
        prefs.modoSom = m
        val e = _estado.value
        val relay = api ?: return
        if (e.fase != Fase.CONECTADA || (m == ModoSom.ALTA && Som.temFone(ctx)) == e.somAlto) return
        entrada?.cancel()
        soltarSala()
        ServicoChamada.atualizar(camera = false, tela = false)
        ligar(relay, e.sala, e.titulo, comMicrofone = e.microfone)
    }

    fun alternarCamera() = naChamada("Não deu para ligar a câmera.") { r ->
        val ligar = !r.localParticipant.aberta(Track.Source.CAMERA)
        if (ligar) {
            r.videoTrackPublishDefaults = envioCamera()
            ServicoChamada.atualizar(camera = true)
        }
        if (!r.localParticipant.setCameraEnabled(ligar) && ligar) throw IOException("câmera não publicada")
        if (!ligar) ServicoChamada.atualizar(camera = false)
    }

    /**
     * 540p a 24 quadros: no tamanho em que a câmera aparece quase não muda, e gasta bem menos que os 720p a 30 do SDK.
     * H.264 vai pelo codificador do aparelho; VP8 costuma ir pelo processador.
     */
    private val CAPTURA_CAMERA = VideoCaptureParameter(960, 540, 24)
    private fun envioCamera() = VideoTrackPublishDefaults(
        videoEncoding = VideoEncoding(900_000, CAPTURA_CAMERA.maxFps),
        simulcastLayers = listOf(VideoPreset169.H180),
        videoCodec = (if (h264PorHardware) VideoCodec.H264 else VideoCodec.VP8).codecName,
        backupCodec = if (h264PorHardware) BackupVideoCodec(VideoCodec.VP8.codecName) else null,
    )

    fun virarCamera() = naChamada("Não deu para virar a câmera.") { r ->
        val trilha = r.localParticipant.getTrackPublication(Track.Source.CAMERA)?.track as? LocalVideoTrack ?: return@naChamada
        val frontal = !_estado.value.cameraFrontal
        trilha.switchCamera(position = if (frontal) CameraPosition.FRONT else CameraPosition.BACK)
        _estado.update { it.copy(cameraFrontal = frontal) }
    }

    private fun aplicarVolume(p: RemoteParticipant) {
        val v = prefs.volume(p.id)
        fun definir(fonte: Track.Source, nivel: Float) =
            (p.getTrackPublication(fonte)?.track as? RemoteAudioTrack)?.setVolume(nivel.toDouble())
        definir(Track.Source.MICROPHONE, if (v.mudo) 0f else v.voz)
        definir(Track.Source.SCREEN_SHARE_AUDIO, v.tela)
    }

    /** Volume de um participante só para mim. */
    fun definirVolume(id: String, v: Volume) {
        val r = room ?: return
        prefs.gravarVolume(id, v)
        r.remoteParticipants.values.firstOrNull { it.id == id }?.let(::aplicarVolume)
        sincronizar(r)
    }

    private fun tipoDe(d: AudioDevice) = when (d) {
        is AudioDevice.BluetoothHeadset -> Saida.Tipo.BLUETOOTH
        is AudioDevice.WiredHeadset -> Saida.Tipo.FONE
        is AudioDevice.Speakerphone -> Saida.Tipo.ALTO_FALANTE
        is AudioDevice.Earpiece -> Saida.Tipo.OUVIDO
    }

    private fun guardarSaidas(lista: List<AudioDevice>, escolhida: AudioDevice?) = _estado.update { antes ->
        antes.copy(
            saidas = lista.map { d ->
                val tipo = tipoDe(d)
                Saida(when (tipo) {
                    Saida.Tipo.BLUETOOTH -> d.name.ifBlank { "Bluetooth" }
                    Saida.Tipo.FONE -> "Fone com fio"
                    Saida.Tipo.ALTO_FALANTE -> "Alto-falante"
                    Saida.Tipo.OUVIDO -> "Ouvido"
                }, tipo, d)
            },
            saidaAtual = escolhida?.let(::tipoDe),
        )
    }

    fun escolherSaida(s: Saida) { room?.audioSwitchHandler?.selectDevice(s.dispositivo) }

    // --- tela -----------------------------------------------------------------

    private val h264PorHardware by lazy {
        runCatching {
            livekit.org.webrtc.HardwareVideoEncoderFactory(null, false, false).supportedCodecs
                .any { it.name.equals(VideoCodec.H264.codecName, ignoreCase = true) }
        }.getOrDefault(false)
    }

    /** `permissao` é o resultado da janela "Começar a gravar ou transmitir" do Android. */
    fun compartilharTela(permissao: Intent, q: QualidadeTela, comSom: Boolean) {
        if (tela != null || iniciandoTela) return
        iniciandoTela = true
        naChamada("Não deu para compartilhar a tela.") { r ->
            var trilha: LocalScreencastVideoTrack? = null
            try {
                // O Android exige o serviço já marcado como "projeção" antes de a captura começar.
                ServicoChamada.atualizar(tela = true)
                val (maior, menor) = tamanhoDaTela().let { (l, a) -> tamanhoCaptura(l, a, q) }
                val nova = r.localParticipant.createScreencastTrack(
                    mediaProjectionPermissionResultData = permissao,
                    options = LocalVideoTrackOptions(isScreencast = true, captureParams = VideoCaptureParameter(maior, menor, q.fps)),
                ) { parada -> escopo.launch { if (tela === parada) pararTela() } } // parou pelo sistema (chip da barra, bloqueio)
                trilha = nova
                nova.startCapture()
                val ok = r.localParticipant.publishVideoTrack(nova, VideoTrackPublishOptions(
                    source = Track.Source.SCREEN_SHARE,
                    videoEncoding = VideoEncoding(q.bitrate, q.fps),
                    // Quem vê a tela pequena recebe esta camada. A padrão do SDK vai a 3 quadros por segundo e parece travada.
                    simulcastLayers = listOf(CustomVideoPreset(
                        VideoCaptureParameter(maior / 2, menor / 2, q.fps), VideoEncoding(q.bitrate / 3, q.fps),
                    )),
                    // VP8 é codificado por software, pesado demais em 1080p; fica de reserva para quem não abre H.264.
                    videoCodec = (if (h264PorHardware) VideoCodec.H264 else VideoCodec.VP8).codecName,
                    backupCodec = if (h264PorHardware) BackupVideoCodec(VideoCodec.VP8.codecName) else null,
                    degradationPreference = if (q.nitidez) livekit.org.webrtc.RtpParameters.DegradationPreference.MAINTAIN_RESOLUTION
                    else livekit.org.webrtc.RtpParameters.DegradationPreference.BALANCED,
                ))
                if (!ok || r !== room) throw IOException("tela não publicada")
                tela = nova
                if (comSom) ligarSomDoAparelho(r, nova)
            } catch (e: Exception) {
                if (tela == null) trilha?.let { t -> runCatching { t.stop() }; runCatching { t.dispose() } }
                ServicoChamada.atualizar(tela = false)
                throw e
            } finally {
                iniciandoTela = false
            }
        }
    }

    /** O som dos apps (vídeo, música, jogo) entra misturado no microfone: com ele fechado, também não vai. */
    @SuppressLint("MissingPermission")
    private suspend fun ligarSomDoAparelho(r: Room, trilha: LocalScreencastVideoTrack) {
        val mic = trilhaMicrofone(r)
        val captura = if (mic != null && tem(Manifest.permission.RECORD_AUDIO)) ScreenAudioCapturer.createFromScreenShareTrack(trilha) else null
        if (mic == null || captura == null) {
            _avisos.tryEmit("A tela está indo sem o som do aparelho: abra o microfone e compartilhe de novo.")
            return
        }
        mic.setAudioBufferCallback(captura)
        somTela = captura
        if (_estado.value.somAlto) return
        try {
            republicarMicrofone(r, Som.COM_MUSICA, Som.ENVIO_ALTA)
        } catch (e: IOException) {
            Log.w(TAG, "som do aparelho com a qualidade de voz", e) // a tela já está no ar: não derruba por isso
            microfone.withLock { abrirMicrofone(r) }
        }
    }

    fun pararTela() {
        val r = room ?: return
        val tinhaSom = somTela != null
        soltarTela()
        ServicoChamada.atualizar(tela = false)
        sincronizar(r)
        if (tinhaSom && !_estado.value.somAlto) naChamada("Não deu para voltar o microfone: feche e abra de novo.") {
            republicarMicrofone(it, Som.VOZ, Som.ENVIO_VOZ)
        }
    }

    private fun soltarTela() {
        val t = tela
        tela = null
        val r = room
        somTela?.let { captura ->
            runCatching { r?.let(::trilhaMicrofone)?.setAudioBufferCallback(null) }
            runCatching { captura.releaseAudioResources() }
        }
        somTela = null
        if (t != null) {
            if (r != null) runCatching { r.localParticipant.unpublishTrack(t) } else runCatching { t.stop() }
            escopo.launch { delay(1_000); runCatching { t.dispose() } } // a prévia ainda pode estar na tela
        }
    }

    private fun tamanhoDaTela(): Pair<Int, Int> {
        val m = DisplayMetrics()
        @Suppress("DEPRECATION")
        ctx.getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY).getRealMetrics(m)
        return m.widthPixels to m.heightPixels
    }

    // --- transcrição ----------------------------------------------------------

    fun transcrever(ligar: Boolean) = naChamada("Não deu para mudar a transcrição agora.") {
        try {
            api?.transcrever(_estado.value.sala, ligar)
        } catch (e: ErroRelay) {
            _avisos.tryEmit(e.message ?: "Não deu para mudar a transcrição agora.")
        }
    }
}
