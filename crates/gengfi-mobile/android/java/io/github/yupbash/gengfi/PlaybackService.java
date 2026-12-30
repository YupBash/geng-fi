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
import android.os.Bundle;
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
    /** Between two looks at the engine while music plays or the app is on screen. */
    private static final long POLL_MS = 1000;
    /** The same, paused with the app away: only the engine itself could change something. */
    private static final long IDLE_POLL_MS = 15_000;
    /** The engine needs a moment to obey before it is looked at again. */
    private static final long AFTER_COMMAND_MS = 120;
    /** How long after a button the engine is looked at often, even away from the app. */
    private static final long AWAKE_MS = 20_000;
    /** The wake lock ends by itself this long after the last look at the engine. */
    private static final long WAKE_MS = 60_000;
    /** Largest side of the cover on the lock screen, in pixels. */
    private static final int ART_SIDE = 544;

    /** The running service, for the home screen widget. */
    private static volatile PlaybackService current;

    /** The app is on screen (or not): what happens in it shows here within a second. */
    static void seen() {
        PlaybackService s = current;
        if (s != null) {
            s.pollIn(0);
        }
    }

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
            case "toggle": s.toggle(); return true;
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

    private volatile String base;
    private volatile String token;
    private HandlerThread thread;
    /** Downloads covers: a slow network must not hold back the buttons. */
    private HandlerThread artThread;
    private Handler artHandler;
    /** Marks the covers waiting: only the last one asked for matters. */
    private static final Object ART = new Object();
    private final Runnable poll = this::poll;
    private boolean pollFailed;
    /** How long a friend's room whose music is paused keeps the phone awake: it starts again with them. */
    private static final long ROOM_MS = 30 * 60_000;
    /** In such a room now, and when music last played or the app was last seen (elapsedRealtime). */
    private boolean roomWaits;
    private long activeAt = -ROOM_MS;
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
    private boolean buffering;
    private String videoId = "";
    /** The song is liked; null when there is nothing to like with (signed out) or not known yet. */
    private Boolean liked;
    /** When a button was last pressed (elapsedRealtime). */
    private long commandAt = -AWAKE_MS;
    private long duration;
    /** What the session was last told, not to say it again every second. */
    private int toldState = -1;
    private boolean toldPlaying;
    private long toldPosition;
    private long toldAt;
    private boolean metadataStale = true;

    private final BroadcastReceiver noisy = new BroadcastReceiver() {
        @Override
        public void onReceive(Context c, Intent i) {
            // Headphones unplugged or Bluetooth gone: pause, don't blast the speaker.
            // Asked even when paused as far as we know: that is up to a second old.
            handler.post(PlaybackService.this::pause);
        }
    };

    @Override
    public void onCreate() {
        super.onCreate();
        thread = new HandlerThread("geng-fi-playback");
        thread.start();
        handler = new Handler(thread.getLooper());
        artThread = new HandlerThread("geng-fi-cover");
        artThread.start();
        artHandler = new Handler(artThread.getLooper());
        audio = (AudioManager) getSystemService(AUDIO_SERVICE);
        NotificationManager nm = getSystemService(NotificationManager.class);
        NotificationChannel ch =
                new NotificationChannel(CHANNEL, text("playback"), NotificationManager.IMPORTANCE_LOW);
        ch.setShowBadge(false);
        nm.createNotificationChannel(ch);

        session = new MediaSession(this, "Geng-fi");
        session.setCallback(new MediaSession.Callback() {
            @Override public void onPlay() { command("player/play", null); }
            @Override public void onPause() { pause(); }
            @Override public void onStop() { pause(); }
            @Override public void onSkipToNext() { command("player/next", null); }
            @Override public void onSkipToPrevious() { command("player/previous", null); }
            @Override public void onCustomAction(String action, Bundle extras) {
                if ("like".equals(action)) like();
                else if ("close".equals(action)) close();
            }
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
        handler.post(poll);
    }

    /** Looks at the engine in `ms`, then regularly again. */
    private void pollIn(long ms) {
        handler.removeCallbacks(poll);
        handler.postDelayed(poll, ms);
    }

    /** Paused by the user: a call that ends doesn't start the music again. */
    private void pause() {
        resumeOnFocus = false;
        command("player/pause", null);
    }

    /** Likes the song, or takes the like back; shown at once. */
    private void like() {
        handler.post(() -> {
            if (liked == null || videoId.isEmpty()) {
                return;
            }
            command("rate", "{\"video_id\":\"" + videoId + "\",\"rating\":\""
                    + (liked ? "indifferent" : "like") + "\"}");
            setLiked(!liked);
        });
    }

    private void setLiked(Boolean now) {
        if (java.util.Objects.equals(now, liked)) {
            return;
        }
        liked = now;
        long position = position();
        toldState = -1;
        updateSession(position);
        if (!dismissed && !title.isEmpty()) {
            show();
        }
    }

    /** Whether this song is liked: `known` from the engine, else YouTube Music is asked. */
    private void askLiked(String id, String known) {
        artHandler.post(() -> {
            Boolean answer = null;
            try {
                if (new JSONObject(request("GET", "auth", null)).optBoolean("signed_in")) {
                    String status = !known.isEmpty() ? known
                            : new JSONObject(request("GET", "track/" + id, null)).optString("like_status");
                    answer = status.equals("like");
                }
            } catch (Exception e) {
                android.util.Log.w("geng-fi", "like: " + e);
            }
            Boolean found = answer;
            handler.post(() -> {
                if (id.equals(videoId) && liked == null) {
                    setLiked(found);
                }
            });
        });
    }

    /** Where the song is now, going on from what the session was last told. */
    private long position() {
        return toldPosition + (toldPlaying ? android.os.SystemClock.elapsedRealtime() - toldAt : 0);
    }

    private void toggle() {
        handler.post(() -> {
            if (playing) {
                pause();
            } else {
                resumeOnFocus = false;
                command("player/play", null);
            }
        });
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        if (intent != null) {
            if (intent.getStringExtra("base") != null) {
                base = intent.getStringExtra("base");
                token = intent.getStringExtra("token");
                pollIn(0);
            }
            String action = intent.getAction();
            if ("prev".equals(action)) command("player/previous", null);
            else if ("toggle".equals(action)) toggle();
            else if ("next".equals(action)) command("player/next", null);
            else if ("like".equals(action)) like();
            else if ("close".equals(action)) handler.post(this::close);
        }
        return START_NOT_STICKY;
    }

    private void close() {
        pause();
        dismissed = true;
        stopForeground(STOP_FOREGROUND_REMOVE);
        getSystemService(NotificationManager.class).cancel(NOTIFICATION);
        foreground = false;
    }

    /** Geng-fi was swiped away from the recent apps: only music that plays goes on. */
    @Override
    public void onTaskRemoved(Intent intent) {
        handler.post(() -> {
            if (!playing) {
                close();
                stopSelf();
            }
        });
    }

    private void onFocus(int change) {
        switch (change) {
            case AudioManager.AUDIOFOCUS_LOSS:
                resumeOnFocus = false;
                if (playing) command("player/pause", null);
                break;
            case AudioManager.AUDIOFOCUS_LOSS_TRANSIENT:
                // A call or a voice assistant: pause, and play again after.
                // Two in a row (a call during a voice message) are one interruption.
                resumeOnFocus |= playing;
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
                    pollFailed = false;
                }
            }
        } catch (Exception e) {
            if (!pollFailed) {
                pollFailed = true;
                android.util.Log.w("geng-fi", "state: " + e);
            }
        }
        waitInRoom();
        boolean often = playing || roomWaits || MainActivity.onScreen
                || android.os.SystemClock.elapsedRealtime() - commandAt < AWAKE_MS;
        pollIn(often ? POLL_MS : IDLE_POLL_MS);
    }

    /** A friend's listening room whose music is paused: the phone stays awake a while to follow them. */
    private void waitInRoom() {
        long now = android.os.SystemClock.elapsedRealtime();
        if (playing || MainActivity.onScreen) {
            activeAt = now;
        }
        boolean waits = false;
        if (base != null && !playing && now - activeAt < ROOM_MS) {
            try {
                JSONObject room = new JSONObject(request("GET", "room", null));
                waits = room.optString("role").equals("guest") && !room.optBoolean("paused_here")
                        && (room.optBoolean("connected") || room.optBoolean("reconnecting"));
            } catch (Exception e) {
                waits = roomWaits;
            }
        }
        if (waits) {
            // Renewed at each look, as while playing.
            wake.acquire(WAKE_MS);
            wifi.acquire();
        } else if (roomWaits && !playing) {
            if (wake.isHeld()) wake.release();
            if (wifi.isHeld()) wifi.release();
        }
        roomWaits = waits;
        // Android only lets the music start behind a locked screen from the foreground.
        if (waits && !foreground && !dismissed && !title.isEmpty()) {
            show();
        }
    }

    private void apply(JSONObject s) throws Exception {
        String status = s.optString("status", "stopped");
        buffering = status.equals("buffering") || status.equals("loading");
        boolean nowPlaying = status.equals("playing") || buffering;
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
        long position = s.optLong("position_ms", 0);
        long length = s.optLong("duration_ms", 0);
        boolean changed = nowPlaying != playing || !t.equals(title) || !a.toString().equals(artist);
        metadataStale |= length != duration || !t.equals(title) || !a.toString().equals(artist);
        duration = length;
        if (!thumb.equals(artUrl)) {
            artUrl = thumb;
            art = null;
            metadataStale = changed = true;
            if (!thumb.isEmpty()) {
                fetchArt(thumb);
            }
        }
        title = t;
        artist = a.toString();
        String id = track == null ? "" : track.optString("video_id", "");
        String like = track == null ? "" : track.optString("like_status", "");
        if (!id.equals(videoId)) {
            videoId = id;
            liked = null;
            toldState = -1;
            if (!id.isEmpty()) {
                askLiked(id, like);
            }
        } else if (liked != null && !like.isEmpty()
                && android.os.SystemClock.elapsedRealtime() - commandAt > 3000) {
            // Liked in the app, or refused by YouTube Music.
            setLiked(like.equals("like"));
        }
        boolean was = playing;
        playing = nowPlaying;
        if (nowPlaying && !was) {
            started();
        } else if (!nowPlaying && was) {
            stopped();
        }
        if (playing) {
            // Renewed at each look: it ends by itself should the engine go silent.
            wake.acquire(WAKE_MS);
        }
        updateSession(position);
        // Not in the foreground yet (Android refused, or it was closed): try again.
        if (track != null && !dismissed && (changed || (playing && !foreground))) {
            show();
        }
        if (changed) {
            updateWidget();
        }
    }

    /** The cover, through the engine: it has kept it when there is no network. */
    private void fetchArt(String url) {
        artHandler.removeCallbacksAndMessages(ART);
        artHandler.postAtTime(() -> {
            Bitmap image = null;
            try {
                byte[] bytes = bytes("GET", "artwork?size=" + ART_SIDE + "&url="
                        + java.net.URLEncoder.encode(url, "UTF-8"), null);
                image = shrunk(bytes);
            } catch (Exception | OutOfMemoryError e) {
                android.util.Log.w("geng-fi", "cover: " + e);
            }
            Bitmap done = image;
            handler.post(() -> {
                if (done == null || !url.equals(artUrl)) {
                    return;
                }
                art = done;
                metadataStale = true;
                updateSession(position());
                if (!dismissed && !title.isEmpty()) {
                    show();
                }
                updateWidget();
            });
        }, ART, 0);
    }

    /** The picture, no larger than twice {@link #ART_SIDE}. */
    private static Bitmap shrunk(byte[] bytes) {
        BitmapFactory.Options o = new BitmapFactory.Options();
        o.inJustDecodeBounds = true;
        BitmapFactory.decodeByteArray(bytes, 0, bytes.length, o);
        o.inJustDecodeBounds = false;
        o.inSampleSize = 1;
        while (Math.min(o.outWidth, o.outHeight) / (o.inSampleSize * 2) >= ART_SIDE) {
            o.inSampleSize *= 2;
        }
        return BitmapFactory.decodeByteArray(bytes, 0, bytes.length, o);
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
        resumeOnFocus = false;
        if (audio.requestAudioFocus(focus) == AudioManager.AUDIOFOCUS_REQUEST_FAILED) {
            // A phone call: no music over it.
            command("player/pause", null);
        }
        wifi.acquire();
    }

    private void stopped() {
        if (wake.isHeld()) wake.release();
        if (wifi.isHeld()) wifi.release();
        if (!resumeOnFocus) {
            audio.abandonAudioFocusRequest(focus);
        }
    }

    /** Tells the lock screen, the headset and the car what changed. */
    private void updateSession(long position) {
        if (metadataStale) {
            metadataStale = false;
            MediaMetadata.Builder m = new MediaMetadata.Builder()
                    .putString(MediaMetadata.METADATA_KEY_TITLE, title)
                    .putString(MediaMetadata.METADATA_KEY_ARTIST, artist)
                    .putLong(MediaMetadata.METADATA_KEY_DURATION, duration);
            if (art != null) {
                m.putBitmap(MediaMetadata.METADATA_KEY_ALBUM_ART, art);
            }
            session.setMetadata(m.build());
        }
        int state = title.isEmpty() ? PlaybackState.STATE_NONE
                : !playing ? PlaybackState.STATE_PAUSED
                : buffering ? PlaybackState.STATE_BUFFERING : PlaybackState.STATE_PLAYING;
        long now = android.os.SystemClock.elapsedRealtime();
        if (state == toldState && Math.abs(position - position()) < 1500) {
            return;
        }
        toldState = state;
        toldPlaying = state == PlaybackState.STATE_PLAYING;
        toldPosition = position;
        toldAt = now;
        long actions = PlaybackState.ACTION_PLAY | PlaybackState.ACTION_PAUSE | PlaybackState.ACTION_PLAY_PAUSE
                | PlaybackState.ACTION_SKIP_TO_NEXT | PlaybackState.ACTION_SKIP_TO_PREVIOUS
                | PlaybackState.ACTION_SEEK_TO | PlaybackState.ACTION_STOP;
        PlaybackState.Builder b = new PlaybackState.Builder()
                .setActions(actions)
                .setState(state, position, state == PlaybackState.STATE_PLAYING ? 1f : 0f);
        // Android 13 and later make their buttons from these, not from the notification.
        if (liked != null) {
            b.addCustomAction("like", text(liked ? "unlike" : "like"), icon(liked ? "liked" : "like"));
        }
        b.addCustomAction("close", text("close"), android.R.drawable.ic_menu_close_clear_cancel);
        session.setPlaybackState(b.build());
    }

    /** A text of res/values/strings.xml, in the phone's language. */
    private String text(String name) {
        return PlayerWidget.text(this, name);
    }

    /** A picture of res/drawable. */
    private int icon(String name) {
        return getResources().getIdentifier(name, "drawable", getPackageName());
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
                .setSmallIcon(icon("widget_note"))
                .setContentTitle(title)
                .setContentText(artist)
                .setLargeIcon(art)
                .setOngoing(playing)
                .setShowWhen(false)
                .setVisibility(Notification.VISIBILITY_PUBLIC)
                .setContentIntent(PendingIntent.getActivity(this, 0, open, PendingIntent.FLAG_IMMUTABLE))
                .setDeleteIntent(PendingIntent.getService(this, 9,
                        new Intent(this, PlaybackService.class).setAction("close"), PendingIntent.FLAG_IMMUTABLE))
                .addAction(action(android.R.drawable.ic_media_previous, text("previous"), "prev"))
                .addAction(playing
                        ? action(android.R.drawable.ic_media_pause, text("pause"), "toggle")
                        : action(android.R.drawable.ic_media_play, text("play"), "toggle"))
                .addAction(action(android.R.drawable.ic_media_next, text("next"), "next"));
        if (liked != null) {
            b.addAction(action(icon(liked ? "liked" : "like"), text(liked ? "unlike" : "like"), "like"));
        }
        b.addAction(action(android.R.drawable.ic_menu_close_clear_cancel, text("close"), "close"))
                .setStyle(new Notification.MediaStyle()
                        .setMediaSession(session.getSessionToken())
                        .setShowActionsInCompactView(0, 1, 2));
        Notification n = b.build();
        if (!foreground && (playing || roomWaits)) {
            try {
                if (Build.VERSION.SDK_INT >= 29) {
                    startForeground(NOTIFICATION, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK);
                } else {
                    startForeground(NOTIFICATION, n);
                }
                foreground = true;
                return;
            } catch (RuntimeException e) {
                // Started while away from the screen (Android 12 may refuse).
                android.util.Log.w("geng-fi", "foreground: " + e);
            }
        }
        getSystemService(NotificationManager.class).notify(NOTIFICATION, n);
    }

    private void command(final String path, final String json) {
        handler.post(() -> {
            try {
                request("POST", path, json == null ? "{}" : json);
            } catch (Exception ignored) {
            }
            // The button just pressed changes at once.
            commandAt = android.os.SystemClock.elapsedRealtime();
            pollIn(AFTER_COMMAND_MS);
        });
    }

    private String request(String method, String path, String json) throws Exception {
        return new String(bytes(method, path, json), StandardCharsets.UTF_8);
    }

    private byte[] bytes(String method, String path, String json) throws Exception {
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
            return readAll(in);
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

    @Override
    public void onDestroy() {
        current = null;
        PlayerWidget.idle(this);
        unregisterReceiver(noisy);
        handler.removeCallbacksAndMessages(null);
        resumeOnFocus = false;
        stopped();
        audio.abandonAudioFocusRequest(focus);
        session.release();
        thread.quitSafely();
        artThread.quitSafely();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }
}
