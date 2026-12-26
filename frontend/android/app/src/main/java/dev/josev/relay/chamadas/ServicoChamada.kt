package dev.josev.relay.chamadas

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.PowerManager
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import androidx.core.content.ContextCompat
import dev.josev.relay.MainActivity
import dev.josev.relay.R
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch

/**
 * Segura a chamada com o app fora da tela. O Android confere o tipo do serviço: microfone, câmera e projeção de
 * tela só funcionam em segundo plano se o serviço estiver marcado com cada um deles.
 */
class ServicoChamada : Service() {
    companion object {
        private const val TAG = "RelayChamada"
        private const val ID = 4243
        private const val CANAL = "chamada"
        private const val ACAO_MICROFONE = "dev.josev.relay.MICROFONE"
        private const val ACAO_PARAR_TELA = "dev.josev.relay.PARAR_TELA"
        private const val ACAO_SAIR = "dev.josev.relay.SAIR"
        const val EXTRA_ABRIR = "abrir_chamada"
        /** Rede de segurança: nenhuma chamada segura o aparelho acordado para sempre. */
        private const val LIMITE_ACORDADO = 8 * 60 * 60 * 1000L

        private var vivo: ServicoChamada? = null

        fun iniciar(ctx: Context) {
            runCatching { ContextCompat.startForegroundService(ctx, Intent(ctx, ServicoChamada::class.java)) }
                .onFailure { Log.w(TAG, "serviço não iniciou", it) }
        }

        /** Se o serviço ainda está nascendo, ele mesmo para ao ver que a chamada acabou (parar antes derrubaria o app). */
        fun parar(ctx: Context) { if (vivo != null) ctx.stopService(Intent(ctx, ServicoChamada::class.java)) }

        /** Acrescenta (ou tira) os usos do serviço; chamado antes de abrir a câmera ou capturar a tela. */
        fun atualizar(camera: Boolean? = null, tela: Boolean? = null) {
            val s = vivo ?: return
            camera?.let { s.comCamera = it }
            tela?.let { s.comTela = it }
            s.mostrar()
        }
    }

    private val escopo = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var comCamera = false
    private var comTela = false
    private var tipoAtual = -1
    private val energia by lazy { getSystemService(PowerManager::class.java) }
    /** A tela pode apagar numa chamada de voz; o processador precisa continuar atendendo a rede. */
    private val acordado by lazy { energia.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "relay:chamada").apply { setReferenceCounted(false) } }
    /** No ouvido, a tela apaga encostada no rosto. */
    private val noOuvido by lazy {
        if (!energia.isWakeLockLevelSupported(PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK)) null
        else energia.newWakeLock(PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK, "relay:ouvido").apply { setReferenceCounted(false) }
    }

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        vivo = this
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CANAL, "Chamada em andamento", NotificationManager.IMPORTANCE_LOW))
        mostrar()
        acordado.acquire(LIMITE_ACORDADO)
        escopo.launch {
            Chamadas.estado.map { it.ativa && it.saidaAtual == Saida.Tipo.OUVIDO && !it.comVideo }.distinctUntilChanged().collect { encostar ->
                if (encostar) noOuvido?.acquire(LIMITE_ACORDADO) else soltarOuvido()
            }
        }
        escopo.launch {
            Chamadas.estado.map { listOf(it.fase, it.titulo, it.pessoas.size, it.microfone, it.compartilhando) }.distinctUntilChanged()
                .collect { if (Chamadas.estado.value.ativa) mostrar() }
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACAO_MICROFONE -> Chamadas.alternarMicrofone()
            ACAO_PARAR_TELA -> Chamadas.pararTela()
            ACAO_SAIR -> Chamadas.sair()
        }
        // Todo startForegroundService precisa virar notificação, mesmo se a chamada já acabou.
        mostrar(sempre = true)
        if (!Chamadas.estado.value.ativa) stopSelf()
        return START_NOT_STICKY
    }

    override fun onDestroy() {
        if (vivo === this) vivo = null
        escopo.cancel()
        soltarOuvido()
        if (acordado.isHeld) acordado.release()
        super.onDestroy()
    }

    private fun soltarOuvido() { noOuvido?.let { if (it.isHeld) it.release(PowerManager.RELEASE_FLAG_WAIT_FOR_NO_PROXIMITY) } }

    private fun tem(permissao: String) = ContextCompat.checkSelfPermission(this, permissao) == PackageManager.PERMISSION_GRANTED

    private fun tipo(): Int {
        var t = ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
        if (comTela) t = t or ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION
        if (Build.VERSION.SDK_INT >= 30) {
            if (tem(Manifest.permission.RECORD_AUDIO)) t = t or ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
            if (comCamera && tem(Manifest.permission.CAMERA)) t = t or ServiceInfo.FOREGROUND_SERVICE_TYPE_CAMERA
        }
        return t
    }

    private fun mostrar(sempre: Boolean = false) {
        val n = notificacao()
        val t = tipo()
        if (t == tipoAtual && !sempre) {
            getSystemService(NotificationManager::class.java).notify(ID, n)
            return
        }
        runCatching { ServiceCompat.startForeground(this, ID, n, t); tipoAtual = t }.onFailure { e ->
            Log.w(TAG, "tipo $t recusado", e)
            // Fora da tela o Android pode recusar a troca: fica com o que já tinha (ou só com o som).
            if (tipoAtual == -1) runCatching {
                ServiceCompat.startForeground(this, ID, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK)
                tipoAtual = ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
            } else getSystemService(NotificationManager::class.java).notify(ID, n)
        }
    }

    private fun acao(nome: String, codigo: Int) = PendingIntent.getService(this, codigo,
        Intent(this, ServicoChamada::class.java).setAction(nome), PendingIntent.FLAG_IMMUTABLE)

    private fun notificacao(): Notification {
        val e = Chamadas.estado.value
        val abrir = PendingIntent.getActivity(this, 11,
            Intent(this, MainActivity::class.java).putExtra(EXTRA_ABRIR, true).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
        val texto = when {
            e.fase == Fase.CONECTANDO -> "Conectando…"
            e.fase == Fase.RECONECTANDO -> "Reconectando…"
            e.compartilhando -> "Compartilhando sua tela"
            e.pessoas.size <= 1 -> "Só você por enquanto"
            else -> "${e.pessoas.size} pessoas"
        }
        return NotificationCompat.Builder(this, CANAL)
            .setSmallIcon(R.drawable.ic_notificacao)
            .setContentTitle("Chamada em #${e.titulo}")
            .setContentText(texto)
            .setCategory(NotificationCompat.CATEGORY_CALL)
            .setOngoing(true).setSilent(true)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .setContentIntent(abrir)
            .apply {
                if (e.compartilhando) addAction(0, "Parar tela", acao(ACAO_PARAR_TELA, 12))
                addAction(0, if (e.microfone) "Fechar microfone" else "Abrir microfone", acao(ACAO_MICROFONE, 13))
                addAction(0, "Sair", acao(ACAO_SAIR, 14))
            }
            .build()
    }
}
