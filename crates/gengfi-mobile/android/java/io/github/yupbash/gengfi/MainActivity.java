package io.github.yupbash.gengfi;

import android.Manifest;
import android.app.NativeActivity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.Settings;
import android.webkit.CookieManager;
import java.util.Locale;

/**
 * Hosts the Rust interface (libgengfi_mobile.so) and offers it what only
 * Android can do: the sign-in page, the playback service, updates.
 * Every method here is called from Rust through JNI.
 */
public class MainActivity extends NativeActivity {
    /** The back button was pressed (handled by Rust: previous screen). */
    private static volatile boolean back;

    @Override
    public void onBackPressed() {
        back = true;
    }

    public static boolean takeBack() {
        boolean b = back;
        back = false;
        return b;
    }

    /** At the first screen, Back leaves for the home screen; the music keeps playing. */
    public void leave() {
        runOnUiThread(() -> moveTaskToBack(true));
    }

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        if (Build.VERSION.SDK_INT >= 33
                && checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[] {Manifest.permission.POST_NOTIFICATIONS}, 1);
        }
    }

    public String language() {
        return Locale.getDefault().getLanguage();
    }

    /**
     * Status bar (top) and navigation bar (bottom) heights, in pixels.
     * These are the stable sizes: they leave out the keyboard and stay the
     * same when a full-screen app hides the bars.
     */
    public int[] insets() {
        int top = 0, bottom = 0;
        boolean measured = false;
        android.view.WindowInsets w = getWindow().getDecorView().getRootWindowInsets();
        if (w != null) {
            if (Build.VERSION.SDK_INT >= 30) {
                android.graphics.Insets i = w.getInsetsIgnoringVisibility(
                        android.view.WindowInsets.Type.systemBars()
                                | android.view.WindowInsets.Type.displayCutout());
                top = i.top;
                bottom = i.bottom;
            } else {
                top = w.getStableInsetTop();
                bottom = w.getStableInsetBottom();
                if (Build.VERSION.SDK_INT >= 28 && w.getDisplayCutout() != null) {
                    top = Math.max(top, w.getDisplayCutout().getSafeInsetTop());
                    bottom = Math.max(bottom, w.getDisplayCutout().getSafeInsetBottom());
                }
            }
            measured = top > 0 || bottom > 0;
        }
        // Not laid out yet (or no insets given): the system bar sizes.
        if (!measured) {
            top = dimen("status_bar_height");
            bottom = dimen("navigation_bar_height");
        }
        return new int[] {top, bottom};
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
        Intent i = new Intent(this, PlaybackService.class);
        i.putExtra("base", base);
        i.putExtra("token", token);
        startService(i);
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
