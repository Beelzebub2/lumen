package dev.phonedesksync.playfixture.viewer;

import android.app.Activity;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.InputFilter;
import android.text.InputType;
import android.view.ViewGroup;
import android.webkit.WebResourceRequest;
import android.webkit.WebResourceResponse;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import android.widget.Button;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.net.Uri;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.io.FileOutputStream;
import java.nio.charset.StandardCharsets;
import org.json.JSONObject;
import org.json.JSONTokener;

/** A local test-only browser. It opens the unchanged PhoneDeskSync viewer served by the installed app. */
public final class ViewerActivity extends Activity {
    private static final String HOST = "192.168.233.1";
    private static final String RESULT = "measurement.json";
    private static final String READY = "(() => {const a=document.getElementById('sound'); const v=document.querySelector('video'); const video=!!(v&&v.srcObject&&v.srcObject.getVideoTracks().some(t=>t.readyState==='live')&&v.videoWidth>0&&v.readyState>=2);const audio=!!(a&&a.srcObject&&a.srcObject.getAudioTracks().some(t=>t.readyState==='live'));return video?(audio?2:1):0;})()";
    private final Handler main = new Handler(Looper.getMainLooper());
    private WebView web;
    private TextView status;
    private EditText pin;
    private Button pair;
    private Button measure;
    private boolean measuring;
    private String probe;
    private int port;

    @Override public void onCreate(Bundle state) {
        super.onCreate(state);
        port = getIntent().getIntExtra("port", 8080);
        if (port < 8080 || port > 8090) { finish(); return; }
        try (InputStream input = getAssets().open("probe.js"); ByteArrayOutputStream bytes = new ByteArrayOutputStream()) {
            byte[] buffer = new byte[4096]; int n;
            while ((n = input.read(buffer)) != -1) bytes.write(buffer,0,n);
            probe = new String(bytes.toByteArray(), StandardCharsets.UTF_8);
        } catch (Exception fail) { finish(); return; }
        makeView();
        web.loadUrl("http://" + HOST + ":" + port + "/");
        main.postDelayed(this::pollReady, 700);
    }
    private void makeView() {
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setPadding(0, Math.round(40 * getResources().getDisplayMetrics().density), 0, 0);
        status = new TextView(this); status.setText("Viewer loading"); status.setTextSize(17);
        pin = new EditText(this);
        pin.setHint("Fixture PIN"); pin.setInputType(InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_VARIATION_PASSWORD);
        pin.setFilters(new InputFilter[] { new InputFilter.LengthFilter(6) }); pin.setSaveEnabled(false);
        pair = new Button(this); pair.setText("Pair viewer"); pair.setOnClickListener(v -> submitPin());
        measure = new Button(this); measure.setText("Measure audio"); measure.setEnabled(false); measure.setOnClickListener(v -> measure());
        root.addView(status); root.addView(pin); root.addView(pair); root.addView(measure);
        web = new WebView(this);
        web.getSettings().setJavaScriptEnabled(true);
        web.getSettings().setDomStorageEnabled(true);
        web.getSettings().setAllowFileAccess(false); web.getSettings().setAllowContentAccess(false);
        web.getSettings().setMediaPlaybackRequiresUserGesture(false);
        web.setWebViewClient(new WebViewClient() {
            @Override public WebResourceResponse shouldInterceptRequest(WebView view, WebResourceRequest request) {
                return allowed(request.getUrl()) ? null : new WebResourceResponse("text/plain", "utf-8", new ByteArrayInputStream(new byte[0]));
            }
            @Override public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) { return !allowed(request.getUrl()); }
        });
        root.addView(web, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        setContentView(root);
    }
    private boolean allowed(Uri uri) {
        return "http".equals(uri.getScheme()) && HOST.equals(uri.getHost()) && uri.getPort() == port
            && uri.getUserInfo() == null;
    }
    private void submitPin() {
        String code = pin.getText().toString();
        if (!code.matches("[0-9]{6}")) { status.setText("Enter six digits"); return; }
        pin.setText("");
        pin.clearFocus();
        // Normal input event reaches the real viewer's submitPin and cryptographic pair flow. No bypass or secret saved.
        String js = "(() => {const i=document.getElementById('pin-input'); const r=document.getElementById('remember'); if(!i||!r||i.readOnly)return false; r.checked=false; i.value='"+ code +"'; i.dispatchEvent(new Event('input',{bubbles:true})); return true;})()";
        web.evaluateJavascript(js, answer -> status.setText("true".equals(answer) ? "Pairing requested" : "Viewer PIN page unavailable"));
    }
    private void pollReady() {
        if (isFinishing() || web == null) return;
        web.evaluateJavascript(READY, answer -> {
            boolean available = "2".equals(answer);
            boolean videoOnly = "1".equals(answer);
            if (!measuring) {
                measure.setEnabled(available);
                if (available) {
                    pair.setEnabled(false); pin.setEnabled(false);
                    if (!status.getText().toString().equals("Measurement saved")) status.setText("Audio stream ready");
                } else if (videoOnly) {
                    pair.setEnabled(false); pin.setEnabled(false); status.setText("Video only stream ready");
                } else if (!pin.isEnabled()) { status.setText("No stream"); }
                else if (status.getText().toString().equals("Viewer loading")) status.setText("Viewer PIN ready");
            }
            main.postDelayed(this::pollReady, 800);
        });
    }
    private void measure() {
        if (measuring) return;
        measuring = true; measure.setEnabled(false); deleteFile(RESULT);
        status.setText("Measuring audio");
        web.evaluateJavascript(probe + "\nPdsPlaybackProbe.measure();", ignored -> main.postDelayed(() -> readResult(0), 4000));
    }
    private void readResult(int attempt) {
        web.evaluateJavascript("JSON.stringify(window.__pdsFixtureMetrics || {status:'missing'})", raw -> {
            try {
                Object value = new JSONTokener(raw).nextValue();
                JSONObject source = new JSONObject((String)value);
                String kind = source.getString("status");
                if (kind.equals("pending") && attempt < 4) { main.postDelayed(() -> readResult(attempt + 1), 800); return; }
                // Only whitelisted numeric aggregate measurements; no page content, endpoint, PIN or audio.
                JSONObject data = new JSONObject(); data.put("status", kind.equals("ok") ? "ok" : "failed");
                for (String field : new String[]{"windows","toneHits","maxRmsPpm","strongestPeakHz"}) data.put(field, source.optInt(field,0));
                try (FileOutputStream stream = openFileOutput(RESULT, MODE_PRIVATE)) { stream.write(data.toString().getBytes(StandardCharsets.UTF_8)); }
                status.setText("Measurement saved");
            } catch (Exception failure) { status.setText("Measurement failed"); }
            measuring = false;
        });
    }
    @Override protected void onResume() {
        super.onResume();
        if (status != null && !pin.isEnabled() && !measuring) status.setText("Viewer resuming");
    }
    @Override protected void onDestroy() {
        main.removeCallbacksAndMessages(null);
        if (web != null) { web.stopLoading(); web.destroy(); web = null; }
        super.onDestroy();
    }
}
