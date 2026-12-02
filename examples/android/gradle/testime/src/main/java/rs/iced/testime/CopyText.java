package rs.iced.testime;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.os.Bundle;
import android.util.Log;
import android.widget.TextView;

/**
 * Another app's copy: shows the text from the "text" extra and puts it on the clipboard.
 * Android lets only the app in front write the clipboard, so this is an activity.
 */
public class CopyText extends Activity {
    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        String text = getIntent().getStringExtra("text");
        if (text == null) {
            text = "";
        }
        TextView view = new TextView(this);
        view.setText("Copied: " + text);
        view.setPadding(48, 48, 48, 48);
        setContentView(view);
        ClipboardManager clipboard = getSystemService(ClipboardManager.class);
        clipboard.setPrimaryClip(ClipData.newPlainText("copy", text));
        Log.i("testime", "copy-text ok: " + text);
    }
}
