package org.tinybrowser;

import android.view.KeyCharacterMap;
import android.view.KeyEvent;

/** What pages call keys. */
final class Keys {
    private Keys() {}

    /** A name such as {@code Enter} or the text of the key; null for keys that are not for pages. */
    static String name(int code, KeyEvent e) {
        switch (code) {
            case KeyEvent.KEYCODE_ENTER:
            case KeyEvent.KEYCODE_NUMPAD_ENTER:
            case KeyEvent.KEYCODE_DPAD_CENTER:
                return "Enter";
            case KeyEvent.KEYCODE_DEL:
                return "Backspace";
            case KeyEvent.KEYCODE_FORWARD_DEL:
                return "Delete";
            case KeyEvent.KEYCODE_TAB:
                return "Tab";
            case KeyEvent.KEYCODE_ESCAPE:
                return "Escape";
            case KeyEvent.KEYCODE_DPAD_LEFT:
                return "ArrowLeft";
            case KeyEvent.KEYCODE_DPAD_RIGHT:
                return "ArrowRight";
            case KeyEvent.KEYCODE_DPAD_UP:
                return "ArrowUp";
            case KeyEvent.KEYCODE_DPAD_DOWN:
                return "ArrowDown";
            case KeyEvent.KEYCODE_MOVE_HOME:
                return "Home";
            case KeyEvent.KEYCODE_MOVE_END:
                return "End";
            case KeyEvent.KEYCODE_PAGE_UP:
                return "PageUp";
            case KeyEvent.KEYCODE_PAGE_DOWN:
                return "PageDown";
            case KeyEvent.KEYCODE_INSERT:
                return "Insert";
            case KeyEvent.KEYCODE_SHIFT_LEFT:
            case KeyEvent.KEYCODE_SHIFT_RIGHT:
                return "Shift";
            case KeyEvent.KEYCODE_CTRL_LEFT:
            case KeyEvent.KEYCODE_CTRL_RIGHT:
                return "Control";
            case KeyEvent.KEYCODE_ALT_LEFT:
            case KeyEvent.KEYCODE_ALT_RIGHT:
                return "Alt";
            case KeyEvent.KEYCODE_META_LEFT:
            case KeyEvent.KEYCODE_META_RIGHT:
                return "Meta";
            case KeyEvent.KEYCODE_CAPS_LOCK:
                return "CapsLock";
            case KeyEvent.KEYCODE_BACK:
                return null;
            default:
                break;
        }
        if (code >= KeyEvent.KEYCODE_F1 && code <= KeyEvent.KEYCODE_F12) {
            return "F" + (code - KeyEvent.KEYCODE_F1 + 1);
        }
        // Control and the like would hide the letter.
        int kept = KeyEvent.META_SHIFT_MASK | KeyEvent.META_CAPS_LOCK_ON | KeyEvent.META_NUM_LOCK_ON;
        int meta = e.getMetaState();
        int c = e.getUnicodeChar(meta);
        if (c == 0) c = e.getUnicodeChar(meta & kept);
        if (c == 0) return null;
        if ((c & KeyCharacterMap.COMBINING_ACCENT) != 0) return "Dead";
        return new String(Character.toChars(c));
    }

    static boolean isText(String name) {
        return name.codePointCount(0, name.length()) == 1;
    }

    /** The place of a key on a keyboard. */
    static String code(int code) {
        if (code >= KeyEvent.KEYCODE_A && code <= KeyEvent.KEYCODE_Z) {
            return "Key" + (char) ('A' + code - KeyEvent.KEYCODE_A);
        }
        if (code >= KeyEvent.KEYCODE_0 && code <= KeyEvent.KEYCODE_9) return "Digit" + (code - KeyEvent.KEYCODE_0);
        if (code >= KeyEvent.KEYCODE_F1 && code <= KeyEvent.KEYCODE_F12) {
            return "F" + (code - KeyEvent.KEYCODE_F1 + 1);
        }
        if (code >= KeyEvent.KEYCODE_NUMPAD_0 && code <= KeyEvent.KEYCODE_NUMPAD_9) {
            return "Numpad" + (code - KeyEvent.KEYCODE_NUMPAD_0);
        }
        switch (code) {
            case KeyEvent.KEYCODE_SPACE:
                return "Space";
            case KeyEvent.KEYCODE_ENTER:
                return "Enter";
            case KeyEvent.KEYCODE_NUMPAD_ENTER:
                return "NumpadEnter";
            case KeyEvent.KEYCODE_NUMPAD_ADD:
                return "NumpadAdd";
            case KeyEvent.KEYCODE_NUMPAD_SUBTRACT:
                return "NumpadSubtract";
            case KeyEvent.KEYCODE_NUMPAD_MULTIPLY:
                return "NumpadMultiply";
            case KeyEvent.KEYCODE_NUMPAD_DIVIDE:
                return "NumpadDivide";
            case KeyEvent.KEYCODE_NUMPAD_DOT:
                return "NumpadDecimal";
            case KeyEvent.KEYCODE_DEL:
                return "Backspace";
            case KeyEvent.KEYCODE_FORWARD_DEL:
                return "Delete";
            case KeyEvent.KEYCODE_TAB:
                return "Tab";
            case KeyEvent.KEYCODE_ESCAPE:
                return "Escape";
            case KeyEvent.KEYCODE_DPAD_LEFT:
                return "ArrowLeft";
            case KeyEvent.KEYCODE_DPAD_RIGHT:
                return "ArrowRight";
            case KeyEvent.KEYCODE_DPAD_UP:
                return "ArrowUp";
            case KeyEvent.KEYCODE_DPAD_DOWN:
                return "ArrowDown";
            case KeyEvent.KEYCODE_MOVE_HOME:
                return "Home";
            case KeyEvent.KEYCODE_MOVE_END:
                return "End";
            case KeyEvent.KEYCODE_PAGE_UP:
                return "PageUp";
            case KeyEvent.KEYCODE_PAGE_DOWN:
                return "PageDown";
            case KeyEvent.KEYCODE_INSERT:
                return "Insert";
            case KeyEvent.KEYCODE_SHIFT_LEFT:
                return "ShiftLeft";
            case KeyEvent.KEYCODE_SHIFT_RIGHT:
                return "ShiftRight";
            case KeyEvent.KEYCODE_CTRL_LEFT:
                return "ControlLeft";
            case KeyEvent.KEYCODE_CTRL_RIGHT:
                return "ControlRight";
            case KeyEvent.KEYCODE_ALT_LEFT:
                return "AltLeft";
            case KeyEvent.KEYCODE_ALT_RIGHT:
                return "AltRight";
            case KeyEvent.KEYCODE_META_LEFT:
                return "MetaLeft";
            case KeyEvent.KEYCODE_META_RIGHT:
                return "MetaRight";
            case KeyEvent.KEYCODE_COMMA:
                return "Comma";
            case KeyEvent.KEYCODE_PERIOD:
                return "Period";
            case KeyEvent.KEYCODE_SLASH:
                return "Slash";
            case KeyEvent.KEYCODE_BACKSLASH:
                return "Backslash";
            case KeyEvent.KEYCODE_SEMICOLON:
                return "Semicolon";
            case KeyEvent.KEYCODE_APOSTROPHE:
                return "Quote";
            case KeyEvent.KEYCODE_LEFT_BRACKET:
                return "BracketLeft";
            case KeyEvent.KEYCODE_RIGHT_BRACKET:
                return "BracketRight";
            case KeyEvent.KEYCODE_MINUS:
                return "Minus";
            case KeyEvent.KEYCODE_EQUALS:
                return "Equal";
            case KeyEvent.KEYCODE_GRAVE:
                return "Backquote";
            default:
                return "";
        }
    }
}
