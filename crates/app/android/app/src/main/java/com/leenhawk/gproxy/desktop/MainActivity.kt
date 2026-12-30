package com.leenhawk.gproxy.desktop

import android.Manifest
import android.app.AlertDialog
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.webkit.JavascriptInterface
import android.webkit.WebView
import android.widget.Toast
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import kotlin.concurrent.thread

class MainActivity : TauriActivity() {
    private var pending = ""
    private val picker = registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
        result.data?.data?.let(::write)
    }
    private val permission = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        // Android does not show the notification from before the permission.
        GatewayService.start(this)
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        Gateway.load(this)
        GatewayService.start(this)
        enableEdgeToEdge()
        super.onCreate(savedInstanceState)
        // The WebView does not tell the page about the bars and the keyboard.
        ViewCompat.setOnApplyWindowInsetsListener(findViewById(android.R.id.content)) { view, insets ->
            val types = WindowInsetsCompat.Type.systemBars() or
                WindowInsetsCompat.Type.displayCutout() or
                WindowInsetsCompat.Type.ime()
            val bars = insets.getInsets(types)
            view.setPadding(bars.left, bars.top, bars.right, bars.bottom)
            WindowInsetsCompat.CONSUMED
        }
        thread {
            runCatching { Gateway.start() }.onFailure { error -> runOnUiThread { fail(error.message.orEmpty()) } }
        }
        if (savedInstanceState == null) {
            askForNotifications()
            checkWebView()
        }
    }

    override fun onWebViewCreate(webView: WebView) {
        webView.settings.textZoom = (resources.configuration.fontScale * 100).toInt()
        webView.addJavascriptInterface(Files(), "GproxyFiles")
    }

    private fun fail(reason: String) {
        if (isFinishing) return
        AlertDialog.Builder(this)
            .setTitle(R.string.failed)
            .setMessage(reason)
            .setPositiveButton(android.R.string.ok) { _, _ -> finishAndRemoveTask() }
            .setCancelable(false)
            .show()
    }

    private fun askForNotifications() {
        val settings = Gateway.settings(this)
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.TIRAMISU || settings.getBoolean(ASKED, false)) return
        settings.edit().putBoolean(ASKED, true).apply()
        permission.launch(Manifest.permission.POST_NOTIFICATIONS)
    }

    /** The console has no layout in an older one. */
    private fun checkWebView() {
        val version = WebView.getCurrentWebViewPackage()?.versionName ?: return
        val major = version.substringBefore('.').toIntOrNull() ?: return
        if (major >= WEBVIEW) return
        AlertDialog.Builder(this)
            .setMessage(getString(R.string.old_webview, version, WEBVIEW))
            .setPositiveButton(android.R.string.ok, null)
            .show()
    }

    private fun write(target: Uri) = thread {
        val saved = runCatching {
            contentResolver.openOutputStream(target, "wt")!!.use { it.write(pending.toByteArray()) }
        }
        pending = ""
        runOnUiThread {
            val text = if (saved.isSuccess) R.string.saved else R.string.save_failed
            Toast.makeText(this, text, Toast.LENGTH_SHORT).show()
        }
    }

    /** The WebView ignores the downloads of a page. The console calls this instead. */
    inner class Files {
        @JavascriptInterface
        fun save(name: String, type: String, text: String) = runOnUiThread {
            pending = text
            picker.launch(
                Intent(Intent.ACTION_CREATE_DOCUMENT)
                    .addCategory(Intent.CATEGORY_OPENABLE)
                    .setType(type)
                    .putExtra(Intent.EXTRA_TITLE, name)
            )
        }
    }

    private companion object {
        const val ASKED = "asked_notification_permission"
        const val WEBVIEW = 108
    }
}
