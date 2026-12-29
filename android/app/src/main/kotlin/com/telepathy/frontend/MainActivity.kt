package com.telepathy.frontend

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Intent
import android.net.Uri
import android.webkit.MimeTypeMap
import androidx.core.content.FileProvider
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.io.File

class MainActivity: FlutterActivity() {
    init {
        System.loadLibrary("telepathy_core")
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "telepathy/files")
            .setMethodCallHandler { call, result ->
                val file = File(call.argument<String>("path")!!)
                if (!file.exists()) {
                    result.error("missing", "The file no longer exists", null)
                    return@setMethodCallHandler
                }
                val uri = FileProvider.getUriForFile(this, "$packageName.files", file)
                val type = MimeTypeMap.getSingleton()
                    .getMimeTypeFromExtension(file.extension.lowercase())
                    ?: "application/octet-stream"
                when (call.method) {
                    "open" -> result.success(open(uri, type))
                    "share" -> {
                        share(uri, type)
                        result.success(null)
                    }
                    else -> result.notImplemented()
                }
            }
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "telepathy/call")
            .setMethodCallHandler { call, result ->
                val service = Intent(this, CallService::class.java)
                when (call.method) {
                    "start" -> try {
                        startService(service)
                        result.success(null)
                    } catch (error: IllegalStateException) {
                        // Android starts no service for an app that is not in front.
                        result.error("background", error.message, null)
                    }
                    "stop" -> {
                        stopService(service)
                        result.success(null)
                    }
                    else -> result.notImplemented()
                }
            }
    }

    override fun onDestroy() {
        // The call ends with the engine, and the service must not outlive it.
        stopService(Intent(this, CallService::class.java))
        super.onDestroy()
    }

    private fun open(uri: Uri, type: String): Boolean {
        val view = Intent(Intent.ACTION_VIEW)
            .setDataAndType(uri, type)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        return try {
            startActivity(view)
            true
        } catch (_: ActivityNotFoundException) {
            false
        }
    }

    private fun share(uri: Uri, type: String) {
        val send = Intent(Intent.ACTION_SEND)
            .setType(type)
            .putExtra(Intent.EXTRA_STREAM, uri)
            .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION)
        // The share sheet reads the file for its preview through the clip data.
        send.clipData = ClipData.newRawUri(null, uri)
        startActivity(Intent.createChooser(send, null))
    }
}
