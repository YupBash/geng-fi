package io.github.yupbash.gengfi;

import android.Manifest;
import android.app.AlertDialog;
import android.app.NativeActivity;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.view.WindowManager;
import android.view.inputmethod.EditorInfo;
import android.webkit.CookieManager;
import android.widget.EditText;
import java.util.Locale;

/**
 * Hosts the Rust interface (libgengfi_mobile.so) and offers it what only
 * Android can do: text input, the sign-in page, the playback service.
 * Every method here is called from Rust through JNI.
 */
public class MainActivity extends NativeActivity {
    /** Text typed in the last dialog, taken once by Rust. */
    private static volatile String typed;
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

    /** Asks for a line of text with the system keyboard (accents, voice typing...). */
    public void askText(final String title, final String initial, final String ok, final String cancel) {
        runOnUiThread(() -> {
            final EditText field = new EditText(this);
            field.setText(initial);
            field.setSelection(field.getText().length());
            field.setSingleLine(true);
            field.setImeOptions(EditorInfo.IME_ACTION_DONE);
            final AlertDialog dialog = new AlertDialog.Builder(this)
                    .setTitle(title)
                    .setView(field)
                    .setPositiveButton(ok, (d, w) -> typed = field.getText().toString())
                    .setNegativeButton(cancel, null)
                    .create();
            field.setOnEditorActionListener((v, action, event) -> {
                typed = field.getText().toString();
                dialog.dismiss();
                return true;
            });
            dialog.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE);
            dialog.show();
            field.requestFocus();
        });
    }

    public static String takeText() {
        String t = typed;
        typed = null;
        return t;
    }

    /** Status bar (top) and navigation bar (bottom) heights, in pixels. */
    public int[] insets() {
        int top = 0, bottom = 0;
        android.view.WindowInsets w = getWindow().getDecorView().getRootWindowInsets();
        if (w != null) {
            top = w.getSystemWindowInsetTop();
            bottom = w.getSystemWindowInsetBottom();
        }
        // The native surface spans the whole screen while the window may
        // report no insets: fall back on the system bar sizes.
        if (top == 0) top = dimen("status_bar_height");
        if (bottom == 0) bottom = dimen("navigation_bar_height");
        return new int[] {top, bottom};
    }

    private int dimen(String name) {
        int id = getResources().getIdentifier(name, "dimen", "android");
        return id == 0 ? 0 : getResources().getDimensionPixelSize(id);
    }

    public void keepScreenOn(final boolean on) {
        runOnUiThread(() -> {
            if (on) {
                getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            } else {
                getWindow().clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
            }
        });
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

    public void openUrl(String url) {
        try {
            startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
        } catch (Exception ignored) {
        }
    }
}
