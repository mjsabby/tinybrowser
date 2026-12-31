package org.tinybrowser;

import android.app.AlertDialog;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.content.pm.PackageManager;
import android.content.res.Configuration;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.Rect;
import android.net.Uri;
import android.os.Build;
import android.os.Handler;
import android.os.Looper;
import android.text.InputType;
import android.util.AttributeSet;
import android.util.Log;
import android.view.Choreographer;
import android.view.InputDevice;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.PointerIcon;
import android.view.View;
import android.view.inputmethod.BaseInputConnection;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputConnection;
import android.view.inputmethod.InputMethodManager;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.util.Collections;
import java.util.Locale;
import java.util.Map;
import java.util.TimeZone;

/**
 * Shows pages. All of it is used on the main thread.
 *
 * <pre>{@code
 * BrowserView view = new BrowserView(context);
 * view.engine().bind("rows", arguments -> new double[] {1, 2, 3});
 * view.loadUrl("file:///android_asset/report.html");
 * setContentView(view);
 * }</pre>
 *
 * <p>Call {@link #destroy} when the view is not needed any more, for example in
 * {@code Activity.onDestroy}.
 */
public class BrowserView extends View {
    private static final String TAG = "tinybrowser";
    /** Pictures are kept in parts of this height, so that only some have to go to the GPU. */
    private static final int BAND = 256;

    /** Gets to know what pages tell. */
    public interface Listener {
        /**
         * Something has happened; {@code docs/EMBEDDING.md} lists the names and values. If this
         * returns false, the view does what is usual, if there is something.
         */
        boolean onEvent(BrowserView view, String name, Object value);
    }

    private final Handler handler = new Handler(Looper.getMainLooper());
    private final Runnable update = this::update;
    private final Choreographer.FrameCallback frame = time -> draw();
    private final ClipboardManager clipboard;
    private final InputMethodManager keyboard;
    private Engine engine;
    private Listener listener;

    private float scale;
    private ByteBuffer pixels;
    private Bitmap[] bands = {};
    private int width, height;
    private boolean isFrameDue, isUpdating, isVisible = true;

    /** The field that has the focus, or null. */
    private Map<?, ?> field;
    private String composing = "";
    private int button = Engine.LEFT;

    public BrowserView(Context context) {
        this(context, null, new Engine.Config());
    }

    public BrowserView(Context context, AttributeSet attributes) {
        this(context, attributes, new Engine.Config());
    }

    /**
     * With settings of your own. The size, the scale, the language, the time zone, colors and
     * where pages are loaded from are taken care of; a loader that you set is asked first.
     */
    public BrowserView(Context context, AttributeSet attributes, Engine.Config config) {
        super(context, attributes);
        clipboard = (ClipboardManager) context.getSystemService(Context.CLIPBOARD_SERVICE);
        keyboard = (InputMethodManager) context.getSystemService(Context.INPUT_METHOD_SERVICE);
        scale = getResources().getDisplayMetrics().density;
        android.util.DisplayMetrics screen = getResources().getDisplayMetrics();
        PackageManager packages = context.getPackageManager();
        engine = new Engine(new Engine.Config()
            .size(1, 1, scale)
            .screen(screen.widthPixels, screen.heightPixels)
            .dark(isDark(getResources().getConfiguration()))
            .touch(packages.hasSystemFeature(PackageManager.FEATURE_TOUCHSCREEN))
            .language(Locale.getDefault().toLanguageTag())
            .timezone(TimeZone.getDefault().getID())
            .storage(new java.io.File(context.getFilesDir(), TAG).getPath())
            .with(config)
            .loader(new AndroidLoader(context.getApplicationContext(), config.loader()))
            .wake(() -> handler.post(update)));
        setFocusable(true);
        setFocusableInTouchMode(true);
        if (Build.VERSION.SDK_INT >= 26) setDefaultFocusHighlightEnabled(false);
    }

    /** What the view shows. Call {@link #refresh} after you have done something with it. */
    public Engine engine() {
        return engine;
    }

    public void setListener(Listener listener) {
        this.listener = listener;
    }

    public void loadUrl(String url) {
        engine.loadUrl(url);
        refresh();
    }

    public void loadHtml(String html, String base) {
        engine.loadHtml(html, base);
        refresh();
    }

    /** Goes back in the history. Returns false if there is nothing to go back to. */
    public boolean goBack() {
        boolean went = engine.go(-1);
        refresh();
        return went;
    }

    /** Ends the page. The view stays empty. */
    public void destroy() {
        stop();
        if (engine != null) engine.close();
        engine = null;
        bands = new Bitmap[0];
        pixels = null;
    }

    /** Takes care of what the engine has to do now. */
    public void refresh() {
        handler.removeCallbacks(update);
        handler.post(update);
    }

    private void stop() {
        handler.removeCallbacks(update);
        Choreographer.getInstance().removeFrameCallback(frame);
        isFrameDue = false;
    }

    // ---- time and pictures ----

    private void update() {
        // A listener can do something that comes back here.
        if (engine == null || isUpdating) return;
        isUpdating = true;
        double wait;
        try {
            wait = engine.run();
            tell();
        } finally {
            isUpdating = false;
        }
        handler.removeCallbacks(update);
        if (engine == null) return;
        if (wait == Engine.FRAME) {
            if (!isFrameDue && isVisible && width > 0) {
                isFrameDue = true;
                Choreographer.getInstance().postFrameCallback(frame);
            }
        } else if (wait >= 0) {
            handler.postDelayed(update, (long) Math.ceil(wait));
        }
    }

    private void draw() {
        isFrameDue = false;
        if (engine == null || pixels == null) return;
        int[] areas = engine.frame();
        int top = height, bottom = 0;
        for (int i = 0; i + 3 < areas.length; i += 4) {
            engine.paint(pixels, width, areas[i], areas[i + 1], areas[i + 2], areas[i + 3]);
        }
        for (int b = 0; b < bands.length; b++) {
            int from = b * BAND, to = Math.min(height, from + BAND);
            boolean isTouched = false;
            for (int i = 0; i + 3 < areas.length; i += 4) isTouched |= areas[i + 1] < to && areas[i + 3] > from;
            if (!isTouched) continue;
            pixels.limit(to * width * 4).position(from * width * 4);
            bands[b].copyPixelsFromBuffer(pixels);
            pixels.clear();
            top = Math.min(top, from);
            bottom = Math.max(bottom, to);
        }
        if (top < bottom) invalidate();
        update();
    }

    @Override
    protected void onDraw(Canvas canvas) {
        for (int b = 0; b < bands.length; b++) canvas.drawBitmap(bands[b], 0, b * BAND, null);
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldWidth, int oldHeight) {
        super.onSizeChanged(w, h, oldWidth, oldHeight);
        if (engine == null) return;
        width = w;
        height = h;
        if (w <= 0 || h <= 0) {
            bands = new Bitmap[0];
            pixels = null;
            return;
        }
        pixels = ByteBuffer.allocateDirect(w * h * 4).order(ByteOrder.nativeOrder());
        bands = new Bitmap[(h + BAND - 1) / BAND];
        for (int b = 0; b < bands.length; b++) {
            bands[b] = Bitmap.createBitmap(w, Math.min(BAND, h - b * BAND), Bitmap.Config.ARGB_8888);
            bands[b].setDensity(Bitmap.DENSITY_NONE);
        }
        engine.resize(w, h, scale);
        engine.invalidate();
        // Without this, the old picture would be stretched until the next one.
        engine.run();
        draw();
    }

    private static boolean isDark(Configuration c) {
        return (c.uiMode & Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES;
    }

    @Override
    protected void onConfigurationChanged(Configuration c) {
        super.onConfigurationChanged(c);
        if (engine == null) return;
        engine.setDark(isDark(c));
        scale = getResources().getDisplayMetrics().density;
        if (width > 0) engine.resize(width, height, scale);
        refresh();
    }

    @Override
    protected void onWindowVisibilityChanged(int visibility) {
        super.onWindowVisibilityChanged(visibility);
        isVisible = visibility == VISIBLE;
        if (isVisible) refresh();
    }

    @Override
    protected void onAttachedToWindow() {
        super.onAttachedToWindow();
        refresh();
    }

    @Override
    protected void onDetachedFromWindow() {
        stop();
        super.onDetachedFromWindow();
    }

    // ---- what the page tells ----

    private void tell() {
        for (Engine.Event e : engine.events()) {
            boolean isDone = listener != null && listener.onEvent(this, e.name, e.value);
            if (engine == null) return;
            if (!isDone) handle(e.name, e.value);
        }
    }

    private void handle(String name, Object value) {
        switch (name) {
            case "title":
                setContentDescription((String) value);
                break;
            case "console": {
                Map<?, ?> m = (Map<?, ?>) value;
                boolean isBad = "error".equals(m.get("level")) || "warn".equals(m.get("level"));
                Log.println(isBad ? Log.WARN : Log.DEBUG, TAG, String.valueOf(m.get("text")));
                break;
            }
            case "failed":
                Log.w(TAG, String.valueOf(value));
                break;
            case "copy":
                clipboard.setPrimaryClip(ClipData.newPlainText("", (String) value));
                break;
            case "paste": {
                ClipData clip = clipboard.getPrimaryClip();
                if (clip != null && clip.getItemCount() > 0) {
                    engine.paste(clip.getItemAt(0).coerceToText(getContext()).toString());
                    refresh();
                }
                break;
            }
            case "textinput":
                setField((Map<?, ?>) value);
                break;
            case "cursor":
                if (Build.VERSION.SDK_INT >= 24) {
                    setPointerIcon(PointerIcon.getSystemIcon(getContext(), cursor((String) value)));
                }
                break;
            case "alert":
                new AlertDialog.Builder(getContext())
                    .setMessage((String) value)
                    .setPositiveButton(android.R.string.ok, null)
                    .show();
                break;
            case "navigate":
                open((String) ((Map<?, ?>) value).get("url"));
                break;
            case "choosefiles":
                // Nothing is chosen, so that the page can go on.
                engine.chooseFiles(Collections.emptyList());
                break;
            default:
                break;
        }
    }

    private void open(String url) {
        if (!url.startsWith("https:") && !url.startsWith("http:") && !url.startsWith("mailto:")) return;
        try {
            Intent intent = new Intent(Intent.ACTION_VIEW, Uri.parse(url));
            getContext().startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK));
        } catch (RuntimeException e) {
            Log.w(TAG, "Nothing opens " + url);
        }
    }

    private static int cursor(String name) {
        switch (name) {
            case "pointer":
                return PointerIcon.TYPE_HAND;
            case "text":
                return PointerIcon.TYPE_TEXT;
            case "vertical-text":
                return PointerIcon.TYPE_VERTICAL_TEXT;
            case "crosshair":
                return PointerIcon.TYPE_CROSSHAIR;
            case "wait":
            case "progress":
                return PointerIcon.TYPE_WAIT;
            case "help":
                return PointerIcon.TYPE_HELP;
            case "grab":
                return PointerIcon.TYPE_GRAB;
            case "grabbing":
                return PointerIcon.TYPE_GRABBING;
            case "move":
            case "all-scroll":
                return PointerIcon.TYPE_ALL_SCROLL;
            case "copy":
                return PointerIcon.TYPE_COPY;
            case "alias":
                return PointerIcon.TYPE_ALIAS;
            case "cell":
                return PointerIcon.TYPE_CELL;
            case "context-menu":
                return PointerIcon.TYPE_CONTEXT_MENU;
            case "not-allowed":
            case "no-drop":
                return PointerIcon.TYPE_NO_DROP;
            case "zoom-in":
                return PointerIcon.TYPE_ZOOM_IN;
            case "zoom-out":
                return PointerIcon.TYPE_ZOOM_OUT;
            case "col-resize":
            case "ew-resize":
            case "e-resize":
            case "w-resize":
                return PointerIcon.TYPE_HORIZONTAL_DOUBLE_ARROW;
            case "row-resize":
            case "ns-resize":
            case "n-resize":
            case "s-resize":
                return PointerIcon.TYPE_VERTICAL_DOUBLE_ARROW;
            case "nesw-resize":
            case "ne-resize":
            case "sw-resize":
                return PointerIcon.TYPE_TOP_RIGHT_DIAGONAL_DOUBLE_ARROW;
            case "nwse-resize":
            case "nw-resize":
            case "se-resize":
                return PointerIcon.TYPE_TOP_LEFT_DIAGONAL_DOUBLE_ARROW;
            case "none":
                return PointerIcon.TYPE_NULL;
            default:
                return PointerIcon.TYPE_ARROW;
        }
    }

    // ---- fingers and mice ----

    private static int modifiers(int meta) {
        return ((meta & KeyEvent.META_SHIFT_ON) != 0 ? Engine.SHIFT : 0)
            | ((meta & KeyEvent.META_CTRL_ON) != 0 ? Engine.CONTROL : 0)
            | ((meta & KeyEvent.META_ALT_ON) != 0 ? Engine.ALT : 0)
            | ((meta & KeyEvent.META_META_ON) != 0 ? Engine.META : 0);
    }

    private boolean send(int phase, MotionEvent e, int i) {
        int tool = e.getToolType(i);
        int kind = tool == MotionEvent.TOOL_TYPE_MOUSE ? Engine.MOUSE
            : tool == MotionEvent.TOOL_TYPE_STYLUS || tool == MotionEvent.TOOL_TYPE_ERASER ? Engine.PEN : Engine.TOUCH;
        return engine.pointer(phase, kind, e.getX(i) / scale, e.getY(i) / scale, button, e.getPointerId(i),
            Math.min(1, e.getPressure(i)), modifiers(e.getMetaState()));
    }

    @Override
    public boolean onTouchEvent(MotionEvent e) {
        if (engine == null) return false;
        int i = e.getActionIndex();
        switch (e.getActionMasked()) {
            case MotionEvent.ACTION_DOWN: {
                requestFocus();
                int buttons = e.getButtonState();
                button = (buttons & MotionEvent.BUTTON_SECONDARY) != 0 ? Engine.RIGHT
                    : (buttons & MotionEvent.BUTTON_TERTIARY) != 0 ? Engine.MIDDLE : Engine.LEFT;
                // Pages scroll themselves.
                if (getParent() != null) getParent().requestDisallowInterceptTouchEvent(true);
                send(Engine.DOWN, e, i);
                break;
            }
            case MotionEvent.ACTION_POINTER_DOWN:
                send(Engine.DOWN, e, i);
                break;
            case MotionEvent.ACTION_MOVE:
                for (int p = 0; p < e.getPointerCount(); p++) send(Engine.MOVE, e, p);
                break;
            case MotionEvent.ACTION_UP:
                send(Engine.UP, e, i);
                button = Engine.LEFT;
                performClick();
                // The user can have hidden the keyboard meanwhile.
                if (field != null) keyboard.showSoftInput(this, 0);
                break;
            case MotionEvent.ACTION_POINTER_UP:
                send(Engine.UP, e, i);
                break;
            case MotionEvent.ACTION_CANCEL:
                for (int p = 0; p < e.getPointerCount(); p++) send(Engine.CANCEL, e, p);
                break;
            default:
                return false;
        }
        update();
        return true;
    }

    @Override
    public boolean performClick() {
        return super.performClick();
    }

    @Override
    public boolean onHoverEvent(MotionEvent e) {
        if (engine == null) return false;
        // This also comes when a button is pressed.
        boolean isLeaving = e.getActionMasked() == MotionEvent.ACTION_HOVER_EXIT && e.getButtonState() == 0;
        send(isLeaving ? Engine.LEAVE : Engine.MOVE, e, 0);
        update();
        return true;
    }

    @Override
    public boolean onGenericMotionEvent(MotionEvent e) {
        boolean isWheel = e.getActionMasked() == MotionEvent.ACTION_SCROLL
            && e.isFromSource(InputDevice.SOURCE_CLASS_POINTER);
        if (engine == null || !isWheel) return super.onGenericMotionEvent(e);
        float dx = -e.getAxisValue(MotionEvent.AXIS_HSCROLL), dy = -e.getAxisValue(MotionEvent.AXIS_VSCROLL);
        float step = 64;
        int keys = modifiers(e.getMetaState());
        boolean isUsed = engine.wheel(e.getX() / scale, e.getY() / scale, dx * step, dy * step, keys);
        update();
        return isUsed;
    }

    // ---- keys ----

    @Override
    protected void onFocusChanged(boolean on, int direction, Rect from) {
        super.onFocusChanged(on, direction, from);
        if (engine == null) return;
        engine.focus(on);
        refresh();
    }

    @Override
    public void onWindowFocusChanged(boolean on) {
        super.onWindowFocusChanged(on);
        if (engine == null) return;
        engine.focus(on && isFocused());
        refresh();
    }

    @Override
    public boolean onKeyDown(int code, KeyEvent e) {
        return key(code, e, true) || super.onKeyDown(code, e);
    }

    @Override
    public boolean onKeyUp(int code, KeyEvent e) {
        return key(code, e, false) || super.onKeyUp(code, e);
    }

    private boolean key(int keyCode, KeyEvent e, boolean down) {
        if (engine == null) return false;
        String name = Keys.name(keyCode, e), code = Keys.code(keyCode);
        if (name == null) return false;
        int keys = modifiers(e.getMetaState());
        boolean isUsed = engine.key(name, code, down, e.getRepeatCount() > 0, keys);
        boolean isText = Keys.isText(name) && (keys & (Engine.CONTROL | Engine.META)) == 0;
        if (down && isText) engine.text(name);
        update();
        return isUsed || isText || field != null;
    }

    // ---- text from a keyboard on the screen ----

    private void setField(Map<?, ?> value) {
        boolean isSame = field != null && value != null && field.get("type").equals(value.get("type"))
            && field.get("multiline").equals(value.get("multiline"));
        field = value;
        if (isSame) return;
        composing = "";
        keyboard.restartInput(this);
        if (value == null) {
            keyboard.hideSoftInputFromWindow(getWindowToken(), 0);
        } else {
            keyboard.showSoftInput(this, 0);
        }
    }

    @Override
    public boolean onCheckIsTextEditor() {
        return field != null;
    }

    @Override
    public InputConnection onCreateInputConnection(EditorInfo info) {
        if (field == null) return null;
        info.imeOptions = EditorInfo.IME_FLAG_NO_FULLSCREEN | EditorInfo.IME_FLAG_NO_EXTRACT_UI;
        info.inputType = inputType(String.valueOf(field.get("type")), Boolean.TRUE.equals(field.get("multiline")));
        if (Boolean.TRUE.equals(field.get("multiline"))) {
            info.imeOptions |= EditorInfo.IME_FLAG_NO_ENTER_ACTION;
        } else {
            info.imeOptions |= "search".equals(field.get("type")) ? EditorInfo.IME_ACTION_SEARCH
                : EditorInfo.IME_ACTION_GO;
        }
        return new Input();
    }

    private static int inputType(String type, boolean multiline) {
        int text = InputType.TYPE_CLASS_TEXT;
        switch (type) {
            case "number":
                return InputType.TYPE_CLASS_NUMBER | InputType.TYPE_NUMBER_FLAG_DECIMAL
                    | InputType.TYPE_NUMBER_FLAG_SIGNED;
            case "tel":
                return InputType.TYPE_CLASS_PHONE;
            case "email":
                return text | InputType.TYPE_TEXT_VARIATION_WEB_EMAIL_ADDRESS;
            case "url":
                return text | InputType.TYPE_TEXT_VARIATION_URI;
            case "password":
                return text | InputType.TYPE_TEXT_VARIATION_WEB_PASSWORD;
            default:
                return text | InputType.TYPE_TEXT_VARIATION_WEB_EDIT_TEXT
                    | (multiline ? InputType.TYPE_TEXT_FLAG_MULTI_LINE : 0);
        }
    }

    /** What the keyboard on the screen talks to. The text itself stays in the page. */
    private final class Input extends BaseInputConnection {
        Input() {
            super(BrowserView.this, false);
        }

        private boolean press(String name) {
            if (engine == null) return false;
            engine.key(name, name, true, false, 0);
            engine.key(name, name, false, false, 0);
            update();
            return true;
        }

        @Override
        public boolean commitText(CharSequence text, int cursor) {
            if (engine == null) return false;
            composing = "";
            if (text.toString().equals("\n")) return press("Enter");
            engine.text(text.toString());
            update();
            return true;
        }

        @Override
        public boolean setComposingText(CharSequence text, int cursor) {
            if (engine == null) return false;
            composing = text.toString();
            engine.compose(composing);
            update();
            return true;
        }

        @Override
        public boolean finishComposingText() {
            return composing.isEmpty() || commitText(composing, 1);
        }

        @Override
        public boolean setComposingRegion(int start, int end) {
            return false;
        }

        @Override
        public boolean deleteSurroundingText(int before, int after) {
            for (int i = 0; i < before; i++) press("Backspace");
            for (int i = 0; i < after; i++) press("Delete");
            return true;
        }

        @Override
        public boolean deleteSurroundingTextInCodePoints(int before, int after) {
            return deleteSurroundingText(before, after);
        }

        @Override
        public boolean performEditorAction(int action) {
            return press("Enter");
        }

        @Override
        public boolean performContextMenuAction(int id) {
            if (engine == null) return false;
            String key = id == android.R.id.selectAll ? "a" : id == android.R.id.copy ? "c"
                : id == android.R.id.cut ? "x" : id == android.R.id.paste ? "v" : null;
            if (key == null) return false;
            String code = "Key" + key.toUpperCase(Locale.ROOT);
            engine.key(key, code, true, false, Engine.CONTROL);
            engine.key(key, code, false, false, Engine.CONTROL);
            update();
            return true;
        }

        @Override
        public CharSequence getTextBeforeCursor(int length, int flags) {
            return "";
        }

        @Override
        public CharSequence getTextAfterCursor(int length, int flags) {
            return "";
        }
    }
}
