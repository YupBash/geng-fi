package io.github.yupbash.gengfi;

import android.app.PendingIntent;
import android.appwidget.AppWidgetManager;
import android.appwidget.AppWidgetProvider;
import android.content.ComponentName;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.BitmapShader;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.graphics.Shader;
import android.widget.RemoteViews;

/**
 * Home screen widget: the song playing, its cover, and previous, play/pause
 * and next. PlaybackService fills it while the music service runs; otherwise
 * it shows the app name and any tap opens Geng-fi.
 */
public class PlayerWidget extends AppWidgetProvider {
    /** Largest side of the cover sent to the launcher (RemoteViews have a size cap). */
    private static final int ART_SIDE = 192;

    /** Action of the widget's own buttons; the command is in {@link #EXTRA_COMMAND}. */
    private static final String ACTION_COMMAND = "io.github.yupbash.gengfi.WIDGET";
    private static final String EXTRA_COMMAND = "command";

    @Override
    public void onReceive(Context context, Intent intent) {
        if (!ACTION_COMMAND.equals(intent.getAction())) {
            super.onReceive(context, intent);
            return;
        }
        // The buttons come here rather than to the service: Android refuses to
        // start a service from the background, so once Geng-fi was ended the
        // widget goes back to opening the app instead.
        if (!PlaybackService.command(intent.getStringExtra(EXTRA_COMMAND))) {
            idle(context);
            try {
                context.startActivity(new Intent(context, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
            } catch (RuntimeException ignored) {
                // Not allowed from here on some versions: the next tap opens it.
            }
        }
    }

    @Override
    public void onUpdate(Context context, AppWidgetManager manager, int[] ids) {
        // Nothing playing that the service knows of: the idle look.
        if (!PlaybackService.isRunning()) {
            idle(context);
        } else {
            PlaybackService.refreshWidgets();
        }
    }

    /** Geng-fi isn't playing: every tap opens the app. */
    static void idle(Context context) {
        RemoteViews v = views(context);
        v.setTextViewText(id(context, "widget_title"), "Geng-fi");
        v.setTextViewText(id(context, "widget_artist"), "");
        v.setImageViewResource(id(context, "widget_art"), res(context, "drawable", "widget_note"));
        v.setImageViewResource(id(context, "widget_toggle"), res(context, "drawable", "widget_play"));
        PendingIntent open = openApp(context);
        for (String name : new String[] {"widget_root", "widget_prev", "widget_toggle", "widget_next"}) {
            v.setOnClickPendingIntent(id(context, name), open);
        }
        push(context, v);
    }

    /** The song playing, with buttons that drive the playback service. */
    static void show(Context context, String title, String artist, Bitmap art, boolean playing) {
        RemoteViews v = views(context);
        v.setTextViewText(id(context, "widget_title"), title.isEmpty() ? "Geng-fi" : title);
        v.setTextViewText(id(context, "widget_artist"), artist);
        if (art != null) {
            v.setImageViewBitmap(id(context, "widget_art"), scaled(art));
        } else {
            v.setImageViewResource(id(context, "widget_art"), res(context, "drawable", "widget_note"));
        }
        v.setImageViewResource(id(context, "widget_toggle"),
                res(context, "drawable", playing ? "widget_pause" : "widget_play"));
        v.setContentDescription(id(context, "widget_toggle"), text(context, playing ? "pause" : "play"));
        v.setOnClickPendingIntent(id(context, "widget_root"), openApp(context));
        v.setOnClickPendingIntent(id(context, "widget_prev"), command(context, "prev"));
        v.setOnClickPendingIntent(id(context, "widget_toggle"), command(context, "toggle"));
        v.setOnClickPendingIntent(id(context, "widget_next"), command(context, "next"));
        push(context, v);
    }

    private static void push(Context context, RemoteViews v) {
        AppWidgetManager m = AppWidgetManager.getInstance(context);
        int[] ids = m.getAppWidgetIds(new ComponentName(context, PlayerWidget.class));
        if (ids.length > 0) {
            m.updateAppWidget(ids, v);
        }
    }

    private static RemoteViews views(Context context) {
        return new RemoteViews(context.getPackageName(), res(context, "layout", "widget"));
    }

    private static PendingIntent openApp(Context context) {
        Intent open = new Intent(context, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        return PendingIntent.getActivity(context, 20, open, PendingIntent.FLAG_IMMUTABLE);
    }

    private static PendingIntent command(Context context, String action) {
        Intent i = new Intent(context, PlayerWidget.class).setAction(ACTION_COMMAND).putExtra(EXTRA_COMMAND, action);
        return PendingIntent.getBroadcast(context, 20 + action.hashCode(), i,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
    }

    /** The middle square of the cover (videos have 16:9 thumbnails), small, with rounded corners. */
    private static Bitmap scaled(Bitmap art) {
        int w = art.getWidth();
        int h = art.getHeight();
        int side = Math.min(w, h);
        Bitmap square = Bitmap.createBitmap(art, (w - side) / 2, (h - side) / 2, side, side);
        Bitmap small = Bitmap.createScaledBitmap(square, ART_SIDE, ART_SIDE, true);
        Bitmap out = Bitmap.createBitmap(ART_SIDE, ART_SIDE, Bitmap.Config.ARGB_8888);
        Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        paint.setShader(new BitmapShader(small, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP));
        float r = ART_SIDE * 0.16f;
        new Canvas(out).drawRoundRect(new RectF(0, 0, ART_SIDE, ART_SIDE), r, r, paint);
        return out;
    }

    // No generated R class (the APK is built without Gradle): resources by name.
    private static int id(Context context, String name) {
        return res(context, "id", name);
    }

    static String text(Context context, String name) {
        return context.getString(res(context, "string", name));
    }

    private static int res(Context context, String type, String name) {
        return context.getResources().getIdentifier(name, type, context.getPackageName());
    }
}
