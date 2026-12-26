package dev.josev.relay.chamadas

import android.content.Context
import androidx.core.content.edit
import kotlin.math.roundToInt

/** Qualidade do compartilhamento de tela, com os nomes do web (mais uma opção leve para dados móveis).
 * O SDK já começa enviando 90% do teto (somadas as duas camadas): teto alto demais perde pacotes e trava os primeiros segundos. */
enum class QualidadeTela(
    val rotulo: String, val detalhe: String, val maior: Int, val menor: Int, val fps: Int, val bitrate: Int,
    /** Sem banda ou CPU para tudo: true mantém a nitidez (texto), false equilibra com a fluidez. */
    val nitidez: Boolean,
) {
    LEVE("Leve", "720p · 15 fps, para dados móveis", 1280, 720, 15, 1_000_000, true),
    TEXTO("Texto e código", "até 1080p · 15 fps", 1920, 1080, 15, 2_500_000, true),
    FLUIDO("Fluido", "até 1080p · 60 fps", 1920, 1080, 60, 4_500_000, false),
}

/** Som da chamada, com os nomes do web. */
enum class ModoSom(val rotulo: String, val detalhe: String) {
    VOZ("Voz", "Tira ruído e eco. Para conversar."),
    ALTA("Alta qualidade", "Sem filtros, para música e voz com som cheio. Só com fone; no Bluetooth, usa o microfone do celular."),
}

/** Tamanho da captura (maior lado, menor lado): cabe no teto da qualidade, mantém a proporção e nunca amplia.
 * Múltiplo de 4: a camada menor tem a metade, e o codificador do aparelho recusa medida ímpar. */
fun tamanhoCaptura(largura: Int, altura: Int, q: QualidadeTela): Pair<Int, Int> {
    val maior = maxOf(largura, altura)
    val menor = minOf(largura, altura)
    // Celular é mais comprido que 16:9: quem manda é o lado menor; o maior só limita telas muito largas.
    val escala = minOf(1f, q.menor.toFloat() / menor, q.maior * 1.4f / maior)
    fun ajustar(v: Int) = ((v * escala).roundToInt() / 4 * 4).coerceAtLeast(4)
    return ajustar(maior) to ajustar(menor)
}

/** Volume de uma pessoa só para mim, lembrado entre chamadas. */
data class Volume(val voz: Float = 1f, val mudo: Boolean = false, val tela: Float = 1f)

/** Escolhas de chamada guardadas no aparelho. */
class PreferenciasChamada(ctx: Context) {
    private val p = ctx.getSharedPreferences("chamada", Context.MODE_PRIVATE)

    var qualidade: QualidadeTela
        get() = QualidadeTela.entries.firstOrNull { it.name == p.getString("qualidade", null) } ?: QualidadeTela.TEXTO
        set(v) = p.edit { putString("qualidade", v.name) }

    var modoSom: ModoSom
        get() = ModoSom.entries.firstOrNull { it.name == p.getString("modo_som", null) } ?: ModoSom.VOZ
        set(v) = p.edit { putString("modo_som", v.name) }

    var somDoAparelho: Boolean
        get() = p.getBoolean("som_aparelho", false)
        set(v) = p.edit { putBoolean("som_aparelho", v) }

    fun volume(id: String) = Volume(p.getFloat("voz:$id", 1f), p.getBoolean("mudo:$id", false), p.getFloat("tela:$id", 1f))
    fun gravarVolume(id: String, v: Volume) = p.edit {
        putFloat("voz:$id", v.voz); putBoolean("mudo:$id", v.mudo); putFloat("tela:$id", v.tela)
    }
}
