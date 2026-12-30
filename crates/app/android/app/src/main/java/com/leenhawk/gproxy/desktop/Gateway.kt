package com.leenhawk.gproxy.desktop

import android.content.Context
import android.content.SharedPreferences
import android.system.Os
import java.io.File
import org.json.JSONObject

/** The functions of `src/android.rs`. An error there is an exception here. */
object Gateway {
    private var loaded = false

    @Synchronized
    fun load(context: Context) {
        if (loaded) return
        Os.setenv("TMPDIR", context.cacheDir.path, true)
        System.loadLibrary("gproxy_app")
        open(context.filesDir.path)
        takeOverSettings(context)
        loaded = true
    }

    /** gproxy 4 kept the choice of its setup next to its data. */
    private fun takeOverSettings(context: Context) {
        val settings = settings(context)
        if (settings.contains(AUTO_START)) return
        val old = File(context.filesDir, "gproxy")
        val setup = File(old, "desktop-setup.json")
        val enabled = when {
            setup.isFile -> runCatching { JSONObject(setup.readText()).optBoolean("autoStart") }.getOrDefault(false)
            else -> File(old, "gproxy.db").isFile
        }
        settings.edit().putBoolean(AUTO_START, enabled).apply()
    }

    private external fun open(files: String)

    /** Returns the address, also when the gateway already runs. */
    external fun start(): String

    external fun stop()

    /** Returns the version of the verified package, or null without a newer one. */
    external fun download(channel: String, to: String): String?

    const val SETTINGS = "gproxy"
    const val AUTO_START = "auto_start"

    fun settings(context: Context): SharedPreferences =
        context.getSharedPreferences(SETTINGS, Context.MODE_PRIVATE)
}
