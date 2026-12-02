package rs.iced.android;

import android.graphics.PixelFormat;
import android.os.Bundle;

import com.google.androidgames.gameactivity.GameActivity;

public class MainActivity extends GameActivity {
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        // iced clears to transparent where the video layer under it should show.
        mSurfaceView.getHolder().setFormat(PixelFormat.TRANSLUCENT);
    }
}
