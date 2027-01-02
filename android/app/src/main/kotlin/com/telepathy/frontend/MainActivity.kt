package com.telepathy.frontend

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.webkit.MimeTypeMap
import androidx.core.content.FileProvider
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.io.File

class MainActivity: FlutterActivity() {
    private lateinit var calls: MethodChannel

    private external fun initializeAndroidContext(context: Context)

    override fun onCreate(savedInstanceState: Bundle?) {
        System.loadLibrary("telepathy_core")
        initializeAndroidContext(applicationContext)
        super.onCreate(savedInstanceState)
    }

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        calls = MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "telepathy/call")
        calls.setMethodCallHandler { call, result ->
            val generation = (call.arguments as Number).toLong()
            when (call.method) {
                "start" -> CallService.start(this, calls, generation, result)
                "stop" -> {
                    CallService.stop(this, calls, generation)
                    result.success(null)
                }
                else -> result.notImplemented()
            }
        }
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "telepathy/clipboard")
            .setMethodCallHandler { call, result ->
                when (call.method) {
                    "showsCopyFeedback" -> result.success(Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU)
                    else -> result.notImplemented()
                }
            }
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
    }

    override fun cleanUpFlutterEngine(flutterEngine: FlutterEngine) {
        calls.setMethodCallHandler(null)
        CallService.stop(this, calls)
        super.cleanUpFlutterEngine(flutterEngine)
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
