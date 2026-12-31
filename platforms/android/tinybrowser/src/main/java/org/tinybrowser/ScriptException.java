package org.tinybrowser;

/** What a script has thrown. */
public class ScriptException extends Exception {
    public ScriptException(String message) {
        super(message);
    }
}
