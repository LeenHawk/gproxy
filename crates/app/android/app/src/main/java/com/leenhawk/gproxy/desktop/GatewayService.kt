package com.leenhawk.gproxy.desktop

import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import android.os.Process
import android.util.Log
import androidx.core.app.NotificationCompat
import androidx.core.app.ServiceCompat
import kotlin.concurrent.thread

/** Android stops a process without a foreground service soon after its window is closed. */
class GatewayService : Service() {
    private var worker: Thread? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        notifications().createNotificationChannel(
            NotificationChannel(CHANNEL, "GPROXY", NotificationManager.IMPORTANCE_LOW)
        )
        val special = Build.VERSION.SDK_INT >= Build.VERSION_CODES.UPSIDE_DOWN_CAKE
        ServiceCompat.startForeground(
            this,
            RUNNING,
            notification(getString(R.string.starting)),
            if (special) ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE else 0,
        )
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        if (intent?.action == STOP) {
            stop()
            return START_NOT_STICKY
        }
        worker = thread { start() }
        return START_STICKY
    }

    private fun start() {
        try {
            Gateway.load(this)
            val address = Gateway.start()
            notifications().notify(RUNNING, notification(getString(R.string.serving, address)))
        } catch (error: Exception) {
            notifications().notify(FAILED, failure(error.message.orEmpty()))
            ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
            stopSelf()
        }
    }

    /** The window cannot be separated from the gateway, so the process ends. */
    private fun stop() {
        thread {
            worker?.join()
            Gateway.stop()
            ServiceCompat.stopForeground(this, ServiceCompat.STOP_FOREGROUND_REMOVE)
            stopSelf()
            Process.killProcess(Process.myPid())
        }
    }

    private fun notifications() = getSystemService(NotificationManager::class.java)

    private fun open(code: Int, activity: Class<*>) = PendingIntent.getActivity(
        this, code, Intent(this, activity).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK), PendingIntent.FLAG_IMMUTABLE,
    )

    private fun notification(text: String) = NotificationCompat.Builder(this, CHANNEL)
        .setContentTitle("GPROXY")
        .setContentText(text)
        .setSmallIcon(R.drawable.logo)
        .setContentIntent(open(0, MainActivity::class.java))
        .addAction(0, getString(R.string.settings), open(1, SettingsActivity::class.java))
        .addAction(
            0,
            getString(R.string.stop),
            PendingIntent.getService(
                this, 2, Intent(this, GatewayService::class.java).setAction(STOP), PendingIntent.FLAG_IMMUTABLE,
            ),
        )
        .setOngoing(true)
        .setSilent(true)
        .build()

    private fun failure(reason: String) = NotificationCompat.Builder(this, CHANNEL)
        .setContentTitle(getString(R.string.failed))
        .setContentText(reason)
        .setStyle(NotificationCompat.BigTextStyle().bigText(reason))
        .setSmallIcon(android.R.drawable.stat_notify_error)
        .setContentIntent(open(0, MainActivity::class.java))
        .setAutoCancel(true)
        .build()

    companion object {
        private const val STOP = "stop"
        private const val CHANNEL = "gproxy-gateway"
        private const val RUNNING = 1
        private const val FAILED = 2

        fun start(context: Context) {
            try {
                context.startForegroundService(Intent(context, GatewayService::class.java))
            } catch (error: IllegalStateException) {
                Log.e("gproxy", "Android refused the service", error)
            }
        }
    }
}
