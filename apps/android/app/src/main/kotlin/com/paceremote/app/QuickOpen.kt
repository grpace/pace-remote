package com.paceremote.app

import android.app.PendingIntent
import android.appwidget.AppWidgetManager
import android.appwidget.AppWidgetProvider
import android.content.ComponentName
import android.content.Context
import android.content.Intent
import android.net.Uri
import android.util.Log
import android.view.View
import android.widget.RemoteViews
import android.widget.RemoteViewsService
import androidx.core.content.pm.ShortcutInfoCompat
import androidx.core.content.pm.ShortcutManagerCompat
import androidx.core.graphics.drawable.IconCompat
import org.json.JSONArray
import org.json.JSONObject
import uniffi.pace_client.Device
import uniffi.pace_client.QuickKind

/**
 * Quick open: the fleet's computers and groups as the launcher's shortcuts
 * (touch and hold the app's icon) and as a home-screen widget, each one
 * opening straight into its session.
 *
 * What is offered, its words and its links are the core's
 * (`Device.quickTargets`). Names only are kept for the widget: it has no
 * key, no address and no way to connect. It opens the app with a link,
 * and the app does the rest.
 */
object QuickOpen {
    class Entry(val group: Boolean, val name: String, val title: String, val subtitle: String, val link: String)

    private const val KEY = "quickOpen.entries"

    fun load(context: Context): List<Entry> = runCatching {
        val array = JSONArray(Prefs.of(context).getString(KEY, "[]"))
        (0 until array.length()).map { i ->
            val o = array.getJSONObject(i)
            Entry(o.getBoolean("group"), o.getString("name"), o.getString("title"), o.getString("subtitle"), o.getString("link"))
        }
    }.getOrDefault(emptyList())

    /** The intent that opens `link` in the app. */
    fun intent(context: Context, link: String): Intent =
        Intent(Intent.ACTION_VIEW, Uri.parse(link), context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)

    /** Writes the list when it changed, and has the shortcuts and the widget follow it. */
    fun publish(context: Context, device: Device) {
        val targets = runCatching { device.quickTargets() }.getOrDefault(emptyList())
        val json = JSONArray(
            targets.map {
                JSONObject()
                    .put("group", it.kind == QuickKind.GROUP).put("name", it.name).put("title", it.title)
                    .put("subtitle", it.subtitle).put("link", it.link)
            },
        ).toString()
        val prefs = Prefs.of(context)
        if (prefs.getString(KEY, "[]") == json) return
        prefs.edit().putString(KEY, json).apply()
        runCatching {
            // As many as the launcher shows, in the fleet's own order.
            val most = ShortcutManagerCompat.getMaxShortcutCountPerActivity(context).coerceAtMost(4)
            val shortcuts = targets.take(most).mapIndexed { rank, target ->
                ShortcutInfoCompat.Builder(context, target.link)
                    .setShortLabel(target.name)
                    .setLongLabel(target.title)
                    .setIcon(IconCompat.createWithResource(context, if (target.kind == QuickKind.GROUP) R.drawable.ic_shortcut_group else R.drawable.ic_shortcut_computer))
                    .setIntent(intent(context, target.link))
                    .setRank(rank)
                    .build()
            }
            ShortcutManagerCompat.setDynamicShortcuts(context, shortcuts)
        }.onFailure { Log.w("pace", "quick open: the shortcuts were not set: ${it.message}") }
        QuickOpenWidget.refresh(context)
    }
}

/** The home-screen widget: the fleet's computers and groups in a list, each a tap from open. */
class QuickOpenWidget : AppWidgetProvider() {
    override fun onUpdate(context: Context, manager: AppWidgetManager, ids: IntArray) {
        for (id in ids) {
            val views = RemoteViews(context.packageName, R.layout.quick_open_widget)
            views.setRemoteAdapter(R.id.list, Intent(context, QuickOpenWidgetService::class.java))
            views.setEmptyView(R.id.list, R.id.empty)
            // Each row fills in its own link.
            val open = PendingIntent.getActivity(
                context, 0, Intent(Intent.ACTION_VIEW, null, context, MainActivity::class.java),
                PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE,
            )
            views.setPendingIntentTemplate(R.id.list, open)
            val app = PendingIntent.getActivity(
                context, 1, Intent(context, MainActivity::class.java), PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
            )
            views.setOnClickPendingIntent(R.id.title, app)
            views.setOnClickPendingIntent(R.id.empty, app)
            manager.updateAppWidget(id, views)
        }
    }

    companion object {
        /** The list changed: every widget reads it again. */
        fun refresh(context: Context) {
            val manager = AppWidgetManager.getInstance(context) ?: return
            val ids = manager.getAppWidgetIds(ComponentName(context, QuickOpenWidget::class.java))
            if (ids.isNotEmpty()) manager.notifyAppWidgetViewDataChanged(ids, R.id.list)
        }
    }
}

class QuickOpenWidgetService : RemoteViewsService() {
    override fun onGetViewFactory(intent: Intent): RemoteViewsFactory = object : RemoteViewsFactory {
        private var entries = emptyList<QuickOpen.Entry>()

        override fun onCreate() {}

        override fun onDataSetChanged() {
            entries = QuickOpen.load(applicationContext)
        }

        override fun onDestroy() {}

        override fun getCount() = entries.size

        override fun getViewAt(position: Int): RemoteViews {
            val entry = entries[position]
            return RemoteViews(packageName, R.layout.quick_open_row).apply {
                setTextViewText(R.id.name, entry.name)
                setTextViewText(R.id.detail, if (entry.group) "Connect All · ${entry.subtitle}" else entry.subtitle)
                setImageViewResource(R.id.glyph, if (entry.group) R.drawable.ic_shortcut_group else R.drawable.ic_shortcut_computer)
                setContentDescription(R.id.row, entry.title)
                setOnClickFillInIntent(R.id.row, Intent().setData(Uri.parse(entry.link)))
            }
        }

        override fun getLoadingView(): RemoteViews? = null

        override fun getViewTypeCount() = 1

        override fun getItemId(position: Int) = position.toLong()

        override fun hasStableIds() = false
    }
}
