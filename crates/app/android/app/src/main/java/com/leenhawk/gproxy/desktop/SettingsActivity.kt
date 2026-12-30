package com.leenhawk.gproxy.desktop

import android.annotation.SuppressLint
import android.app.AlertDialog
import android.content.Intent
import android.net.Uri
import android.os.Bundle
import android.os.PowerManager
import android.provider.Settings
import android.widget.Toast
import androidx.activity.enableEdgeToEdge
import androidx.appcompat.app.AppCompatActivity
import androidx.core.content.FileProvider
import androidx.preference.ListPreference
import androidx.preference.Preference
import androidx.preference.PreferenceFragmentCompat
import java.io.File
import kotlin.concurrent.thread

class SettingsActivity : AppCompatActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        setContentView(R.layout.settings)
        Gateway.load(this)
        if (savedInstanceState == null) {
            supportFragmentManager.beginTransaction().replace(R.id.page, Page()).commit()
        }
    }

    class Page : PreferenceFragmentCompat() {
        override fun onCreatePreferences(savedInstanceState: Bundle?, rootKey: String?) {
            preferenceManager.sharedPreferencesName = Gateway.SETTINGS
            setPreferencesFromResource(R.xml.settings, rootKey)
            findPreference<ListPreference>("channel")?.run { if (value == null) value = BuildConfig.CHANNEL }
        }

        override fun onPreferenceTreeClick(preference: Preference): Boolean {
            when (preference.key) {
                "background" -> background()
                "notifications" -> startActivity(
                    Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                        .putExtra(Settings.EXTRA_APP_PACKAGE, requireContext().packageName)
                )
                "update" -> update(preference)
                else -> return super.onPreferenceTreeClick(preference)
            }
            return true
        }

        @SuppressLint("BatteryLife")
        private fun background() {
            val name = requireContext().packageName
            val exempt = requireContext().getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(name)
            startActivity(
                if (exempt) Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)
                else Intent(Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:$name"))
            )
        }

        private fun update(preference: Preference) {
            val activity = requireActivity()
            val channel = findPreference<ListPreference>("channel")?.value ?: BuildConfig.CHANNEL
            val file = File(activity.cacheDir, "update/gproxy.apk")
            preference.isEnabled = false
            preference.setSummary(R.string.checking)
            thread {
                val found = runCatching { Gateway.download(channel, file.path) }
                activity.runOnUiThread {
                    preference.isEnabled = true
                    preference.summary = found.getOrNull()?.let { activity.getString(R.string.install, it) }
                    found.onFailure { error ->
                        if (activity.isFinishing) return@runOnUiThread
                        AlertDialog.Builder(activity)
                            .setTitle(R.string.update_failed)
                            .setMessage(error.message)
                            .setPositiveButton(android.R.string.ok, null)
                            .show()
                    }.onSuccess { version ->
                        if (version == null) Toast.makeText(activity, R.string.up_to_date, Toast.LENGTH_SHORT).show()
                        else install(activity, file)
                    }
                }
            }
        }

        /** The installer asks for the permission and for confirmation. */
        private fun install(activity: android.app.Activity, file: File) {
            val uri = FileProvider.getUriForFile(activity, "${activity.packageName}.fileprovider", file)
            activity.startActivity(
                Intent(Intent.ACTION_VIEW)
                    .setDataAndType(uri, "application/vnd.android.package-archive")
                    .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
            )
        }
    }
}
