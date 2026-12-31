package org.tinybrowser;

/** Gets pages, scripts, images and data for an engine. */
public interface Loader {
    /**
     * Called on the thread of the engine, which cannot be used meanwhile. Returns whether it
     * takes care of the request. If it does, it has to use the reply, now or later and from any
     * thread, and to end it. The engine itself loads {@code data:}, {@code blob:} and
     * {@code http:} addresses, but not {@code https:}.
     */
    boolean load(Request request, Reply reply);
}
