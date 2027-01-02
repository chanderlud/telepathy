package com.telepathy.frontend

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import androidx.core.app.NotificationCompat
import androidx.core.app.Person
import androidx.core.app.ServiceCompat
import androidx.lifecycle.Lifecycle
import io.flutter.plugin.common.MethodChannel

class CallService : Service() {
    private class Call(
        val channel: MethodChannel,
        val generation: Long,
        var ready: MethodChannel.Result?,
    )

    companion object {
        private const val CHANNEL = "calls"
        private const val NOTIFICATION = 1
        private const val HANG_UP = "hangUp"
        private const val GENERATION = "generation"

        // Flutter channel handlers and service callbacks run on the same main thread.
        private var current: Call? = null

        fun start(
            activity: MainActivity,
            channel: MethodChannel,
            generation: Long,
            result: MethodChannel.Result,
        ) {
            if (!activity.lifecycle.currentState.isAtLeast(Lifecycle.State.STARTED) ||
                activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED
            ) {
                result.error("unavailable", "Open Telepathy and allow microphone access", null)
                return
            }
            if (current != null) {
                result.error("busy", "A call is already in progress", null)
                return
            }
            val intent = Intent(activity, CallService::class.java).putExtra(GENERATION, generation)
            try {
                // The activity is visible. Allow cancellation before onStartCommand without
                // incurring startForegroundService's mandatory foreground promotion deadline.
                checkNotNull(activity.startService(intent))
                current = Call(channel, generation, result)
            } catch (error: RuntimeException) {
                result.error("unavailable", error.message, null)
            }
        }

        fun stop(context: Context, channel: MethodChannel, generation: Long? = null) {
            val call = current ?: return
            if (call.channel !== channel || (generation != null && call.generation != generation)) return
            current = null
            val waiting = call.ready
            if (waiting == null) {
                context.stopService(Intent(context, CallService::class.java))
            } else {
                // A service takes the call that is current at its creation. Stopped before then, it
                // could take the next call, so it is left to stop itself at its first command.
                waiting.error("cancelled", "Call ended during startup", null)
            }
        }
    }

    // The call that was current when Android created this service.
    private var owner: Call? = null
    private var promoted: Call? = null

    override fun onBind(intent: Intent) = null

    override fun onCreate() {
        super.onCreate()
        owner = current
    }

    override fun onDestroy() {
        val call = current
        val waiting = call?.ready
        if (call != null && call === promoted) {
            current = null
            call.channel.invokeMethod(HANG_UP, call.generation)
        } else if (call != null && call === owner && waiting != null) {
            current = null
            waiting.error("cancelled", "The call service stopped during startup", null)
        }
        super.onDestroy()
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val call = current
        if (call == null) {
            stopSelf(startId)
        } else if (intent?.getLongExtra(GENERATION, -1) == call.generation) {
            if (intent.action == HANG_UP) {
                call.channel.invokeMethod(HANG_UP, call.generation)
            } else {
                promote(call)
            }
        }
        return START_NOT_STICKY
    }

    private fun promote(call: Call) {
        val result = call.ready ?: return
        call.ready = null
        try {
            ServiceCompat.startForeground(
                this, NOTIFICATION, notification(call.generation),
                ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE,
            )
        } catch (error: RuntimeException) {
            current = null
            stopSelf()
            result.error("unavailable", error.message, null)
            return
        }
        promoted = call
        result.success(null)
    }

    private fun notification(generation: Long): Notification {
        val name = getString(R.string.ongoing_call)
        getSystemService(NotificationManager::class.java)!!.createNotificationChannel(
            NotificationChannel(CHANNEL, name, NotificationManager.IMPORTANCE_LOW)
        )
        val open = PendingIntent.getActivity(
            this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE,
        )
        val hangUp = PendingIntent.getService(
            this, generation.toInt(),
            Intent(this, CallService::class.java).setAction(HANG_UP).putExtra(GENERATION, generation),
            PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_CANCEL_CURRENT,
        )
        val caller = Person.Builder().setName(name).build()
        return NotificationCompat.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_call)
            .setContentIntent(open)
            .setOngoing(true)
            .setForegroundServiceBehavior(NotificationCompat.FOREGROUND_SERVICE_IMMEDIATE)
            .setStyle(NotificationCompat.CallStyle.forOngoingCall(caller, hangUp))
            .build()
    }
}
