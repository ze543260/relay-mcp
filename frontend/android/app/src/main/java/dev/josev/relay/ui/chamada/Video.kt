package dev.josev.relay.ui.chamada

import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.wrapContentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.compose.LifecycleStartEffect
import dev.josev.relay.chamadas.Chamadas
import io.livekit.android.renderer.TextureViewRenderer
import io.livekit.android.room.track.RemoteVideoTrack
import io.livekit.android.room.track.Track
import io.livekit.android.room.track.VideoTrack
import io.livekit.android.room.track.video.VideoSinkVisibility

/** Pede sempre a tela inteira em 1080p: com o tamanho do vídeo no celular o servidor mandaria a camada pequena e o zoom borraria. */
private class TelaNitida : VideoSinkVisibility() {
    private var visivel = true
    fun mudar(v: Boolean) { visivel = v; notifyChanged() }
    override fun isVisible() = visivel
    override fun size() = Track.Dimensions(1920, 1080)
}

/** Vídeo de uma trilha. `preencher` corta as bordas (câmera); sem ele, cabe inteiro (tela). */
@Composable
fun VideoRtc(trilha: VideoTrack, modifier: Modifier = Modifier, preencher: Boolean = true, espelhar: Boolean = false) {
    val room = Chamadas.room ?: return
    key(trilha) {
        val nitida = remember { if (preencher) null else TelaNitida() }
        LifecycleStartEffect(nitida) {
            nitida?.mudar(true)
            onStopOrDispose { nitida?.mudar(false) }
        }
        AndroidView(
            factory = { ctx ->
                TextureViewRenderer(ctx).also { v ->
                    room.initVideoRenderer(v)
                    if (nitida != null && trilha is RemoteVideoTrack) trilha.addRenderer(v, nitida) else trilha.addRenderer(v)
                }
            },
            update = { it.setMirror(espelhar) },
            onRelease = { v -> runCatching { trilha.removeRenderer(v) }; v.release() },
            // Tamanho livre: o vídeo escolhe a própria proporção. Tamanho fixo: o renderizador corta para preencher.
            modifier = if (preencher) modifier.fillMaxSize() else modifier.wrapContentSize(),
        )
    }
}

/** Pinça para ampliar, arrastar para andar, toque duplo para ampliar e voltar. */
@Composable
fun Ampliavel(modifier: Modifier = Modifier, aoTocar: () -> Unit = {}, conteudo: @Composable () -> Unit) {
    var escala by remember { mutableFloatStateOf(1f) }
    var desvio by remember { mutableStateOf(Offset.Zero) }
    var tamanho by remember { mutableStateOf(IntSize.Zero) }
    fun limitar(o: Offset, e: Float): Offset {
        val x = tamanho.width * (e - 1) / 2
        val y = tamanho.height * (e - 1) / 2
        return Offset(o.x.coerceIn(-x, x), o.y.coerceIn(-y, y))
    }
    /** Mantém sob o dedo o ponto que estava sob o dedo. */
    fun ampliar(nova: Float, centro: Offset, arrasto: Offset = Offset.Zero) {
        val meio = Offset(tamanho.width / 2f, tamanho.height / 2f)
        val alvo = nova.coerceIn(1f, 6f)
        desvio = limitar((desvio - (centro - meio)) * (alvo / escala) + (centro - meio) + arrasto, alvo)
        escala = alvo
    }
    Box(
        modifier.clipToBounds().onSizeChanged { tamanho = it; desvio = limitar(desvio, escala) }
            .pointerInput(Unit) { detectTransformGestures { centro, arrasto, zoom, _ -> ampliar(escala * zoom, centro, arrasto) } }
            .pointerInput(aoTocar) {
                detectTapGestures(onTap = { aoTocar() }, onDoubleTap = { p -> ampliar(if (escala > 1.05f) 1f else 2.5f, p) })
            },
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.fillMaxSize().graphicsLayer {
            scaleX = escala; scaleY = escala; translationX = desvio.x; translationY = desvio.y
        }, contentAlignment = Alignment.Center) { conteudo() }
    }
}
