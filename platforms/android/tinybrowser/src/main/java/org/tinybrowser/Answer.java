package org.tinybrowser;

/** The result of an {@link AsyncFunction}. Can be used on any thread; only the first call counts. */
public final class Answer {
    private long handle;

    Answer(long handle) {
        this.handle = handle;
    }

    private void end(boolean ok, Object value) {
        byte[] data = Codec.write(value);
        long h;
        synchronized (this) {
            h = handle;
            handle = 0;
        }
        if (h != 0) Engine.answer(h, ok, data);
    }

    /** Fulfils the promise of the script. */
    public void give(Object value) {
        end(true, value);
    }

    /** Rejects the promise of the script. */
    public void fail(String why) {
        end(false, why == null ? "" : why);
    }
}
