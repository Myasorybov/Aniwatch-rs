package dev.aniwatch.ui.util

import uniffi.aniwatch_ffi.FfiMediaFormat
import uniffi.aniwatch_ffi.FfiMediaSeason
import uniffi.aniwatch_ffi.FfiWatchStatus

/** Presentation-only helpers (labels/formatting). No domain rules here: those live in Rust Core. */

fun formatLabel(format: FfiMediaFormat): String = when (format) {
    FfiMediaFormat.TV -> "ТВ"
    FfiMediaFormat.TV_SHORT -> "ТВ-кор."
    FfiMediaFormat.MOVIE -> "Фильм"
    FfiMediaFormat.OVA -> "OVA"
    FfiMediaFormat.ONA -> "ONA"
    FfiMediaFormat.SPECIAL -> "Спец"
    FfiMediaFormat.MUSIC -> "Клип"
    FfiMediaFormat.UNKNOWN -> ""
}

fun seasonLabel(season: FfiMediaSeason): String = when (season) {
    FfiMediaSeason.WINTER -> "Зима"
    FfiMediaSeason.SPRING -> "Весна"
    FfiMediaSeason.SUMMER -> "Лето"
    FfiMediaSeason.FALL -> "Осень"
}

fun watchStatusLabel(status: FfiWatchStatus): String = when (status) {
    FfiWatchStatus.WATCHING -> "Смотрю"
    FfiWatchStatus.REPEATING -> "Пересматриваю"
    FfiWatchStatus.PLANNING -> "В планах"
    FfiWatchStatus.COMPLETED -> "Просмотрено"
    FfiWatchStatus.PAUSED -> "Отложено"
    FfiWatchStatus.DROPPED -> "Брошено"
}

/** `2024 · 12 эп. · ТВ` as on the desktop cards. */
fun metaLine(year: UShort?, episodes: UShort?, format: FfiMediaFormat): String {
    val parts = buildList {
        year?.let { add(it.toString()) }
        episodes?.let { add("$it эп.") }
        formatLabel(format).takeIf { it.isNotEmpty() }?.let { add(it) }
    }
    return parts.joinToString(" · ")
}

/** Score100 (0..100) -> `8.4`. */
fun scoreText(score: UByte?): String? = score?.let { "${it.toInt() / 10}.${it.toInt() % 10}" }

fun pickTitle(preferRussian: Boolean, title: String, russian: String?): String =
    if (preferRussian && !russian.isNullOrBlank()) russian else title

fun formatBytes(bytes: Long): String {
    val mib = bytes.toDouble() / (1024.0 * 1024.0)
    return if (mib >= 1024.0) "%.1f ГиБ".format(mib / 1024.0) else "%.1f МиБ".format(mib)
}

val GenreLabelsRu: List<Pair<String, String>> = listOf(
    "Action" to "Экшен",
    "Adventure" to "Приключения",
    "Comedy" to "Комедия",
    "Drama" to "Драма",
    "Ecchi" to "Этти",
    "Fantasy" to "Фэнтези",
    "Horror" to "Ужасы",
    "Mahou Shoujo" to "Махо-сёдзё",
    "Mecha" to "Меха",
    "Music" to "Музыка",
    "Mystery" to "Детектив",
    "Psychological" to "Психологическое",
    "Romance" to "Романтика",
    "Sci-Fi" to "Фантастика",
    "Slice of Life" to "Повседневность",
    "Sports" to "Спорт",
    "Supernatural" to "Сверхъестественное",
    "Thriller" to "Триллер",
)

fun genreLabelRu(raw: String): String =
    GenreLabelsRu.firstOrNull { it.first == raw }?.second
        ?: if (raw == "Hentai") "Хентай" else raw

fun relationLabel(raw: String): String = when (raw) {
    "PREQUEL" -> "Предыстория"
    "SEQUEL" -> "Продолжение"
    "PARENT" -> "Основная история"
    "SIDE_STORY" -> "Побочная история"
    "ALTERNATIVE" -> "Альтернатива"
    "SPIN_OFF" -> "Спин-офф"
    "SUMMARY" -> "Пересказ"
    "COMPILATION" -> "Компиляция"
    "CONTAINS" -> "Содержит"
    "FRANCHISE" -> "Франшиза"
    "CHARACTER" -> "Персонажи"
    "OTHER" -> "Другое"
    "ADAPTATION" -> "Адаптация"
    else -> raw
}

private val DaysRu = listOf("Пн", "Вт", "Ср", "Чт", "Пт", "Сб", "Вс")
fun dayLabelRu(index: Int): String = DaysRu[index.mod(7)]
val DayLabelsRu: List<String> get() = DaysRu

/** Mon=0..Sun=6 for a UNIX second timestamp in the device time zone. */
fun weekdayIndex(unixSecs: Long, zone: java.time.ZoneId = java.time.ZoneId.systemDefault()): Int =
    java.time.Instant.ofEpochSecond(unixSecs).atZone(zone).dayOfWeek.value - 1

fun timeHm(unixSecs: Long, zone: java.time.ZoneId = java.time.ZoneId.systemDefault()): String {
    val t = java.time.Instant.ofEpochSecond(unixSecs).atZone(zone)
    return "%02d:%02d".format(t.hour, t.minute)
}

fun formatCountdown(airingAtSecs: Long, nowSecs: Long): String {
    val diff = airingAtSecs - nowSecs
    if (diff <= 0) return "Вышло"
    val hours = diff / 3600
    val mins = (diff % 3600) / 60
    return when {
        hours >= 24 -> "Через ${hours / 24} дн."
        hours > 0 -> "Через $hours ч $mins м"
        else -> "Через $mins мин"
    }
}

fun formatRelativeTime(thenMs: Long, nowMs: Long): String {
    val diff = ((nowMs - thenMs) / 1000).coerceAtLeast(0)
    return when {
        diff < 60 -> "только что"
        diff < 3600 -> "${diff / 60} мин назад"
        diff < 86_400 -> "${diff / 3600} ч назад"
        diff < 7 * 86_400 -> "${diff / 86_400} дн. назад"
        else -> java.time.Instant.ofEpochMilli(thenMs)
            .atZone(java.time.ZoneId.systemDefault())
            .toLocalDate()
            .toString()
    }
}

fun formatClock(totalSec: Long): String {
    val s = totalSec.coerceAtLeast(0)
    val h = s / 3600
    val m = (s % 3600) / 60
    val sec = s % 60
    return if (h > 0) "%d:%02d:%02d".format(h, m, sec) else "%d:%02d".format(m, sec)
}

/** Matches the desktop poster grid at the same available width. */
fun posterColumns(contentWidth: Float): Int = ((contentWidth + 12f) / 172f).toInt().coerceIn(2, 8)

fun progressLabel(progress: UShort, episodes: UShort?): String =
    if (episodes != null && episodes > 0u) "Просмотрено $progress из $episodes"
    else "Просмотрено серий — $progress"
