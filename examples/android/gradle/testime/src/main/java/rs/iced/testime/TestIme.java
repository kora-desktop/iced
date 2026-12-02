package rs.iced.testime;

import android.content.BroadcastReceiver;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.inputmethodservice.InputMethodService;
import android.os.Build;
import android.util.Log;
import android.view.View;
import android.view.inputmethod.InputConnection;
import android.widget.TextView;

/**
 * An input method driven by broadcasts:
 * {@code am broadcast -p rs.iced.testime -a rs.iced.testime.DO --es op compose --es text にほん}.
 * Each call logs its result under the tag {@code testime}.
 */
public class TestIme extends InputMethodService {
    private static final String TAG = "testime";

    private final BroadcastReceiver receiver = new BroadcastReceiver() {
        @Override
        public void onReceive(Context context, Intent intent) {
            run(intent);
        }
    };

    @Override
    public void onCreate() {
        super.onCreate();
        IntentFilter filter = new IntentFilter("rs.iced.testime.DO");
        if (Build.VERSION.SDK_INT >= 33) {
            registerReceiver(receiver, filter, Context.RECEIVER_EXPORTED);
        } else {
            registerReceiver(receiver, filter);
        }
    }

    @Override
    public void onDestroy() {
        unregisterReceiver(receiver);
        super.onDestroy();
    }

    @Override
    public View onCreateInputView() {
        TextView view = new TextView(this);
        view.setText("Test keyboard");
        view.setTextColor(0xffffffff);
        view.setBackgroundColor(0xff30343f);
        view.setPadding(48, 160, 48, 160);
        return view;
    }

    private void run(Intent intent) {
        String op = String.valueOf(intent.getStringExtra("op"));
        String text = intent.getStringExtra("text");
        InputConnection input = getCurrentInputConnection();
        ClipboardManager clipboard = getSystemService(ClipboardManager.class);
        boolean ok = true;
        String result = "";
        switch (op) {
            case "compose":
                ok = input != null && input.setComposingText(text, 1);
                break;
            case "commit":
                ok = input != null && input.commitText(text, 1);
                break;
            case "region":
                // A correction: mark a word away from the cursor, then commit over it.
                ok = input != null
                        && input.setComposingRegion(intent.getIntExtra("start", 0), intent.getIntExtra("end", 0))
                        && input.commitText(text, 1);
                break;
            case "before":
                CharSequence before = input == null ? null : input.getTextBeforeCursor(200, 0);
                ok = before != null;
                result = String.valueOf(before);
                break;
            case "clip-set":
                clipboard.setPrimaryClip(ClipData.newPlainText("testime", text));
                break;
            case "clip-get":
                ClipData clip = clipboard.getPrimaryClip();
                ok = clip != null && clip.getItemCount() > 0;
                result = ok ? String.valueOf(clip.getItemAt(0).coerceToText(this)) : "";
                break;
            default:
                ok = false;
        }
        Log.i(TAG, op + (ok ? " ok" : " failed") + (ok && !result.isEmpty() ? ": " + result : ""));
    }
}
