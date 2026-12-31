package org.tinybrowser;

import java.nio.ByteBuffer;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;

/**
 * A page in a window or a part of one, without the window. On Android, {@code BrowserView} is
 * easier to use.
 *
 * <p>An engine is used on the thread that has made it, apart from {@link #interrupt}. It cannot be
 * used from a function that it is calling.
 *
 * <p>Values from and for scripts are {@code null}, {@link Boolean}, numbers (from scripts always
 * {@link Double}), {@link String}, {@code byte[]}, {@code double[]}, {@code float[]},
 * {@code int[]}, {@link List} and {@link Map} with text as keys. The arrays are typed arrays in
 * scripts, which is the quickest way to hand over much data.
 */
public final class Engine implements AutoCloseable {
    /** Results of {@link #run}: a new picture is wanted, or nothing at all. */
    public static final double FRAME = -1, IDLE = -2;

    /** What a pointer does. */
    public static final int MOVE = 0, DOWN = 1, UP = 2, CANCEL = 3, LEAVE = 4;
    /** Kinds of pointers. */
    public static final int MOUSE = 0, TOUCH = 1, PEN = 2;
    /** Buttons of a mouse. */
    public static final int LEFT = 0, MIDDLE = 1, RIGHT = 2, BACK = 3, FORWARD = 4;
    /** Keys that are held down, to be added up. */
    public static final int SHIFT = 1, CONTROL = 2, ALT = 4, META = 8;

    static {
        System.loadLibrary("tinybrowser_jni");
    }

    /** Settings of an engine. What is not set has a sensible value. */
    public static final class Config {
        private final Map<String, Object> values = new LinkedHashMap<>();
        private final List<Object> fonts = new ArrayList<>();
        private Loader loader;
        private Runnable wake;

        private Config set(String name, Object value) {
            values.put(name, value);
            return this;
        }

        /** Takes over everything that another configuration has set. */
        Config with(Config other) {
            values.putAll(other.values);
            return this;
        }

        Loader loader() {
            return loader;
        }

        /** The size in pixels of the device and how many of them are a pixel in CSS. */
        public Config size(int width, int height, float scale) {
            return set("width", width).set("height", height).set("scale", scale);
        }

        public Config screen(int width, int height) {
            return set("screenWidth", width).set("screenHeight", height);
        }

        public Config dark(boolean on) {
            return set("dark", on);
        }

        public Config reducedMotion(boolean on) {
            return set("reducedMotion", on);
        }

        /** Whether the main way of pointing is a finger. */
        public Config touch(boolean on) {
            return set("touch", on);
        }

        /** Parts at the edges that the device covers, in CSS pixels. */
        public Config safeArea(float top, float right, float bottom, float left) {
            return set("safeArea", Arrays.asList(top, right, bottom, left));
        }

        /** The color behind the page as {@code 0xAARRGGBB}. */
        public Config background(int color) {
            return set("background", color);
        }

        /** The language as a tag such as {@code en-US}. */
        public Config language(String tag) {
            return set("language", tag);
        }

        /** The time zone such as {@code Europe/Berlin}. */
        public Config timezone(String name) {
            return set("timezone", name);
        }

        /** The folder for {@code localStorage}. Without one, it is forgotten with the engine. */
        public Config storage(String folder) {
            return set("storage", folder);
        }

        /** How much memory scripts can use, in bytes. */
        public Config memoryLimit(long bytes) {
            return set("memoryLimit", bytes);
        }

        /** How many threads draw. */
        public Config threads(int count) {
            return set("threads", count);
        }

        /** Whether pages can load files of this device. */
        public Config readFiles(boolean on) {
            return set("readFiles", on);
        }

        /** Whether links are followed, or only reported as events. */
        public Config followLinks(boolean on) {
            return set("followLinks", on);
        }

        public Config scrollbars(boolean on) {
            return set("scrollbars", on);
        }

        /** Whether time only passes by {@link Engine#advance}, for tests. */
        public Config manualTime(boolean on) {
            return set("manualTime", on);
        }

        /** A font for {@code font-family}: the content of a TTF, OTF, WOFF or WOFF2 file. */
        public Config font(String family, byte[] data) {
            fonts.add(Arrays.asList(family, data));
            return set("fonts", fonts);
        }

        /** Where pages and what belongs to them come from. */
        public Config loader(Loader loader) {
            this.loader = loader;
            return this;
        }

        /**
         * Called on any thread when {@link Engine#run} has something to do. It should only
         * arrange for that.
         */
        public Config wake(Runnable wake) {
            this.wake = wake;
            return this;
        }
    }

    /** Something that a page tells. The names and values are those in {@code docs/EMBEDDING.md}. */
    public static final class Event {
        public final String name;
        public final Object value;

        Event(String name, Object value) {
            this.name = name;
            this.value = value;
        }

        @Override
        public String toString() {
            return name + " " + value;
        }
    }

    /** A file that the user has chosen. */
    public static final class File {
        final String name, type;
        final byte[] data;
        final double modified;

        public File(String name, String type, byte[] data, long modified) {
            this.name = name;
            this.type = type;
            this.data = data;
            this.modified = modified;
        }
    }

    private final Loader loader;
    private final Runnable wake;
    /** What scripts can call, by number: a {@link Function} or an {@link AsyncFunction}. */
    private final List<Object> functions = new ArrayList<>();
    private final Object lock = new Object();
    private long handle;

    public Engine(Config config) {
        loader = config.loader;
        wake = config.wake;
        handle = create(this, Codec.write(config.values));
        if (handle == 0) throw new IllegalStateException("The engine cannot be made");
    }

    /** Ends everything. Nothing else can be done with the engine afterwards. */
    @Override
    public void close() {
        long h = handle;
        synchronized (lock) {
            handle = 0;
        }
        if (h != 0) destroy(h);
    }

    private Object ask(Object... request) {
        if (handle == 0) throw new IllegalStateException("The engine is closed");
        byte[] r = command(handle, Codec.write(request));
        if (r == null) {
            throw new IllegalStateException("The engine is busy, belongs to another thread, or has failed");
        }
        return Codec.read(r);
    }

    private boolean is(Object... request) {
        return (Boolean) ask(request);
    }

    // ---- pages ----

    /** Shows a document. The base is its address, which others in it are relative to. */
    public void loadHtml(String html, String base) {
        ask("loadHtml", html, base);
    }

    /** Loads a page. The one before stays until it has arrived. */
    public void loadUrl(String url) {
        ask("loadUrl", url);
    }

    public void reload() {
        ask("reload");
    }

    /** Goes to the page that is so many steps away in the history. */
    public boolean go(int by) {
        return is("go", by);
    }

    public boolean canGo(int by) {
        return is("canGo", by);
    }

    public String url() {
        return (String) ask("url");
    }

    public String title() {
        return (String) ask("title");
    }

    // ---- time and pictures ----

    /**
     * Does everything that can be done now. To be called after anything else was done with the
     * engine and when it has asked for it. Returns {@link #FRAME}, {@link #IDLE} or the time in
     * milliseconds until the next call.
     */
    public double run() {
        return (Double) ask("run");
    }

    /** Runs until the page is complete or the time is up. Returns whether it is complete. */
    public boolean settle(double milliseconds) {
        return is("settle", milliseconds);
    }

    /** Lets time pass if it does not do that by itself. */
    public void advance(double milliseconds) {
        ask("advance", milliseconds);
    }

    /**
     * Prepares the next picture. Returns the areas that have changed, four numbers for each: left,
     * top, right and bottom in pixels of the device.
     */
    public int[] frame() {
        return (int[]) ask("frame");
    }

    /**
     * Draws an area into a direct buffer that is large enough for the whole picture. Pixels are
     * bytes for red, green, blue and alpha; the colors are multiplied with alpha.
     *
     * @param stride how many pixels there are from one row to the next
     */
    public void paint(ByteBuffer buffer, int stride, int left, int top, int right, int bottom) {
        if (handle == 0) throw new IllegalStateException("The engine is closed");
        if (!paint(handle, buffer, stride, left, top, right, bottom)) {
            throw new IllegalArgumentException("The buffer is not direct or too small, or the engine is busy");
        }
    }

    public void resize(int width, int height, float scale) {
        ask("resize", width, height, scale);
    }

    /** Everything has to be drawn again. */
    public void invalidate() {
        ask("invalidate");
    }

    public void setDark(boolean on) {
        ask("dark", on);
    }

    public void setReducedMotion(boolean on) {
        ask("reducedMotion", on);
    }

    public void setSafeArea(float top, float right, float bottom, float left) {
        ask("safeArea", top, right, bottom, left);
    }

    // ---- the user ----

    /**
     * Tells what a mouse, a finger or a pen does, in CSS pixels. Returns whether the page has used
     * it.
     */
    public boolean pointer(int phase, int kind, float x, float y, int button, int id, float pressure, int modifiers) {
        return is("pointer", phase, kind, x, y, button, id, pressure, modifiers);
    }

    /** Turns the wheel. Returns whether anything can use it. */
    public boolean wheel(float x, float y, float dx, float dy, int modifiers) {
        return is("wheel", x, y, dx, dy, modifiers);
    }

    /**
     * A key goes down or up, with the names that {@code KeyboardEvent} has for it. Text is
     * entered with {@link #text}. Returns whether the page has used it.
     */
    public boolean key(String key, String code, boolean down, boolean repeat, int modifiers) {
        return is("key", key, code, down, repeat, modifiers);
    }

    public void text(String text) {
        ask("text", text);
    }

    /** Text that an input method is still working on. An empty one ends it. */
    public void compose(String text) {
        ask("compose", text, -1, -1);
    }

    /** The content of the clipboard, after the event {@code paste}. */
    public void paste(String text) {
        ask("paste", text);
    }

    /** The files that the user has chosen, after the event {@code choosefiles}. */
    public void chooseFiles(List<File> files) {
        Object[] request = new Object[files.size() + 1];
        request[0] = "chooseFiles";
        for (int i = 0; i < files.size(); i++) {
            File f = files.get(i);
            request[i + 1] = Arrays.asList(f.name, f.type, f.data, f.modified);
        }
        ask(request);
    }

    public void focus(boolean on) {
        ask("focus", on);
    }

    /** What the page has told since the last time. */
    public List<Event> events() {
        List<Event> out = new ArrayList<>();
        for (Object e : (List<?>) ask("events")) {
            List<?> pair = (List<?>) e;
            out.add(new Event((String) pair.get(0), pair.get(1)));
        }
        return out;
    }

    // ---- scripts ----

    /** Runs a script and returns the value of its last expression. */
    public Object eval(String source) throws ScriptException {
        return eval(source, 0);
    }

    /**
     * The same, but if the value is a promise, the page goes on until that has an outcome or time
     * is up. Not for a thread that also has to draw.
     */
    public Object eval(String source, double milliseconds) throws ScriptException {
        List<?> r = (List<?>) ask("eval", source, milliseconds);
        if (!(Boolean) r.get(0)) throw new ScriptException((String) r.get(1));
        return r.get(1);
    }

    /** Gives this page and later ones a function {@code host.name(…)}. */
    public void bind(String name, Function function) {
        functions.add(function);
        ask("bind", functions.size() - 1, name, false);
    }

    /** Gives this page and later ones a function {@code host.name(…)} that returns a promise. */
    public void bindAsync(String name, AsyncFunction function) {
        functions.add(function);
        ask("bind", functions.size() - 1, name, true);
    }

    /** Sends an event {@code message} to {@code host}. */
    public void postMessage(Object value) {
        ask("post", value);
    }

    /** Ends a script that runs for too long. Can be called on any thread. */
    public void interrupt() {
        synchronized (lock) {
            if (handle != 0) interrupt(handle);
        }
    }

    /** Frees memory that is not needed any more. */
    public void collectGarbage() {
        ask("collectGarbage");
    }

    // ---- called by the engine ----

    @SuppressWarnings("unused")
    private void onWake() {
        if (wake != null) wake.run();
    }

    @SuppressWarnings({"unused", "unchecked"})
    private boolean onLoad(byte[] request, long handle) {
        if (loader == null) return false;
        List<?> r = (List<?>) Codec.read(request);
        Reply reply = new Reply(handle);
        boolean isTaken = false;
        try {
            Map<String, Object> headers = (Map<String, Object>) r.get(2);
            isTaken =
                loader.load(new Request((String) r.get(0), (String) r.get(1), headers, (byte[]) r.get(3)), reply);
        } finally {
            if (!isTaken) reply.forget();
        }
        return isTaken;
    }

    @SuppressWarnings("unused")
    private byte[] onCall(int function, byte[] arguments, long handle) {
        Object f = functions.get(function);
        Object[] args = ((List<?>) Codec.read(arguments)).toArray();
        if (f instanceof AsyncFunction) {
            Answer answer = new Answer(handle);
            try {
                ((AsyncFunction) f).call(args, answer);
            } catch (Exception e) {
                answer.fail(why(e));
            }
            return null;
        }
        try {
            return Codec.write(Arrays.asList(true, ((Function) f).call(args)));
        } catch (Exception e) {
            return Codec.write(Arrays.asList(false, why(e)));
        }
    }

    private static String why(Exception e) {
        return e.getMessage() == null ? e.toString() : e.getMessage();
    }

    private static native long create(Engine engine, byte[] config);

    private static native void destroy(long handle);

    private static native byte[] command(long handle, byte[] request);

    private static native boolean paint(
        long handle, ByteBuffer buffer, int stride, int left, int top, int right, int bottom);

    private static native void interrupt(long handle);

    static native boolean reply(long handle, int what, byte[] data);

    static native void answer(long handle, boolean ok, byte[] value);
}
