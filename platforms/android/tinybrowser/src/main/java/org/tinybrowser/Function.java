package org.tinybrowser;

/** A function for scripts, see {@link Engine#bind}. */
public interface Function {
    /**
     * Called on the thread of the engine, which cannot be used meanwhile. What this throws
     * becomes an error in the script.
     */
    Object call(Object[] arguments) throws Exception;
}
