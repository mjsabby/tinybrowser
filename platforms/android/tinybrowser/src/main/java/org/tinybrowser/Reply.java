package org.tinybrowser;

import java.util.Arrays;
import java.util.Collections;
import java.util.Map;

/** The way back from a {@link Loader}. Can be used on any thread. */
public final class Reply {
    private long handle;
    private boolean hasHead;

    Reply(long handle) {
        this.handle = handle;
    }

    /** The loader has not taken the request. */
    synchronized void forget() {
        handle = 0;
    }

    /**
     * What comes before the data.
     *
     * @param url where it was found in the end, or null if that is where it was looked for
     */
    public synchronized void head(int status, Map<String, String> headers, String url) {
        if (handle == 0 || hasHead) return;
        hasHead = true;
        Object h = headers == null ? Collections.emptyMap() : headers;
        Engine.reply(handle, 0, Codec.write(Arrays.asList(status, h, url)));
    }

    /** Some of the data. Returns false if nobody needs any more of it. */
    public synchronized boolean data(byte[] bytes, int length) {
        if (handle == 0) return false;
        if (!hasHead) head(200, null, null);
        return Engine.reply(handle, 1, length == bytes.length ? bytes : Arrays.copyOf(bytes, length));
    }

    /** That was all. */
    public synchronized void end() {
        if (handle == 0) return;
        if (!hasHead) head(200, null, null);
        long h = handle;
        handle = 0;
        Engine.reply(h, 2, null);
    }

    /** It could not be loaded. */
    public synchronized void fail(String why) {
        if (handle == 0) return;
        long h = handle;
        handle = 0;
        Engine.reply(h, 3, String.valueOf(why).getBytes(java.nio.charset.StandardCharsets.UTF_8));
    }

    /** A complete answer. */
    public void content(String type, byte[] bytes) {
        head(200, Collections.singletonMap("content-type", type), null);
        data(bytes, bytes.length);
        end();
    }
}
