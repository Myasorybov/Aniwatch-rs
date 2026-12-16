package dev.aniwatch.core

import android.content.Context
import androidx.work.CoroutineWorker
import androidx.work.WorkerParameters

/**
 * Thin WorkManager trigger delegating background dataset & home refresh to Rust Core.
 */
class SyncWorker(
    appContext: Context,
    params: WorkerParameters,
) : CoroutineWorker(appContext, params) {
    override suspend fun doWork(): Result = runCatching {
        val repo = AniwatchRepository(applicationContext)
        repo.syncDataset()
        repo.refreshHome()
        Result.success()
    }.getOrElse { Result.retry() }
}
