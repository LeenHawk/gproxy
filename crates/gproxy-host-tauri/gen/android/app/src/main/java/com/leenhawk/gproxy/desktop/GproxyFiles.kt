package com.leenhawk.gproxy.desktop

import android.app.Activity
import android.content.Intent
import android.net.Uri
import android.util.Log
import android.webkit.JavascriptInterface
import android.widget.Toast
import androidx.activity.ComponentActivity
import androidx.activity.result.contract.ActivityResultContracts
import java.io.File

/**
 * Saving a file the console produced, somewhere the user can reach.
 *
 * The console saves an export the browser way — a `blob:` URL clicked through
 * an `<a download>` — and on Android that goes nowhere: the WebView Tauri
 * creates has no `DownloadListener`, and `DownloadManager` could not fetch a
 * `blob:` URL even if it had one. Everything the instance owns lives in
 * private storage (see [GproxyNative.dataDir]), so without this there is no
 * way to take a configuration off the phone at all.
 *
 * Exposed to the page as `window.GproxyFiles`. The console checks for it and
 * falls back to the browser path when it is absent, so the desktop window and
 * a plain browser are untouched.
 *
 * The page can only *propose* a file: the system document picker decides
 * where it goes and the user can cancel, so nothing reaches shared storage
 * without a person choosing it.
 *
 * Constructed as a property of the activity, because an activity-result
 * launcher must be registered before the activity is started.
 */
class GproxyFiles(private val activity: ComponentActivity) {
    /** The text waiting for the picker to answer. One at a time; a newer save replaces it. */
    private var pending: String? = null

    /** A file in private storage waiting for the picker to answer, instead of [pending]. */
    private var pendingFile: File? = null

    private val create =
        activity.registerForActivityResult(ActivityResultContracts.StartActivityForResult()) { result ->
            val text = pending
            val file = pendingFile
            pending = null
            pendingFile = null
            val uri = result.data?.data
            if (result.resultCode != Activity.RESULT_OK || uri == null) {
                // Cancelled: a staged copy must not stay behind.
                file?.delete()
                return@registerForActivityResult
            }
            if (file != null) copy(uri, file) else if (text != null) write(uri, text)
        }

    /**
     * Called from the page on the WebView's JavaBridge thread, which is not
     * the thread an activity can be driven from.
     */
    @JavascriptInterface
    fun save(name: String, mime: String, text: String) {
        activity.runOnUiThread {
            pendingFile?.delete()
            pendingFile = null
            pending = text
            val intent = Intent(Intent.ACTION_CREATE_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE)
                .setType(mime)
                .putExtra(Intent.EXTRA_TITLE, name)
            try {
                create.launch(intent)
            } catch (error: Exception) {
                pending = null
                Log.e(TAG, "this device offers no document picker", error)
                toast(R.string.gproxy_save_failed)
            }
        }
    }

    /**
     * Save a file the instance staged in its own storage, which is how the
     * whole database leaves the phone: it is too large to cross the bridge as
     * a string. Only a file under this application's private directory is
     * accepted, and it is deleted once the picker has answered either way.
     */
    @JavascriptInterface
    fun saveFile(name: String, mime: String, path: String) {
        activity.runOnUiThread {
            val file = File(path).canonicalFile
            val root = activity.filesDir.canonicalFile
            if (!file.isFile || !file.startsWith(root)) {
                Log.e(TAG, "refusing to save $path: not a file of this application")
                toast(R.string.gproxy_save_failed)
                return@runOnUiThread
            }
            pending = null
            pendingFile = file
            val intent = Intent(Intent.ACTION_CREATE_DOCUMENT)
                .addCategory(Intent.CATEGORY_OPENABLE)
                .setType(mime)
                .putExtra(Intent.EXTRA_TITLE, name)
            try {
                create.launch(intent)
            } catch (error: Exception) {
                pendingFile = null
                file.delete()
                Log.e(TAG, "this device offers no document picker", error)
                toast(R.string.gproxy_save_failed)
            }
        }
    }

    @JavascriptInterface
    fun setupFinished() {
        activity.runOnUiThread { (activity as? MainActivity)?.startConfiguredService(askPermissions = false) }
    }

    @JavascriptInterface
    fun permissionStatus(): String {
        val notifications = androidx.core.app.NotificationManagerCompat.from(activity).areNotificationsEnabled()
        val power = activity.getSystemService(android.content.Context.POWER_SERVICE) as? android.os.PowerManager
        return org.json.JSONObject().put("notifications", notifications)
            .put("background", power?.isIgnoringBatteryOptimizations(activity.packageName) == true).toString()
    }

    @JavascriptInterface
    fun requestNotifications() {
        activity.runOnUiThread { (activity as? MainActivity)?.askToPostNotifications(manual = true) }
    }

    @JavascriptInterface
    fun requestBackground() {
        activity.runOnUiThread { (activity as? MainActivity)?.askToIgnoreBatteryOptimisation(manual = true) }
    }

    /** Off the main thread: an export can be megabytes and the target a cloud provider. */
    private fun write(uri: Uri, text: String) {
        Thread {
            val saved = try {
                activity.contentResolver.openOutputStream(uri, "wt")?.use {
                    it.write(text.toByteArray(Charsets.UTF_8))
                } != null
            } catch (error: Exception) {
                Log.e(TAG, "could not write $uri", error)
                false
            }
            activity.runOnUiThread { toast(if (saved) R.string.gproxy_save_done else R.string.gproxy_save_failed) }
        }.start()
    }

    /** Off the main thread, and streamed: a database can be hundreds of megabytes. */
    private fun copy(uri: Uri, file: File) {
        Thread {
            val saved = try {
                activity.contentResolver.openOutputStream(uri, "wt")?.use { output ->
                    file.inputStream().use { input -> input.copyTo(output) }
                } != null
            } catch (error: Exception) {
                Log.e(TAG, "could not write $uri", error)
                false
            }
            file.delete()
            activity.runOnUiThread { toast(if (saved) R.string.gproxy_save_done else R.string.gproxy_save_failed) }
        }.start()
    }

    private fun toast(message: Int) {
        Toast.makeText(activity, message, Toast.LENGTH_SHORT).show()
    }

    companion object {
        /** The name the page sees, `window.GproxyFiles`. */
        const val JS_NAME = "GproxyFiles"
        private const val TAG = "gproxy"
    }
}
