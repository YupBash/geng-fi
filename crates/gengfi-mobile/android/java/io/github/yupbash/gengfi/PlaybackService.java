package io.github.yupbash.gengfi;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.content.pm.ServiceInfo;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.drawable.Icon;
import android.media.AudioAttributes;
import android.media.AudioFocusRequest;
import android.media.AudioManager;
import android.media.MediaMetadata;
import android.media.session.MediaSession;
import android.media.session.PlaybackState;
import android.net.wifi.WifiManager;
import android.os.Build;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.IBinder;
import android.os.PowerManager;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Keeps the music going with the screen off: a media notification, the lock
 * screen and Bluetooth (headset, car) controls, audio focus (calls, GPS
 * voice), and a wake lock while playing. It follows the engine through its
 * local API, so it works even when the interface sleeps.
 */
public class PlaybackService extends Service {
    private static final String CHANNEL = "playback";
    private static final int NOTIFICATION = 1;
    private static final long POLL_MS = 1000;

    /** The running service, for the home screen widget. */
    private static volatile PlaybackService current;

    static boolean isRunning() {
        return current != null;
    }

    /** A widget button (prev, toggle, next); false when no engine runs to obey it. */
    static boolean command(String action) {
        PlaybackService s = current;
        if (s == null || s.base == null || action == null) {
            return false;
        }
        switch (action) {
            case "prev": s.command("player/previous", null); return true;
            case "toggle": s.command("player/toggle", null); return true;
            case "next": s.command("player/next", null); return true;
            default: return false;
        }
    }

    /** Redraws the widgets from the last state (a widget was just added). */
    static void refreshWidgets() {
        PlaybackService s = current;
        if (s != null) {
            s.handler.post(s::updateWidget);
        }
    }

    private String base;
    private String token;
    private HandlerThread thread;
    private boolean pollFailed;
    private Handler handler;
    private MediaSession session;
    private AudioManager audio;
    private AudioFocusRequest focus;
    private PowerManager.WakeLock wake;
    private WifiManager.WifiLock wifi;

    private boolean foreground;
    /** The user closed the notification: hidden until playback starts again. */
    private boolean dismissed;
    private boolean resumeOnFocus;
    private boolean playing;
    private String title = "";
    private String artist = "";
    private String artUrl = "";
    private Bitmap art;
    private long position;
    private long duration;

    private final BroadcastReceiver noisy = new BroadcastReceiver() {
        @Override
        public void onReceive(Context c, Intent i) {
            // Headphones unplugged or Bluetooth gone: pause, don't blast the speaker.
            if (playing) {
                command("player/pause", null);
            }
        }
    };

    @Override
    public void onCreate() {
        super.onCreate();
        thread = new HandlerThread("geng-fi-playback");
        thread.start();
        handler = new Handler(thread.getLooper());
        audio = (AudioManager) getSystemService(AUDIO_SERVICE);
        NotificationManager nm = getSystemService(NotificationManager.class);
        NotificationChannel ch = new NotificationChannel(CHANNEL, "Lecture", NotificationManager.IMPORTANCE_LOW);
        ch.setShowBadge(false);
        nm.createNotificationChannel(ch);

        session = new MediaSession(this, "Geng-fi");
        session.setCallback(new MediaSession.Callback() {
            @Override public void onPlay() { command("player/play", null); }
            @Override public void onPause() { command("player/pause", null); }
            @Override public void onStop() { command("player/pause", null); }
            @Override public void onSkipToNext() { command("player/next", null); }
            @Override public void onSkipToPrevious() { command("player/previous", null); }
            @Override public void onSeekTo(long pos) { command("player/seek", "{\"position_ms\":" + pos + "}"); }
        }, handler);
        Intent open = new Intent(this, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        session.setSessionActivity(PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE));
        session.setActive(true);

        PowerManager pm = (PowerManager) getSystemService(POWER_SERVICE);
        wake = pm.newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "geng-fi:playback");
        wake.setReferenceCounted(false);
        WifiManager wm = (WifiManager) getApplicationContext().getSystemService(WIFI_SERVICE);
        wifi = wm.createWifiLock(WifiManager.WIFI_MODE_FULL_HIGH_PERF, "geng-fi:playback");
        wifi.setReferenceCounted(false);

        AudioAttributes attrs = new AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MUSIC)
                .build();
        focus = new AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN)
                .setAudioAttributes(attrs)
                .setWillPauseWhenDucked(false)
                .setOnAudioFocusChangeListener(this::onFocus, handler)
                .build();
        registerReceiver(noisy, new IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY));
        current = this;
        handler.post(this::poll);
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null) {
            if (intent.getStringExtra("base") != null) {
                base = intent.getStringExtra("base");
                token = intent.getStringExtra("token");
            }
            String action = intent.getAction();
            if ("prev".equals(action)) command("player/previous", null);
            else if ("toggle".equals(action)) command("player/toggle", null);
            else if ("next".equals(action)) command("player/next", null);
            else if ("close".equals(action)) {
                command("player/pause", null);
                dismissed = true;
                stopForeground(STOP_FOREGROUND_REMOVE);
                foreground = false;
            }
        }
        return START_NOT_STICKY;
    }

    private void onFocus(int change) {
        switch (change) {
            case AudioManager.AUDIOFOCUS_LOSS:
                resumeOnFocus = false;
                if (playing) command("player/pause", null);
                break;
            case AudioManager.AUDIOFOCUS_LOSS_TRANSIENT:
                // A call or a voice assistant: pause, and play again after.
                resumeOnFocus = playing;
                if (playing) command("player/pause", null);
                break;
            case AudioManager.AUDIOFOCUS_GAIN:
                if (resumeOnFocus) command("player/play", null);
                resumeOnFocus = false;
                break;
            default:
                // Ducking (GPS voice) is done by the system.
                break;
        }
    }

    /** Reads the engine's state and mirrors it in the session and notification. */
    private void poll() {
        try {
            if (base != null) {
                String body = request("GET", "state", null);
                if (body != null) {
                    apply(new JSONObject(body));
                }
            }
        } catch (Exception e) {
            if (!pollFailed) {
                pollFailed = true;
                android.util.Log.w("geng-fi", "state: " + e);
            }
        }
        handler.postDelayed(this::poll, POLL_MS);
    }

    private void apply(JSONObject s) throws Exception {
        String status = s.optString("status", "stopped");
        boolean nowPlaying = status.equals("playing") || status.equals("buffering") || status.equals("loading");
        JSONObject current = s.optJSONObject("current");
        JSONObject track = current == null ? null : current.optJSONObject("track");
        String t = track == null ? "" : track.optString("title", "");
        StringBuilder a = new StringBuilder();
        String thumb = "";
        if (track != null) {
            JSONArray artists = track.optJSONArray("artists");
            for (int i = 0; artists != null && i < artists.length(); i++) {
                if (a.length() > 0) a.append(", ");
                a.append(artists.getJSONObject(i).optString("name"));
            }
            JSONArray thumbs = track.optJSONArray("thumbnails");
            if (thumbs != null && thumbs.length() > 0) {
                thumb = thumbs.getJSONObject(thumbs.length() - 1).optString("url", "");
            }
        }
        position = s.optLong("position_ms", 0);
        duration = s.optLong("duration_ms", 0);
        boolean changed = nowPlaying != playing || !t.equals(title) || !a.toString().equals(artist);
        if (!thumb.equals(artUrl)) {
            artUrl = thumb;
            art = thumb.isEmpty() ? null : download(thumb);
            changed = true;
        }
        title = t;
        artist = a.toString();
        if (nowPlaying && !playing) {
            started();
        } else if (!nowPlaying && playing) {
            stopped();
        }
        playing = nowPlaying;
        updateSession();
        if (changed && track != null && !dismissed) {
            show();
        }
        if (changed) {
            updateWidget();
        }
    }

    private void updateWidget() {
        if (title.isEmpty()) {
            PlayerWidget.idle(this);
        } else {
            PlayerWidget.show(this, title, artist, art, playing);
        }
    }

    private void started() {
        dismissed = false;
        audio.requestAudioFocus(focus);
        wake.acquire(6 * 3600 * 1000L);
        wifi.acquire();
    }

    private void stopped() {
        if (wake.isHeld()) wake.release();
        if (wifi.isHeld()) wifi.release();
        if (!resumeOnFocus) {
            audio.abandonAudioFocusRequest(focus);
        }
    }

    private void updateSession() {
        MediaMetadata.Builder m = new MediaMetadata.Builder()
                .putString(MediaMetadata.METADATA_KEY_TITLE, title)
                .putString(MediaMetadata.METADATA_KEY_ARTIST, artist)
                .putLong(MediaMetadata.METADATA_KEY_DURATION, duration);
        if (art != null) {
            m.putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, art);
        }
        session.setMetadata(m.build());
        long actions = PlaybackState.ACTION_PLAY | PlaybackState.ACTION_PAUSE | PlaybackState.ACTION_PLAY_PAUSE
                | PlaybackState.ACTION_SKIP_TO_NEXT | PlaybackState.ACTION_SKIP_TO_PREVIOUS
                | PlaybackState.ACTION_SEEK_TO | PlaybackState.ACTION_STOP;
        session.setPlaybackState(new PlaybackState.Builder()
                .setActions(actions)
                .setState(playing ? PlaybackState.STATE_PLAYING : PlaybackState.STATE_PAUSED, position,
                        playing ? 1f : 0f)
                .build());
    }

    private Notification.Action action(int icon, String label, String name) {
        Intent i = new Intent(this, PlaybackService.class).setAction(name);
        PendingIntent p = PendingIntent.getService(this, name.hashCode(), i,
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        return new Notification.Action.Builder(Icon.createWithResource(this, icon), label, p).build();
    }

    private void show() {
        Intent open = new Intent(this, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        Notification.Builder b = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(android.R.drawable.ic_media_play)
                .setContentTitle(title)
                .setContentText(artist)
                .setLargeIcon(art)
                .setOngoing(playing)
                .setShowWhen(false)
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .setContentIntent(PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE))
                .setDeleteIntent(PendingIntent.getService(this, 9,
                        new Intent(this, PlaybackService.class).setAction("close"), PendingIntent.FLAG_IMMUTABLE))
                .addAction(action(android.R.drawable.ic_media_previous, "Précédent", "prev"))
                .addAction(playing
                        ? action(android.R.drawable.ic_media_pause, "Pause", "toggle")
                        : action(android.R.drawable.ic_media_play, "Lecture", "toggle"))
                .addAction(action(android.R.drawable.ic_media_next, "Suivant", "next"))
                .addAction(action(android.R.drawable.ic_menu_close_clear_cancel, "Fermer", "close"))
                .setStyle(new Notification.MediaStyle()
                        .setMediaSession(session.getSessionToken())
                        .setShowActionsInCompactView(0, 1, 2));
        Notification n = b.build();
        if (!foreground && playing) {
            if (Build.VERSION.SDK_INT >= 29) {
                startForeground(NOTIFICATION, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
            } else {
                startForeground(NOTIFICATION, n);
            }
            foreground = true;
        } else {
            getSystemService(NotificationManager.class).notify(NOTIFICATION, n);
        }
    }

    private void command(final String path, final String json) {
        handler.post(() -> {
            try {
                request("POST", path, json == null ? "{}" : json);
            } catch (Exception ignored) {
            }
        });
    }

    private String request(String method, String path, String json) throws Exception {
        HttpURLConnection c = (HttpURLConnection) new URL(base + "/api/v1/" + path).openConnection();
        c.setConnectTimeout(2000);
        c.setReadTimeout(4000);
        c.setRequestMethod(method);
        c.setRequestProperty("Authorization", "Bearer " + token);
        if (json != null) {
            c.setDoOutput(true);
            c.setRequestProperty("Content-Type", "application/json");
            try (OutputStream o = c.getOutputStream()) {
                o.write(json.getBytes(StandardCharsets.UTF_8));
            }
        }
        try (InputStream in = c.getInputStream()) {
            return new String(readAll(in), StandardCharsets.UTF_8);
        } finally {
            c.disconnect();
        }
    }

    private static byte[] readAll(InputStream in) throws Exception {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] buf = new byte[16384];
        for (int n; (n = in.read(buf)) > 0; ) {
            out.write(buf, 0, n);
        }
        return out.toByteArray();
    }

    private static Bitmap download(String url) {
        try {
            HttpURLConnection c = (HttpURLConnection) new URL(url).openConnection();
            c.setConnectTimeout(4000);
            c.setReadTimeout(8000);
            try (InputStream in = c.getInputStream()) {
                byte[] bytes = readAll(in);
                return BitmapFactory.decodeByteArray(bytes, 0, bytes.length);
            } finally {
                c.disconnect();
            }
        } catch (Exception e) {
            return null;
        }
    }

    @Override
    public void onDestroy() {
        current = null;
        PlayerWidget.idle(this);
        unregisterReceiver(noisy);
        stopped();
        audio.abandonAudioFocusRequest(focus);
        session.release();
        thread.quitSafely();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
