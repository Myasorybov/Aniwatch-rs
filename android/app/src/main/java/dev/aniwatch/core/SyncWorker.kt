package dev.aniwatch.core

import android.content.Context
import androidx.work.CoroutineWorker
import androidx.work.WorkerParameters

/**
 * Thin WorkManager trigger delegating background dataset refresh, pending sync flush,
 * and airing notifications to Rust Core.
 */
class SyncWorker(
    appContext: Context,
    params: WorkerParameters,
) : CoroutineWorker(appContext, params) {
    override suspend fun doWork(): Result = runCatching {
        val repo = AniwatchRepository(applicationContext)
        runCatching { repo.syncDataset() }
        runCatching { repo.refreshHome() }
        runCatching { repo.flushPendingSync() }
        runCatching { repo.syncAllWifiPeers(includeDownloads = false) }
        val prefs = applicationContext.getSharedPreferences("aniwatch_prefs", Context.MODE_PRIVATE)
        if (prefs.getBoolean("airing_notifications", true)) {
            val alerts = runCatching { repo.checkAiringNotifications() }.getOrDefault(emptyList())
            NotificationHelper.showAiringAlerts(applicationContext, alerts)
        }
        Result.success()
    }.getOrElse { Result.retry() }
}
