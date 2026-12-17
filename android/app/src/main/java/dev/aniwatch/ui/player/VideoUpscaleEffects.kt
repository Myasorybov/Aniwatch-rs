package dev.aniwatch.ui.player

import android.content.Context
import android.opengl.GLES20
import androidx.annotation.OptIn
import androidx.media3.common.Effect
import androidx.media3.common.VideoFrameProcessingException
import androidx.media3.common.util.GlProgram
import androidx.media3.common.util.GlUtil
import androidx.media3.common.util.Size
import androidx.media3.common.util.UnstableApi
import androidx.media3.effect.BaseGlShaderProgram
import androidx.media3.effect.GlEffect
import androidx.media3.effect.GlShaderProgram
import java.util.concurrent.atomic.AtomicReference
import uniffi.aniwatch_ffi.FfiPlayerUpscaleMode

internal const val MAX_MOBILE_UPSCALE_W = 2560
internal const val MAX_MOBILE_UPSCALE_H = 1440

val AndroidUpscaleModes: List<FfiPlayerUpscaleMode> = listOf(
    FfiPlayerUpscaleMode.OFF,
    FfiPlayerUpscaleMode.HIGH_QUALITY,
    FfiPlayerUpscaleMode.ANIME4K_FAST,
    FfiPlayerUpscaleMode.ANIME4K_QUALITY,
    FfiPlayerUpscaleMode.ANIME4K_DENOISE,
)

fun normalizeAndroidUpscaleMode(mode: FfiPlayerUpscaleMode): FfiPlayerUpscaleMode =
    if (mode == FfiPlayerUpscaleMode.RTX_VSR) FfiPlayerUpscaleMode.HIGH_QUALITY else mode

fun upscaleModeLabel(mode: FfiPlayerUpscaleMode): String = when (normalizeAndroidUpscaleMode(mode)) {
    FfiPlayerUpscaleMode.OFF -> "Выкл"
    FfiPlayerUpscaleMode.HIGH_QUALITY -> "GPU HQ"
    FfiPlayerUpscaleMode.ANIME4K_FAST -> "Anime4K Fast"
    FfiPlayerUpscaleMode.ANIME4K_QUALITY -> "Anime4K HQ"
    FfiPlayerUpscaleMode.ANIME4K_DENOISE -> "Anime4K Soft"
    FfiPlayerUpscaleMode.RTX_VSR -> "GPU HQ"
}

fun upscaleModeShortLabel(mode: FfiPlayerUpscaleMode): String = when (normalizeAndroidUpscaleMode(mode)) {
    FfiPlayerUpscaleMode.OFF -> "Апскейл"
    FfiPlayerUpscaleMode.HIGH_QUALITY -> "GPU HQ"
    FfiPlayerUpscaleMode.ANIME4K_FAST -> "A4K Fast"
    FfiPlayerUpscaleMode.ANIME4K_QUALITY -> "A4K HQ"
    FfiPlayerUpscaleMode.ANIME4K_DENOISE -> "A4K Soft"
    FfiPlayerUpscaleMode.RTX_VSR -> "GPU HQ"
}

fun upscaleModeDescription(mode: FfiPlayerUpscaleMode): String = when (normalizeAndroidUpscaleMode(mode)) {
    FfiPlayerUpscaleMode.OFF -> "Стандартный аппаратный вывод Media3 без GPU-шейдеров (минимум расхода батареи)"
    FfiPlayerUpscaleMode.HIGH_QUALITY -> "Catmull-Rom 2× апскейл + Contrast Adaptive Sharpening (CAS)"
    FfiPlayerUpscaleMode.ANIME4K_FAST -> "Быстрый Anime4K: сужение контуров + адаптивная резкость для 60 fps"
    FfiPlayerUpscaleMode.ANIME4K_QUALITY -> "Двухпроходный Anime4K HQ: защита бликов, восстановление линий и 2× апскейл"
    FfiPlayerUpscaleMode.ANIME4K_DENOISE -> "Двухпроходный Anime4K Soft: шумоподавление сжатия (480p/720p) + 2× апскейл"
    FfiPlayerUpscaleMode.RTX_VSR -> "Catmull-Rom 2× апскейл + Contrast Adaptive Sharpening (CAS)"
}

fun nextAndroidUpscaleMode(current: FfiPlayerUpscaleMode): FfiPlayerUpscaleMode {
    val norm = normalizeAndroidUpscaleMode(current)
    val idx = AndroidUpscaleModes.indexOf(norm).coerceAtLeast(0)
    return AndroidUpscaleModes[(idx + 1) % AndroidUpscaleModes.size]
}

/**
 * Computes aspect-preserving, even output dimensions upscaled up to 2x within mobile GPU bounds.
 * Never downscales below the source resolution.
 */
fun computeUpscaleOutputSize(
    inputWidth: Int,
    inputHeight: Int,
    maxWidth: Int = MAX_MOBILE_UPSCALE_W,
    maxHeight: Int = MAX_MOBILE_UPSCALE_H,
): Pair<Int, Int> {
    if (inputWidth <= 0 || inputHeight <= 0) {
        val safeW = maxWidth.coerceAtLeast(2) and 1.inv()
        val safeH = maxHeight.coerceAtLeast(2) and 1.inv()
        return safeW to safeH
    }
    val capW = maxWidth.coerceAtLeast(inputWidth).coerceAtMost(maxOf(inputWidth, MAX_MOBILE_UPSCALE_W))
    val capH = maxHeight.coerceAtLeast(inputHeight).coerceAtMost(maxOf(inputHeight, MAX_MOBILE_UPSCALE_H))
    val scale = minOf(
        2.0,
        capW.toDouble() / inputWidth.toDouble(),
        capH.toDouble() / inputHeight.toDouble(),
    ).coerceAtLeast(1.0)
    val minW = inputWidth.coerceAtLeast(2) and 1.inv()
    val minH = inputHeight.coerceAtLeast(2) and 1.inv()
    val outW = ((inputWidth * scale).toInt() and 1.inv()).coerceAtLeast(minW)
    val outH = ((inputHeight * scale).toInt() and 1.inv()).coerceAtLeast(minH)
    return outW to outH
}

private fun modeToUniformValue(mode: FfiPlayerUpscaleMode): Float = when (normalizeAndroidUpscaleMode(mode)) {
    FfiPlayerUpscaleMode.OFF -> 0f
    FfiPlayerUpscaleMode.HIGH_QUALITY -> 1f
    FfiPlayerUpscaleMode.ANIME4K_FAST -> 2f
    FfiPlayerUpscaleMode.ANIME4K_QUALITY -> 3f
    FfiPlayerUpscaleMode.ANIME4K_DENOISE -> 4f
    FfiPlayerUpscaleMode.RTX_VSR -> 1f
}

/**
 * Thread-safe live mode holder read by Media3's GL thread on every frame so mode switches
 * take effect immediately with zero pipeline teardown or rebuffering.
 */
class UpscaleModeHolder(initial: FfiPlayerUpscaleMode) {
    private val current = AtomicReference(normalizeAndroidUpscaleMode(initial))

    fun get(): FfiPlayerUpscaleMode = current.get()

    fun set(mode: FfiPlayerUpscaleMode) {
        current.set(normalizeAndroidUpscaleMode(mode))
    }
}

@OptIn(UnstableApi::class)
fun buildVideoUpscaleEffects(
    modeHolder: UpscaleModeHolder,
    maxOutputWidth: Int,
    maxOutputHeight: Int,
): List<Effect> = listOf(
    AnimePreprocessEffect(modeHolder),
    AnimeUpscaleEffect(modeHolder, maxOutputWidth, maxOutputHeight),
)

@OptIn(UnstableApi::class)
private class AnimePreprocessEffect(
    private val modeHolder: UpscaleModeHolder,
) : GlEffect {
    override fun toGlShaderProgram(context: Context, useHdr: Boolean): GlShaderProgram =
        AnimePreprocessShaderProgram(modeHolder, useHdr)
}

@OptIn(UnstableApi::class)
private class AnimeUpscaleEffect(
    private val modeHolder: UpscaleModeHolder,
    private val maxOutputWidth: Int,
    private val maxOutputHeight: Int,
) : GlEffect {
    override fun toGlShaderProgram(context: Context, useHdr: Boolean): GlShaderProgram =
        AnimeUpscaleShaderProgram(modeHolder, maxOutputWidth, maxOutputHeight, useHdr)
}

@OptIn(UnstableApi::class)
private class AnimePreprocessShaderProgram(
    private val modeHolder: UpscaleModeHolder,
    private val useHdr: Boolean,
) : BaseGlShaderProgram(useHdr, /* texturePoolCapacity= */ 1) {

    private val glProgram: GlProgram = try {
        GlProgram(FULLSCREEN_VERTEX_SHADER, PREPROCESS_FRAGMENT_SHADER).apply {
            setBufferAttribute(
                "aFramePosition",
                GlUtil.getNormalizedCoordinateBounds(),
                GlUtil.HOMOGENEOUS_COORDINATE_VECTOR_SIZE,
            )
        }
    } catch (e: Exception) {
        throw VideoFrameProcessingException(e)
    }

    private var texelW = 1f / 1280f
    private var texelH = 1f / 720f

    override fun configure(inputWidth: Int, inputHeight: Int): Size {
        texelW = 1f / inputWidth.coerceAtLeast(1).toFloat()
        texelH = 1f / inputHeight.coerceAtLeast(1).toFloat()
        return Size(inputWidth, inputHeight)
    }

    override fun drawFrame(inputTexId: Int, presentationTimeUs: Long) {
        try {
            glProgram.use()
            glProgram.setSamplerTexIdUniform("uTexSampler", inputTexId, /* texUnitIndex= */ 0)
            glProgram.setFloatsUniform("uTexelSize", floatArrayOf(texelW, texelH))
            glProgram.setFloatUniform("uMode", modeToUniformValue(modeHolder.get()))
            glProgram.setFloatUniform("uIsHdr", if (useHdr) 1f else 0f)
            glProgram.bindAttributesAndUniforms()
            GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, /* first= */ 0, /* count= */ 4)
        } catch (e: GlUtil.GlException) {
            throw VideoFrameProcessingException(e, presentationTimeUs)
        }
    }

    override fun release() {
        super.release()
        try {
            glProgram.delete()
        } catch (e: GlUtil.GlException) {
            throw VideoFrameProcessingException(e)
        }
    }
}

@OptIn(UnstableApi::class)
private class AnimeUpscaleShaderProgram(
    private val modeHolder: UpscaleModeHolder,
    private val maxOutputWidth: Int,
    private val maxOutputHeight: Int,
    private val useHdr: Boolean,
) : BaseGlShaderProgram(useHdr, /* texturePoolCapacity= */ 1) {

    private val glProgram: GlProgram = try {
        GlProgram(FULLSCREEN_VERTEX_SHADER, UPSCALE_FRAGMENT_SHADER).apply {
            setBufferAttribute(
                "aFramePosition",
                GlUtil.getNormalizedCoordinateBounds(),
                GlUtil.HOMOGENEOUS_COORDINATE_VECTOR_SIZE,
            )
        }
    } catch (e: Exception) {
        throw VideoFrameProcessingException(e)
    }

    private var srcWidth = 1280f
    private var srcHeight = 720f
    private var texelW = 1f / 1280f
    private var texelH = 1f / 720f

    override fun configure(inputWidth: Int, inputHeight: Int): Size {
        val safeW = inputWidth.coerceAtLeast(1)
        val safeH = inputHeight.coerceAtLeast(1)
        srcWidth = safeW.toFloat()
        srcHeight = safeH.toFloat()
        texelW = 1f / srcWidth
        texelH = 1f / srcHeight
        val (outW, outH) = computeUpscaleOutputSize(safeW, safeH, maxOutputWidth, maxOutputHeight)
        return Size(outW, outH)
    }

    override fun drawFrame(inputTexId: Int, presentationTimeUs: Long) {
        try {
            glProgram.use()
            glProgram.setSamplerTexIdUniform("uTexSampler", inputTexId, /* texUnitIndex= */ 0)
            glProgram.setFloatsUniform("uTexSize", floatArrayOf(srcWidth, srcHeight))
            glProgram.setFloatsUniform("uTexelSize", floatArrayOf(texelW, texelH))
            glProgram.setFloatUniform("uMode", modeToUniformValue(modeHolder.get()))
            glProgram.setFloatUniform("uIsHdr", if (useHdr) 1f else 0f)
            glProgram.bindAttributesAndUniforms()
            GLES20.glDrawArrays(GLES20.GL_TRIANGLE_STRIP, /* first= */ 0, /* count= */ 4)
        } catch (e: GlUtil.GlException) {
            throw VideoFrameProcessingException(e, presentationTimeUs)
        }
    }

    override fun release() {
        super.release()
        try {
            glProgram.delete()
        } catch (e: GlUtil.GlException) {
            throw VideoFrameProcessingException(e)
        }
    }
}

private const val FULLSCREEN_VERTEX_SHADER = """#version 100
attribute vec4 aFramePosition;
varying vec2 vTexCoord;

void main() {
    gl_Position = aFramePosition;
    vTexCoord = aFramePosition.xy * 0.5 + 0.5;
}
"""

/**
 * Pass 1 (native video resolution):
 * - Modes 0, 1, 2 (Off, GPU HQ, Anime4K Fast): zero-cost single-tap passthrough.
 * - Mode 3 (Anime4K HQ): Highlight clamping (anti-ringing) + Sobel-guided ink-line restoration.
 * - Mode 4 (Anime4K Soft): Edge-preserving 3x3 bilateral denoise for compressed 480p/720p streams.
 */
private const val PREPROCESS_FRAGMENT_SHADER = """#version 100
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

uniform sampler2D uTexSampler;
uniform vec2 uTexelSize;
uniform float uMode;
uniform float uIsHdr;
varying vec2 vTexCoord;

float luma(vec3 c) {
    return dot(c, vec3(0.2126, 0.7152, 0.0722));
}

vec3 clampOutput(vec3 c) {
    if (uIsHdr > 0.5) {
        return max(c, vec3(0.0));
    }
    return clamp(c, 0.0, 1.0);
}

void main() {
    vec4 center = texture2D(uTexSampler, vTexCoord);
    if (uMode < 2.5) {
        gl_FragColor = center;
        return;
    }

    vec2 dx = vec2(uTexelSize.x, 0.0);
    vec2 dy = vec2(0.0, uTexelSize.y);

    vec3 tl = texture2D(uTexSampler, vTexCoord - dx - dy).rgb;
    vec3 tc = texture2D(uTexSampler, vTexCoord - dy).rgb;
    vec3 tr = texture2D(uTexSampler, vTexCoord + dx - dy).rgb;
    vec3 ml = texture2D(uTexSampler, vTexCoord - dx).rgb;
    vec3 mc = center.rgb;
    vec3 mr = texture2D(uTexSampler, vTexCoord + dx).rgb;
    vec3 bl = texture2D(uTexSampler, vTexCoord - dx + dy).rgb;
    vec3 bc = texture2D(uTexSampler, vTexCoord + dy).rgb;
    vec3 br = texture2D(uTexSampler, vTexCoord + dx + dy).rgb;

    if (uMode < 3.5) {
        // Anime4K HQ Pass 1: Clamp ringing highlights + directional line restoration.
        vec3 maxNbr = max(max(max(tl, tc), max(tr, ml)), max(max(mr, bl), max(bc, br)));
        vec3 minNbr = min(min(min(tl, tc), min(tr, ml)), min(min(mr, bl), min(bc, br)));
        vec3 clamped = min(mc, maxNbr + vec3(0.02));

        float lTl = luma(tl); float lTc = luma(tc); float lTr = luma(tr);
        float lMl = luma(ml); float lMc = luma(clamped); float lMr = luma(mr);
        float lBl = luma(bl); float lBc = luma(bc); float lBr = luma(br);

        float gx = (lTr + 2.0 * lMr + lBr) - (lTl + 2.0 * lMl + lBl);
        float gy = (lBl + 2.0 * lBc + lBr) - (lTl + 2.0 * lTc + lTr);
        float grad = sqrt(gx * gx + gy * gy);

        // Darken anime ink edges smoothly while keeping flat cel areas untouched.
        float avgL = (lTc + lMl + lMr + lBc) * 0.25;
        float lineMask = clamp((avgL - lMc) * 3.5, 0.0, 1.0) * smoothstep(0.04, 0.22, grad);
        vec3 restored = mix(clamped, minNbr, lineMask * 0.28);
        gl_FragColor = vec4(clampOutput(restored), center.a);
    } else {
        // Anime4K Soft Pass 1: Edge-preserving 3x3 bilateral denoise (removes MPEG mosquito noise).
        float invSigma2 = 1.0 / (0.045 * 0.045);
        vec3 sum = mc * 2.0;
        float wSum = 2.0;

        vec3 d1 = tc - mc; float w1 = exp(-dot(d1, d1) * invSigma2); sum += tc * w1; wSum += w1;
        vec3 d2 = bc - mc; float w2 = exp(-dot(d2, d2) * invSigma2); sum += bc * w2; wSum += w2;
        vec3 d3 = ml - mc; float w3 = exp(-dot(d3, d3) * invSigma2); sum += ml * w3; wSum += w3;
        vec3 d4 = mr - mc; float w4 = exp(-dot(d4, d4) * invSigma2); sum += mr * w4; wSum += w4;

        vec3 d5 = tl - mc; float w5 = 0.7 * exp(-dot(d5, d5) * invSigma2); sum += tl * w5; wSum += w5;
        vec3 d6 = tr - mc; float w6 = 0.7 * exp(-dot(d6, d6) * invSigma2); sum += tr * w6; wSum += w6;
        vec3 d7 = bl - mc; float w7 = 0.7 * exp(-dot(d7, d7) * invSigma2); sum += bl * w7; wSum += w7;
        vec3 d8 = br - mc; float w8 = 0.7 * exp(-dot(d8, d8) * invSigma2); sum += br * w8; wSum += w8;

        gl_FragColor = vec4(clampOutput(sum / max(wSum, 1e-5)), center.a);
    }
}
"""

/**
 * Pass 2 (upscaled target resolution):
 * - Mode 0 (Off): native bilinear passthrough.
 * - Mode 1 (GPU HQ): 5-tap optimized Catmull-Rom bicubic (anti-ringing) + AMD FidelityFX CAS.
 * - Mode 2 (Anime4K Fast): Catmull-Rom + Anime4K line thinning push + CAS.
 * - Mode 3 (Anime4K HQ): Catmull-Rom + strong Anime4K gradient line sharpening + CAS.
 * - Mode 4 (Anime4K Soft): Catmull-Rom + gentle line restoration + soft CAS.
 */
private const val UPSCALE_FRAGMENT_SHADER = """#version 100
#ifdef GL_FRAGMENT_PRECISION_HIGH
precision highp float;
#else
precision mediump float;
#endif

uniform sampler2D uTexSampler;
uniform vec2 uTexSize;
uniform vec2 uTexelSize;
uniform float uMode;
uniform float uIsHdr;
varying vec2 vTexCoord;

float luma(vec3 c) {
    return dot(c, vec3(0.2126, 0.7152, 0.0722));
}

vec3 clampOutput(vec3 c) {
    if (uIsHdr > 0.5) {
        return max(c, vec3(0.0));
    }
    return clamp(c, 0.0, 1.0);
}

// 5-tap hardware-bilinear Catmull-Rom bicubic (MJP / mpv formulation).
vec3 sampleCatmullRom(vec2 uv) {
    vec2 samplePos = uv * uTexSize;
    vec2 texPos1 = floor(samplePos - 0.5) + 0.5;
    vec2 f = samplePos - texPos1;
    vec2 f2 = f * f;
    vec2 f3 = f2 * f;

    vec2 w0 = f2 - 0.5 * (f3 + f);
    vec2 w1 = 1.5 * f3 - 2.5 * f2 + 1.0;
    vec2 w3 = 0.5 * (f3 - f2);
    vec2 w2 = 1.0 - w0 - w1 - w3;

    vec2 w12 = w1 + w2;
    vec2 offset12 = w2 / max(w12, vec2(1e-5));

    vec2 tc0  = (texPos1 - 1.0) * uTexelSize;
    vec2 tc12 = (texPos1 + offset12) * uTexelSize;
    vec2 tc3  = (texPos1 + 2.0) * uTexelSize;

    vec3 res = vec3(0.0);
    float wSum = 0.0;

    float a = w12.x * w0.y;
    res += texture2D(uTexSampler, vec2(tc12.x, tc0.y)).rgb * a;
    wSum += a;

    float b = w0.x * w12.y;
    res += texture2D(uTexSampler, vec2(tc0.x, tc12.y)).rgb * b;
    wSum += b;

    float c = w12.x * w12.y;
    res += texture2D(uTexSampler, vec2(tc12.x, tc12.y)).rgb * c;
    wSum += c;

    float d = w3.x * w12.y;
    res += texture2D(uTexSampler, vec2(tc3.x, tc12.y)).rgb * d;
    wSum += d;

    float e = w12.x * w3.y;
    res += texture2D(uTexSampler, vec2(tc12.x, tc3.y)).rgb * e;
    wSum += e;

    return res / max(wSum, 1e-5);
}

// AMD FidelityFX Contrast Adaptive Sharpening (mirrors desktop Aniwatch_CAS_Sharp.glsl).
vec3 applyCas(vec3 e, vec3 b, vec3 d, vec3 f, vec3 h, float sharpness) {
    vec3 minRgb = min(min(min(d, e), min(f, b)), h);
    vec3 maxRgb = max(max(max(d, e), max(f, b)), h);

    vec3 rcpMax = 1.0 / max(maxRgb, vec3(1e-5));
    vec3 amp = clamp(min(minRgb, max(1.0 - maxRgb, vec3(0.0))) * rcpMax, 0.0, 1.0);
    amp = sqrt(amp);

    float peak = -1.0 / mix(8.0, 5.0, clamp(sharpness, 0.0, 1.0));
    vec3 w = amp * peak;
    vec3 rcpW = 1.0 / (1.0 + 4.0 * w);

    return ((b + d + f + h) * w + e) * rcpW;
}

void main() {
    vec4 base = texture2D(uTexSampler, vTexCoord);
    if (uMode < 0.5) {
        gl_FragColor = base;
        return;
    }

    vec2 dx = vec2(uTexelSize.x, 0.0);
    vec2 dy = vec2(0.0, uTexelSize.y);

    vec3 b = texture2D(uTexSampler, vTexCoord - dy).rgb;
    vec3 d = texture2D(uTexSampler, vTexCoord - dx).rgb;
    vec3 f = texture2D(uTexSampler, vTexCoord + dx).rgb;
    vec3 h = texture2D(uTexSampler, vTexCoord + dy).rgb;

    vec3 minNbr = min(min(min(b, d), min(f, h)), base.rgb);
    vec3 maxNbr = max(max(max(b, d), max(f, h)), base.rgb);

    // Anti-ringing Catmull-Rom upscale.
    vec3 cr = sampleCatmullRom(vTexCoord);
    vec3 up = clamp(cr, minNbr, maxNbr);

    if (uMode < 1.5) {
        // GPU HQ: Catmull-Rom + CAS (0.65)
        vec3 sharp = applyCas(up, b, d, f, h, 0.65);
        gl_FragColor = vec4(clampOutput(sharp), base.a);
        return;
    }

    // Anime4K-inspired gradient-guided line thinning / sharpening.
    float lB = luma(b);
    float lD = luma(d);
    float lF = luma(f);
    float lH = luma(h);
    float lE = luma(up);

    vec2 grad = vec2(lF - lD, lH - lB);
    float gradMag = length(grad);

    float lineStrength = 0.24;
    float casStrength = 0.55;
    if (uMode >= 2.5 && uMode < 3.5) {
        // Anime4K HQ
        lineStrength = 0.34;
        casStrength = 0.72;
    } else if (uMode >= 3.5) {
        // Anime4K Soft (Denoise)
        lineStrength = 0.16;
        casStrength = 0.42;
    }

    vec3 refined = up;
    if (gradMag > 0.025) {
        vec2 dir = (grad / gradMag) * uTexelSize * 0.65;
        vec3 sPos = texture2D(uTexSampler, vTexCoord + dir).rgb;
        vec3 sNeg = texture2D(uTexSampler, vTexCoord - dir).rgb;
        float lPos = luma(sPos);
        float lNeg = luma(sNeg);

        // Push blurred fringe toward the sharper side of the cel outline.
        vec3 target = (lPos < lNeg) ? sPos : sNeg;
        float edgeWeight = smoothstep(0.025, 0.18, gradMag) * lineStrength;
        float darkerBias = (lE > min(lPos, lNeg)) ? 1.0 : 0.45;
        refined = mix(up, target, edgeWeight * darkerBias);
    }

    vec3 outRgb = applyCas(refined, b, d, f, h, casStrength);
    gl_FragColor = vec4(clampOutput(outRgb), base.a);
}
"""
