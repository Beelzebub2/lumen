package dev.lumen.screencast;

import android.app.Activity;
import android.content.Intent;
import android.os.Bundle;
import android.widget.Toast;

/**
 * "Send to PC" in Android's share sheet: text or a link shared from any app goes to the linked PCs' clipboards.
 * Shows no window of its own, only a short message saying where the text went.
 */
public class ShareActivity extends Activity {

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        Intent intent = getIntent();
        CharSequence text = Intent.ACTION_SEND.equals(intent.getAction()) ? intent.getCharSequenceExtra(Intent.EXTRA_TEXT) : null;
        String message;
        if (text == null || text.toString().trim().isEmpty()) {
            message = getString(R.string.share_nothing);
        } else {
            int sent = Bridge.textShared(text.toString());
            if (sent < 0) {
                message = getString(R.string.share_link_off);
            } else if (sent == 0) {
                message = getString(R.string.share_waiting);
            } else {
                message = getResources().getQuantityString(R.plurals.share_sent, sent, sent);
            }
        }
        Toast.makeText(this, message, Toast.LENGTH_LONG).show();
        finish();
    }
}
