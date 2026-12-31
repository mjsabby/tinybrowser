package org.tinybrowser.sample;

import android.app.Activity;
import android.os.Bundle;
import android.widget.Toast;
import org.tinybrowser.BrowserView;

/** A page that shows numbers of the application. */
public class MainActivity extends Activity {
    private BrowserView view;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        view = new BrowserView(this);
        view.engine().bind("samples", arguments -> {
            double[] values = new double[((Double) arguments[0]).intValue()];
            for (int i = 0; i < values.length; i++) values[i] = Math.sin(i / 20.0) + Math.random() * 0.3;
            return values;
        });
        view.setListener((v, name, value) -> {
            if (!name.equals("message")) return false;
            Toast.makeText(this, String.valueOf(value), Toast.LENGTH_SHORT).show();
            return true;
        });
        view.loadUrl("file:///android_asset/index.html");
        setContentView(view);
    }

    @Override
    @SuppressWarnings("deprecation")
    public void onBackPressed() {
        if (!view.goBack()) super.onBackPressed();
    }

    @Override
    protected void onDestroy() {
        view.destroy();
        super.onDestroy();
    }
}
