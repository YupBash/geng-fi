package io.github.yupbash.gengfi;

import android.Manifest;
import android.app.NativeActivity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.SystemClock;
import android.provider.Settings;
import android.webkit.CookieManager;
import android.text.Editable;
import android.text.InputFilter;
import android.text.InputType;
import android.text.TextWatcher;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import java.util.Locale;

/**
 * Hosts the Rust interface (libgengfi_mobile.so) and offers it what only
 * Android can do: the sign-in page, the playback service, updates.
 * Every method here is called from Rust through JNI.
 */
public class MainActivity extends NativeActivity {
    /** When the back button was pressed (handled by Rust: previous screen), 0 once seen. */
    private static volatile long backAt;

    /** Geng-fi is what the user sees. */
    static volatile boolean onScreen;

    /** The engine's address and key, once Rust knows them. */
    private static volatile String base;
    private static volatile String token;

    @Override
    public void onBackPressed() {
        backAt = SystemClock.elapsedRealtime();
        wakeUp();
    }

    /** What another app shared, until Rust takes it. */
    private String shared;

    private synchronized void keepShared(Intent intent) {
        boolean link = intent != null && Intent.ACTION_VIEW.equals(intent.getAction());
        if (intent == null || !(link || Intent.ACTION_SEND.equals(intent.getAction()))
                || (intent.getFlags() & Intent.FLAG_ACTIVITY_LAUNCHED_FROM_HISTORY) != 0) {
            return;
        }
        CharSequence text = link ? intent.getDataString() : intent.getCharSequenceExtra(Intent.EXTRA_TEXT);
        // Not again when the screen is made again.
        intent.setAction(Intent.ACTION_MAIN);
        if (text != null) {
            shared = text.length() > 4000 ? text.subSequence(0, 4000).toString() : text.toString();
            wakeUp();
        }
    }

    public synchronized String takeShared() {
        String text = shared;
        shared = null;
        return text;
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        keepShared(intent);
    }

    /** The text that was copied last; null when there is none. */
    public String clipboard() {
        ClipboardManager clipboard = getSystemService(ClipboardManager.class);
        ClipData clip = clipboard == null ? null : clipboard.getPrimaryClip();
        CharSequence text = clip == null || clip.getItemCount() == 0 ? null : clip.getItemAt(0).coerceToText(this);
        return text == null ? null : text.length() > 4000 ? text.subSequence(0, 4000).toString() : text.toString();
    }

    /** Rust draws nothing while nothing changes: this has it draw again. */
    private static native void wake();

    private static void wakeUp() {
        try {
            wake();
        } catch (UnsatisfiedLinkError e) {
            // The interface isn't up yet.
        }
    }

    /**
     * What the keyboard writes in. The interface is drawn by Rust, but a
     * keyboard needs a real text field for accents, suggestions and swiped
     * words: this one is under the interface, and Rust shows its text.
     */
    private EditText field;
    private boolean fieldChanged;
    private boolean fieldEntered;

    /** The keyboard opens on `text`, the caret after its `caret`-th character. */
    public void startTyping(String text, int caret, boolean secret, int longest) {
        runOnUiThread(() -> {
            if (field == null) {
                field = new Field(this);
                addContentView(field, new ViewGroup.LayoutParams(1, 1));
            }
            field.setInputType(secret
                    ? InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD
                    : InputType.TYPE_CLASS_TEXT);
            field.setFilters(new InputFilter[] {new InputFilter.LengthFilter(longest)});
            if (!field.getText().toString().equals(text)) {
                field.setText(text);
            }
            field.setSelection(Math.max(0, Math.min(caret, field.length())));
            synchronized (this) {
                fieldChanged = fieldEntered = false;
            }
            field.requestFocus();
            getSystemService(InputMethodManager.class).showSoftInput(field, 0);
        });
    }

    public void stopTyping() {
        runOnUiThread(() -> {
            if (field != null) {
                getSystemService(InputMethodManager.class).hideSoftInputFromWindow(field.getWindowToken(), 0);
                field.clearFocus();
            }
        });
    }

    /**
     * What was typed since the last call: the caret's place, 1 when "Enter"
     * was pressed, and the text, on a line each; null when nothing was.
     */
    public synchronized String typed() {
        if (field == null || !(fieldChanged || fieldEntered)) {
            return null;
        }
        String out = Math.max(0, field.getSelectionEnd()) + "\n" + (fieldEntered ? 1 : 0) + "\n" + field.getText();
        fieldChanged = fieldEntered = false;
        return out;
    }

    private synchronized void fieldMoved(boolean entered) {
        fieldChanged = true;
        fieldEntered |= entered;
        wakeUp();
    }

    private static final class Field extends EditText {
        private final MainActivity activity;

        Field(MainActivity activity) {
            super(activity);
            this.activity = activity;
            setSingleLine();
            setAlpha(0f);
            setImeOptions(EditorInfo.IME_ACTION_DONE | EditorInfo.IME_FLAG_NO_FULLSCREEN
                    | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
            setOnEditorActionListener((v, action, event) -> {
                activity.fieldMoved(true);
                return true;
            });
            addTextChangedListener(new TextWatcher() {
                @Override public void beforeTextChanged(CharSequence s, int start, int count, int after) {}
                @Override public void onTextChanged(CharSequence s, int start, int before, int count) {}
                @Override public void afterTextChanged(Editable s) { activity.fieldMoved(false); }
            });
        }

        @Override
        protected void onSelectionChanged(int start, int end) {
            super.onSelectionChanged(start, end);
            if (activity != null) {
                activity.fieldMoved(false);
            }
        }
    }

    /** A press seen too late (the app was asleep) is not one any more. */
    public static boolean takeBack() {
        long at = backAt;
        backAt = 0;
        return at != 0 && SystemClock.elapsedRealtime() - at < 1000;
    }

    @Override
    protected void onStart() {
        super.onStart();
        onScreen = true;
        wakeUp();
        // Android ends a service left idle in the background after a minute:
        // without it, the music would stop with the screen.
        if (base != null) {
            startPlayback(base, token);
        }
        PlaybackService.seen();
    }

    /** The answer to a permission: the page waiting for it goes on. */
    @Override
    public void onRequestPermissionsResult(int request, String[] permissions, int[] results) {
        super.onRequestPermissionsResult(request, permissions, results);
        wakeUp();
    }

    @Override
    protected void onStop() {
        onScreen = false;
        super.onStop();
    }

    /** At the first screen, Back leaves for the home screen; the music keeps playing. */
    public void leave() {
        runOnUiThread(() -> moveTaskToBack(true));
    }

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        keepShared(getIntent());
        if (Build.VERSION.SDK_INT >= 33
                && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[] {Manifest.permission.POST_NOTIFICATIONS}, 1);
        }
    }

    public String language() {
        return Locale.getDefault().getLanguage();
    }

    /** The text size chosen in Android's settings, 1 being the usual one. */
    public float fontScale() {
        return getResources().getConfiguration().fontScale;
    }

    /**
     * What the status bar (top), the navigation bar (bottom, or a side on a
     * turned phone) and the camera's hole take of the screen, in pixels: top,
     * bottom, left, right. These are the stable sizes: they stay the same
     * when a full-screen app hides the bars. Last, the keyboard's height.
     */
    public int[] insets() {
        int top = 0, bottom = 0, left = 0, right = 0, keyboard = 0;
        boolean measured = false;
        android.view.WindowInsets w = getWindow().getDecorView().getRootWindowInsets();
        if (w != null) {
            if (Build.VERSION.SDK_INT >= 30) {
                android.graphics.Insets i = w.getInsetsIgnoringVisibility(
                        android.view.WindowInsets.Type.systemBars()
                                | android.view.WindowInsets.Type.displayCutout());
                top = i.top;
                bottom = i.bottom;
                left = i.left;
                right = i.right;
                keyboard = w.getInsets(android.view.WindowInsets.Type.ime()).bottom;
            } else {
                top = w.getStableInsetTop();
                bottom = w.getStableInsetBottom();
                left = w.getStableInsetLeft();
                right = w.getStableInsetRight();
                keyboard = Math.max(0, w.getSystemWindowInsetBottom() - bottom);
                if (Build.VERSION.SDK_INT >= 28 && w.getDisplayCutout() != null) {
                    top = Math.max(top, w.getDisplayCutout().getSafeInsetTop());
                    bottom = Math.max(bottom, w.getDisplayCutout().getSafeInsetBottom());
                    left = Math.max(left, w.getDisplayCutout().getSafeInsetLeft());
                    right = Math.max(right, w.getDisplayCutout().getSafeInsetRight());
                }
            }
            measured = top > 0 || bottom > 0;
        }
        // Not laid out yet (or no insets given): the system bar sizes.
        if (!measured) {
            top = dimen("status_bar_height");
            bottom = dimen("navigation_bar_height");
        }
        return new int[] {top, bottom, left, right, keyboard};
    }

    private int dimen(String name) {
        int id = getResources().getIdentifier(name, "dimen", "android");
        return id == 0 ? 0 : getResources().getDimensionPixelSize(id);
    }

    public void startLogin() {
        startActivity(new Intent(this, LoginActivity.class));
    }

    /** Forgets the Google session of the sign-in page (at sign-out). */
    public void clearLogin() {
        runOnUiThread(() -> {
            CookieManager.getInstance().removeAllCookies(null);
            CookieManager.getInstance().flush();
        });
    }

    /** Starts the service that keeps the music going screen off. */
    public void startPlayback(String base, String token) {
        MainActivity.base = base;
        MainActivity.token = token;
        Intent i = new Intent(this, PlaybackService.class);
        i.putExtra("base", base);
        i.putExtra("token", token);
        try {
            startService(i);
        } catch (IllegalStateException e) {
            // Not on screen any more: onStart does it.
            android.util.Log.w("gengfi", "playback service: " + e);
        }
    }

    /** The permission that lets the app read the phone's music files. */
    private static String musicPermission() {
        return Build.VERSION.SDK_INT >= 33
                ? Manifest.permission.READ_MEDIA_AUDIO
                : Manifest.permission.READ_EXTERNAL_STORAGE;
    }

    public boolean hasMusicAccess() {
        return checkSelfPermission(musicPermission()) == PackageManager.PERMISSION_GRANTED;
    }

    public void askMusicAccess() {
        runOnUiThread(() -> requestPermissions(new String[] {musicPermission()}, 2));
    }

    /** The Music and Download folders, one path per line. */
    public String musicDirs() {
        StringBuilder out = new StringBuilder();
        for (String type : new String[] {android.os.Environment.DIRECTORY_MUSIC, android.os.Environment.DIRECTORY_DOWNLOADS}) {
            java.io.File dir = android.os.Environment.getExternalStoragePublicDirectory(type);
            if (dir != null) {
                out.append(dir.getAbsolutePath()).append('\n');
            }
        }
        return out.toString();
    }

    public void openUrl(String url) {
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
        } catch (Exception ignored) {
        }
    }

    private static final int PICK_COVER = 3;
    /** Largest side of a playlist cover, in pixels. */
    private static final int COVER_SIDE = 1024;

    /** Lets the user pick a picture; Rust reads what {@link #coverDone} leaves. */
    public void pickCover() {
        runOnUiThread(() -> {
            Intent i = new Intent(Intent.ACTION_GET_CONTENT);
            i.addCategory(Intent.CATEGORY_OPENABLE);
            i.setType("image/*");
            try {
                startActivityForResult(i, PICK_COVER);
            } catch (Exception e) {
                coverDone("failed");
            }
        });
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request != PICK_COVER) {
            return;
        }
        Uri picture = result == RESULT_OK && data != null ? data.getData() : null;
        if (picture == null) {
            coverDone("cancelled");
            return;
        }
        new Thread(() -> coverDone(saveCover(picture) ? "ok" : "failed")).start();
    }

    /** Copies a picture, made smaller, to files/cover-picked.jpg. */
    private boolean saveCover(Uri picture) {
        try {
            android.graphics.Bitmap image = readPicture(picture);
            if (image == null) {
                return false;
            }
            try (java.io.OutputStream out = new java.io.FileOutputStream(
                    new java.io.File(getFilesDir(), "cover-picked.jpg"))) {
                return image.compress(android.graphics.Bitmap.CompressFormat.JPEG, 90, out);
            }
        } catch (Exception | OutOfMemoryError e) {
            android.util.Log.w("gengfi", "cover: " + e);
            return false;
        }
    }

    private android.graphics.Bitmap readPicture(Uri picture) throws java.io.IOException {
        if (Build.VERSION.SDK_INT >= 28) {
            // Turns a photo the right way up, and reads HEIC.
            return android.graphics.ImageDecoder.decodeBitmap(
                    android.graphics.ImageDecoder.createSource(getContentResolver(), picture),
                    (decoder, info, source) -> {
                        decoder.setAllocator(android.graphics.ImageDecoder.ALLOCATOR_SOFTWARE);
                        int w = info.getSize().getWidth(), h = info.getSize().getHeight();
                        float k = Math.min(1f, (float) COVER_SIDE / Math.min(w, h));
                        // A very long picture (a panorama) stays within reason.
                        k = Math.min(k, 4f * COVER_SIDE / Math.max(w, h));
                        decoder.setTargetSize(Math.max(1, Math.round(w * k)), Math.max(1, Math.round(h * k)));
                    });
        }
        android.graphics.BitmapFactory.Options o = new android.graphics.BitmapFactory.Options();
        o.inJustDecodeBounds = true;
        try (java.io.InputStream in = getContentResolver().openInputStream(picture)) {
            android.graphics.BitmapFactory.decodeStream(in, null, o);
        }
        o.inJustDecodeBounds = false;
        o.inSampleSize = 1;
        while (Math.min(o.outWidth, o.outHeight) / (o.inSampleSize * 2) >= COVER_SIDE) {
            o.inSampleSize *= 2;
        }
        try (java.io.InputStream in = getContentResolver().openInputStream(picture)) {
            return android.graphics.BitmapFactory.decodeStream(in, null, o);
        }
    }

    /** Written last and in one go: Rust reads it as soon as it is there. */
    private void coverDone(String result) {
        java.io.File part = new java.io.File(getFilesDir(), "cover-done.part");
        try (java.io.OutputStream out = new java.io.FileOutputStream(part)) {
            out.write(result.getBytes(java.nio.charset.StandardCharsets.UTF_8));
        } catch (java.io.IOException e) {
            android.util.Log.w("gengfi", "cover: " + e);
            return;
        }
        if (!part.renameTo(new java.io.File(getFilesDir(), "cover-done.txt"))) {
            android.util.Log.w("gengfi", "cover: not renamed");
        }
    }

    /** An update waiting for "install unknown apps" to be allowed. */
    private boolean updatePending;

    /**
     * Opens Android's installer on the update Rust downloaded to
     * files/update.apk (served by {@link ApkProvider}). Android asks once to
     * allow installs from Geng-fi, then shows its own "Update" button.
     */
    public void installUpdate() {
        runOnUiThread(() -> {
            if (!getPackageManager().canRequestPackageInstalls()) {
                updatePending = true;
                try {
                    startActivity(new Intent(Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                            Uri.parse("package:" + getPackageName())));
                } catch (Exception ignored) {
                }
                return;
            }
            updatePending = false;
            Intent i = new Intent(Intent.ACTION_VIEW);
            i.setDataAndType(ApkProvider.uri(this), "application/vnd.android.package-archive");
            i.addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION | Intent.FLAG_ACTIVITY_NEW_TASK);
            try {
                startActivity(i);
            } catch (Exception ignored) {
            }
        });
    }

    @Override
    protected void onResume() {
        super.onResume();
        // Back from the "install unknown apps" setting: carry on.
        if (updatePending && getPackageManager().canRequestPackageInstalls()) {
            installUpdate();
        }
    }
}
