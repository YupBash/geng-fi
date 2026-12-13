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
