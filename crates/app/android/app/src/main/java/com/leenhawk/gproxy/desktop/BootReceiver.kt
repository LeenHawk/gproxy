package com.leenhawk.gproxy.desktop

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent

/** Runs after the device started and after an update. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED && intent.action != Intent.ACTION_MY_PACKAGE_REPLACED) return
        Gateway.load(context)
        if (Gateway.settings(context).getBoolean(Gateway.AUTO_START, false)) GatewayService.start(context)
    }
}
