package org.tinybrowser;

/** A function for scripts whose result takes a while, see {@link Engine#bindAsync}. */
public interface AsyncFunction {
    /**
     * Called on the thread of the engine, which cannot be used meanwhile. The answer can be given
     * later and from any thread.
     */
    void call(Object[] arguments, Answer answer) throws Exception;
}
