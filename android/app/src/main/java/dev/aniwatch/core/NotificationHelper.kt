package dev.aniwatch.core

import android.Manifest
import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.pm.PackageManager
import android.os.Build
import androidx.core.app.NotificationCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import uniffi.aniwatch_ffi.FfiAiringNotification

private const val AIRING_CHANNEL_ID = "aniwatch_airing"

/**
 * Posts local airing notifications for episodes belonging to tracked titles.
 */
object NotificationHelper {
    fun showAiringAlerts(context: Context, alerts: List<FfiAiringNotification>) {
        if (alerts.isEmpty()) return
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            ContextCompat.checkSelfPermission(context, Manifest.permission.POST_NOTIFICATIONS) !=
            PackageManager.PERMISSION_GRANTED
        ) {
            return
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val channel = NotificationChannel(
                AIRING_CHANNEL_ID,
                "Новые серии",
                NotificationManager.IMPORTANCE_DEFAULT,
            ).apply {
                description = "Оповещения о выходе серий из ваших списков"
            }
            val nm = context.getSystemService(NotificationManager::class.java)
            nm?.createNotificationChannel(channel)
        }
        val manager = NotificationManagerCompat.from(context)
        alerts.take(5).forEach { alert ->
            val notif = NotificationCompat.Builder(context, AIRING_CHANNEL_ID)
                .setSmallIcon(android.R.drawable.ic_media_play)
                .setContentTitle(alert.title)
                .setContentText("Вышла серия ${alert.episode}")
                .setAutoCancel(true)
                .build()
            val notifId = alert.mediaId.toInt() xor (alert.episode.toInt() shl 16)
            runCatching { manager.notify(notifId, notif) }
        }
    }
}
