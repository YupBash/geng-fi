package io.github.yupbash.gengfi;

import android.app.Activity;
import android.os.Bundle;
import android.webkit.CookieManager;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import java.io.File;
import java.io.FileOutputStream;
import java.nio.charset.StandardCharsets;

/**
 * The Google sign-in page. Once YouTube Music opens signed in, its cookies are
 * written to login-cookies.txt (Netscape format) for the engine, and the page closes.
 */
public class LoginActivity extends Activity {
    private static final String START =
            "https://accounts.google.com/ServiceLogin?ltmpl=music&service=youtube&passive=true"
                    + "&continue=https%3A%2F%2Fmusic.youtube.com%2F";

    private boolean done;
    private WebView web;

    /** Back goes to the page before (Google asks in several steps), then to Geng-fi. */
    @Override
    public void onBackPressed() {
        if (web != null && web.canGoBack()) {
            web.goBack();
        } else {
            super.onBackPressed();
        }
    }

    @Override
    protected void onDestroy() {
        if (web != null) {
            web.destroy();
            web = null;
        }
        super.onDestroy();
    }

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        web = new WebView(this);
        setContentView(web);
        final CookieManager cookies = CookieManager.getInstance();
        cookies.setAcceptCookie(true);
        cookies.setAcceptThirdPartyCookies(web, true);
        WebSettings s = web.getSettings();
        s.setJavaScriptEnabled(true);
        s.setDomStorageEnabled(true);
        // Google refuses pages that say they are an embedded WebView.
        s.setUserAgentString(s.getUserAgentString().replace("; wv", ""));
        web.setWebViewClient(new WebViewClient() {
            @Override
            public void onPageFinished(WebView view, String url) {
                if (done || url == null || !url.startsWith("https://music.youtube.com")) {
                    return;
                }
                String header = cookies.getCookie("https://music.youtube.com");
                if (header == null || !header.contains("SAPISID=")) {
                    return;
                }
                cookies.flush();
                if (save(header)) {
                    done = true;
                    finish();
                }
            }
        });
        web.loadUrl(START);
    }

    private boolean save(String header) {
        StringBuilder out = new StringBuilder("# Netscape HTTP Cookie File\n");
        long expiry = System.currentTimeMillis() / 1000 + 365L * 24 * 3600;
        for (String part : header.split(";")) {
            String p = part.trim();
            int eq = p.indexOf('=');
            if (eq <= 0) {
                continue;
            }
            out.append(".youtube.com\tTRUE\t/\tTRUE\t").append(expiry).append('\t')
                    .append(p, 0, eq).append('\t').append(p.substring(eq + 1)).append('\n');
        }
        File tmp = new File(getFilesDir(), "login-cookies.tmp");
        try (FileOutputStream f = new FileOutputStream(tmp)) {
            f.write(out.toString().getBytes(StandardCharsets.UTF_8));
        } catch (Exception e) {
            return false;
        }
        return tmp.renameTo(new File(getFilesDir(), "login-cookies.txt"));
    }
}
