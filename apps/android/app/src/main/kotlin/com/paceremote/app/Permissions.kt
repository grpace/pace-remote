package com.paceremote.app

import android.Manifest
import android.app.Activity
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.net.Uri
import android.os.Build
import android.provider.Settings as SystemSettings
import androidx.core.app.ActivityCompat
import androidx.core.app.NotificationManagerCompat
import androidx.core.content.ContextCompat
import java.lang.ref.WeakReference
import uniffi.pace_client.Found
import uniffi.pace_client.Grant
import uniffi.pace_client.Holder
import uniffi.pace_client.Measured

/**
 * The permissions this app uses, measured for the Permissions page
 * (`pace_client::permissions`, which words and draws them): each is the
 * system's answer for this app, asked just now, never a setting read.
 */
object AppPermissions {
    /** The window in front, which a system prompt is raised over. */
    var activity: WeakReference<Activity>? = null

    private const val PREFS = "pace.permissions"

    private fun manifest(grant: Grant): String? = when (grant) {
        Grant.CAMERA -> Manifest.permission.CAMERA
        Grant.MICROPHONE -> Manifest.permission.RECORD_AUDIO
        Grant.NOTIFICATIONS -> if (Build.VERSION.SDK_INT >= 33) Manifest.permission.POST_NOTIFICATIONS else null
        else -> null
    }

    /** Notes that the system was asked for `permission`, wherever it was. */
    fun noteAsked(context: Context, permission: String) {
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putBoolean(permission, true).apply()
    }

    fun measure(context: Context, grants: List<Grant>): List<Measured> =
        grants.map { Measured(it, Holder.APP, found(context, it), "", "") }

    private fun found(context: Context, grant: Grant): Found {
        if (grant == Grant.NOTIFICATIONS) {
            // Before Android 13 nothing is asked; the switch in Settings
            // is the whole of it, and this is the system's answer.
            if (NotificationManagerCompat.from(context).areNotificationsEnabled()) return Found.ALLOWED
            if (Build.VERSION.SDK_INT < 33) return Found.MISSING
        }
        val permission = manifest(grant) ?: return Found.UNKNOWN
        if (ContextCompat.checkSelfPermission(context, permission) == PackageManager.PERMISSION_GRANTED) return Found.ALLOWED
        val asked = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean(permission, false) ||
            activity?.get()?.let { ActivityCompat.shouldShowRequestPermissionRationale(it, permission) } == true
        return if (asked) Found.MISSING else Found.NOT_ASKED
    }

    /** Raises the system's prompt for `grant`; the window measures again as it comes back. */
    fun ask(context: Context, grant: Grant) {
        val permission = manifest(grant) ?: return openSettings(context)
        val front = activity?.get() ?: return openSettings(context)
        noteAsked(context, permission)
        ActivityCompat.requestPermissions(front, arrayOf(permission), 47)
    }

    /** This app's own page of the system's Settings. */
    fun openSettings(context: Context) {
        runCatching {
            context.startActivity(
                Intent(SystemSettings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", context.packageName, null))
                    .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK),
            )
        }
    }
}
