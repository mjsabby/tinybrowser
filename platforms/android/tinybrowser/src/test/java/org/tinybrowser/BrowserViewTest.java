package org.tinybrowser;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import android.app.Activity;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Color;
import android.os.SystemClock;
import android.text.InputType;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;
import java.nio.ByteBuffer;
import java.util.concurrent.TimeUnit;
import org.junit.Test;
import org.junit.runner.RunWith;
import org.robolectric.Robolectric;
import org.robolectric.RobolectricTestRunner;
import org.robolectric.Shadows;
import org.robolectric.annotation.Config;
import org.robolectric.annotation.GraphicsMode;
import org.robolectric.shadows.ShadowLooper;

@RunWith(RobolectricTestRunner.class)
@Config(sdk = 34, manifest = Config.NONE, qualifiers = "w400dp-h600dp-xhdpi")
@GraphicsMode(GraphicsMode.Mode.NATIVE)
public class BrowserViewTest {
    private Activity activity;
    private BrowserView view;

    /** Lets time pass, for Android and for the engine. */
    private static void pass(int milliseconds) throws InterruptedException {
        for (int i = 0; i < milliseconds; i += 16) {
            ShadowLooper.idleMainLooper(16, TimeUnit.MILLISECONDS);
            Thread.sleep(16);
        }
    }

    private Object eval(String script) throws ScriptException {
        return view.engine().eval(script);
    }

    private void show(String body) throws InterruptedException {
        view.loadHtml("<!DOCTYPE html><html lang=en><head><meta charset=utf-8><title>Test</title>"
            + "<style>body{margin:0} body>*{position:absolute;left:0}</style></head><body>" + body + "</body></html>",
            "https://example.org/");
        pass(200);
    }

    private void open(String body) throws InterruptedException {
        activity = Robolectric.buildActivity(Activity.class).setup().get();
        view = new BrowserView(activity, null, new Engine.Config().scrollbars(false));
        activity.setContentView(view);
        pass(50);
        show(body);
    }

    private int pixel(int x, int y) {
        Bitmap all = Bitmap.createBitmap(view.getWidth(), view.getHeight(), Bitmap.Config.ARGB_8888);
        view.draw(new Canvas(all));
        int found = all.getPixel(x, y);
        // Unlike devices, computers can have red and blue the other way round.
        Bitmap one = Bitmap.createBitmap(1, 1, Bitmap.Config.ARGB_8888);
        one.setPixel(0, 0, Color.RED);
        ByteBuffer bytes = ByteBuffer.allocateDirect(4);
        one.copyPixelsToBuffer(bytes);
        return bytes.get(0) != 0 ? found
            : Color.argb(Color.alpha(found), Color.blue(found), Color.green(found), Color.red(found));
    }

    private void touch(int action, float x, float y) {
        float scale = 2;
        long now = SystemClock.uptimeMillis();
        MotionEvent e = MotionEvent.obtain(now, now, action, x * scale, y * scale, 0);
        e.setSource(InputDevice.SOURCE_TOUCHSCREEN);
        view.dispatchTouchEvent(e);
    }

    private void tap(float x, float y) throws InterruptedException {
        touch(MotionEvent.ACTION_DOWN, x, y);
        pass(32);
        touch(MotionEvent.ACTION_UP, x, y);
        pass(200);
    }

    private void press(int code, int meta) {
        long now = SystemClock.uptimeMillis();
        view.dispatchKeyEvent(new KeyEvent(now, now, KeyEvent.ACTION_DOWN, code, 0, meta));
        view.dispatchKeyEvent(new KeyEvent(now, now, KeyEvent.ACTION_UP, code, 0, meta));
    }

    @Test
    public void draws() throws Exception {
        open("<div id=d style='width:100vw;height:300px;background:#f00'></div>");
        assertEquals(0xffff0000, pixel(10, 10));
        assertEquals(0xffff0000, pixel(790, 599));
        assertEquals(0xffffffff, pixel(790, 601));
        eval("d.style.background = '#00f'");
        view.refresh();
        pass(100);
        assertEquals(0xff0000ff, pixel(790, 599));
        assertEquals("Test", view.getContentDescription());
        assertEquals(400.0, eval("innerWidth"));
        assertEquals(2.0, eval("devicePixelRatio"));
        view.layout(0, 0, 500, 700);
        assertEquals(0xff0000ff, pixel(490, 10));
        assertEquals(250.0, eval("innerWidth"));
        view.destroy();
        view.refresh();
        pass(50);
    }

    @Test
    public void entersText() throws Exception {
        open("<button id=b style='top:0;width:100px;height:50px'>x</button>"
            + "<input id=i style='top:100px;width:200px;height:40px'>"
            + "<textarea id=a style='top:200px;width:200px;height:80px'></textarea>"
            + "<script>var kinds = []; b.onclick = (e) => kinds.push(e.pointerType)</script>");
        InputMethodManager keyboard = (InputMethodManager) activity.getSystemService(Context.INPUT_METHOD_SERVICE);
        tap(20, 20);
        assertEquals("touch", eval("kinds.join()"));
        assertFalse(Shadows.shadowOf(keyboard).isSoftInputVisible());
        assertNull(view.onCreateInputConnection(new EditorInfo()));
        tap(20, 120);
        assertEquals("i", eval("document.activeElement.id"));
        assertTrue(Shadows.shadowOf(keyboard).isSoftInputVisible());

        EditorInfo info = new EditorInfo();
        InputConnection input = view.onCreateInputConnection(info);
        assertEquals(EditorInfo.IME_ACTION_GO, info.imeOptions & EditorInfo.IME_MASK_ACTION);
        input.setComposingText("hel", 1);
        assertEquals("hel", eval("i.value"));
        input.setComposingText("hello", 1);
        input.commitText("hello ", 1);
        input.setComposingText("wor", 1);
        input.finishComposingText();
        input.deleteSurroundingText(2, 0);
        assertEquals("hello w", eval("i.value"));

        press(KeyEvent.KEYCODE_A, 0);
        press(KeyEvent.KEYCODE_B, KeyEvent.META_SHIFT_ON);
        press(KeyEvent.KEYCODE_DEL, 0);
        press(KeyEvent.KEYCODE_C, KeyEvent.META_SHIFT_ON);
        assertEquals("hello waC", eval("i.value"));

        ClipboardManager clipboard = (ClipboardManager) activity.getSystemService(Context.CLIPBOARD_SERVICE);
        input.performContextMenuAction(android.R.id.selectAll);
        input.performContextMenuAction(android.R.id.copy);
        assertEquals("hello waC", clipboard.getPrimaryClip().getItemAt(0).getText().toString());
        clipboard.setPrimaryClip(ClipData.newPlainText("", "pasted"));
        input.performContextMenuAction(android.R.id.paste);
        pass(50);
        assertEquals("pasted", eval("i.value"));

        tap(20, 220);
        input = view.onCreateInputConnection(info = new EditorInfo());
        assertTrue((info.inputType & InputType.TYPE_TEXT_FLAG_MULTI_LINE) != 0);
        input.commitText("one", 1);
        input.commitText("\n", 1);
        input.commitText("two", 1);
        assertEquals("one\ntwo", eval("a.value"));
        assertFalse(view.dispatchKeyEvent(new KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_BACK)));
        eval("a.blur()");
        view.refresh();
        pass(50);
        assertFalse(Shadows.shadowOf(keyboard).isSoftInputVisible());
    }

    @Test
    public void scrolls() throws Exception {
        open("<div style='height:5000px;width:10px'></div>");
        touch(MotionEvent.ACTION_DOWN, 100, 500);
        for (int y = 490; y >= 300; y -= 10) {
            pass(16);
            touch(MotionEvent.ACTION_MOVE, 100, y);
        }
        pass(16);
        double before = (Double) eval("scrollY");
        assertTrue("" + before, before > 150 && before < 210);
        touch(MotionEvent.ACTION_UP, 100, 300);
        pass(800);
        // It goes on for a while.
        double after = (Double) eval("scrollY");
        assertTrue("" + after, after > before + 50);
    }

    @Test
    public void opensLinks() throws Exception {
        open("<a href='https://example.org/x' target=_blank style='top:0;width:100px;height:50px'>x</a>");
        tap(20, 20);
        Intent intent = Shadows.shadowOf(activity).getNextStartedActivity();
        if (intent == null) intent = Shadows.shadowOf(activity.getApplication()).getNextStartedActivity();
        assertEquals("https://example.org/x", intent.getDataString());
    }
}
