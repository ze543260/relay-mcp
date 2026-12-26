package dev.josev.relay.chamadas

import android.content.Context
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.MediaRecorder
import io.livekit.android.AudioOptions
import io.livekit.android.AudioType
import io.livekit.android.LiveKitOverrides
import io.livekit.android.room.participant.AudioTrackPublishDefaults
import io.livekit.android.room.track.LocalAudioTrackOptions

/** Como o som é capturado, enviado e tocado em cada modo. */
internal object Som {
    val VOZ = LocalAudioTrackOptions()
    val SEM_FILTROS = LocalAudioTrackOptions(noiseSuppression = false, echoCancellation = false, autoGainControl = false,
        highPassFilter = false, typingNoiseDetection = false)
    /** Som do aparelho misturado ao microfone: só o eco sai. Os outros filtros tratam música como ruído. */
    val COM_MUSICA = SEM_FILTROS.copy(echoCancellation = true)

    val ENVIO_VOZ = AudioTrackPublishDefaults(audioBitrate = 64_000)
    /** Sem DTX, que corta trechos baixos. */
    val ENVIO_ALTA = AudioTrackPublishDefaults(audioBitrate = 96_000, dtx = false)

    /**
     * Em alta, toca como mídia: em modo de ligação o fone Bluetooth cai para som de telefone. O microfone também
     * sai do caminho de ligação, que passa pelos filtros do fabricante.
     */
    fun sobrescritas(alta: Boolean) = LiveKitOverrides(audioOptions = AudioOptions(
        audioOutputType = if (alta) AudioType.MediaAudioType() else null,
        javaAudioDeviceModuleCustomizer = { b ->
            b.setEnableVolumeLogger(false) // acorda uma thread à toa durante a chamada
            if (alta) b.setAudioSource(MediaRecorder.AudioSource.MIC).setUseHardwareAcousticEchoCanceler(false).setUseHardwareNoiseSuppressor(false)
        },
    ))

    private val FONES = setOf(AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_USB_HEADSET,
        AudioDeviceInfo.TYPE_BLUETOOTH_A2DP, AudioDeviceInfo.TYPE_BLE_HEADSET, AudioDeviceInfo.TYPE_HEARING_AID)

    fun temFone(ctx: Context) = ctx.getSystemService(AudioManager::class.java)
        .getDevices(AudioManager.GET_DEVICES_OUTPUTS).any { it.type in FONES }
}
