#import "TBInternal.h"

typedef struct {
    UIKeyboardHIDUsage usage;
    const char *name;
    const char *code; // NULL if it is like the name
} Named;

static const Named kNamed[] = {
    {UIKeyboardHIDUsageKeyboardReturnOrEnter, "Enter", NULL},
    {UIKeyboardHIDUsageKeyboardEscape, "Escape", NULL},
    {UIKeyboardHIDUsageKeyboardDeleteOrBackspace, "Backspace", NULL},
    {UIKeyboardHIDUsageKeyboardTab, "Tab", NULL},
    {UIKeyboardHIDUsageKeyboardCapsLock, "CapsLock", NULL},
    {UIKeyboardHIDUsageKeyboardInsert, "Insert", NULL},
    {UIKeyboardHIDUsageKeyboardHome, "Home", NULL},
    {UIKeyboardHIDUsageKeyboardPageUp, "PageUp", NULL},
    {UIKeyboardHIDUsageKeyboardDeleteForward, "Delete", NULL},
    {UIKeyboardHIDUsageKeyboardEnd, "End", NULL},
    {UIKeyboardHIDUsageKeyboardPageDown, "PageDown", NULL},
    {UIKeyboardHIDUsageKeyboardRightArrow, "ArrowRight", NULL},
    {UIKeyboardHIDUsageKeyboardLeftArrow, "ArrowLeft", NULL},
    {UIKeyboardHIDUsageKeyboardDownArrow, "ArrowDown", NULL},
    {UIKeyboardHIDUsageKeyboardUpArrow, "ArrowUp", NULL},
    {UIKeyboardHIDUsageKeypadEnter, "Enter", "NumpadEnter"},
    {UIKeyboardHIDUsageKeyboardLeftControl, "Control", "ControlLeft"},
    {UIKeyboardHIDUsageKeyboardLeftShift, "Shift", "ShiftLeft"},
    {UIKeyboardHIDUsageKeyboardLeftAlt, "Alt", "AltLeft"},
    {UIKeyboardHIDUsageKeyboardLeftGUI, "Meta", "MetaLeft"},
    {UIKeyboardHIDUsageKeyboardRightControl, "Control", "ControlRight"},
    {UIKeyboardHIDUsageKeyboardRightShift, "Shift", "ShiftRight"},
    {UIKeyboardHIDUsageKeyboardRightAlt, "Alt", "AltRight"},
    {UIKeyboardHIDUsageKeyboardRightGUI, "Meta", "MetaRight"},
};

/// The codes of the keys that make text.
static const Named kCodes[] = {
    {UIKeyboardHIDUsageKeyboardSpacebar, NULL, "Space"},
    {UIKeyboardHIDUsageKeyboardHyphen, NULL, "Minus"},
    {UIKeyboardHIDUsageKeyboardEqualSign, NULL, "Equal"},
    {UIKeyboardHIDUsageKeyboardOpenBracket, NULL, "BracketLeft"},
    {UIKeyboardHIDUsageKeyboardCloseBracket, NULL, "BracketRight"},
    {UIKeyboardHIDUsageKeyboardBackslash, NULL, "Backslash"},
    {UIKeyboardHIDUsageKeyboardNonUSPound, NULL, "Backslash"},
    {UIKeyboardHIDUsageKeyboardSemicolon, NULL, "Semicolon"},
    {UIKeyboardHIDUsageKeyboardQuote, NULL, "Quote"},
    {UIKeyboardHIDUsageKeyboardGraveAccentAndTilde, NULL, "Backquote"},
    {UIKeyboardHIDUsageKeyboardComma, NULL, "Comma"},
    {UIKeyboardHIDUsageKeyboardPeriod, NULL, "Period"},
    {UIKeyboardHIDUsageKeyboardSlash, NULL, "Slash"},
    {UIKeyboardHIDUsageKeyboardNonUSBackslash, NULL, "IntlBackslash"},
    {UIKeyboardHIDUsageKeypadSlash, NULL, "NumpadDivide"},
    {UIKeyboardHIDUsageKeypadAsterisk, NULL, "NumpadMultiply"},
    {UIKeyboardHIDUsageKeypadHyphen, NULL, "NumpadSubtract"},
    {UIKeyboardHIDUsageKeypadPlus, NULL, "NumpadAdd"},
    {UIKeyboardHIDUsageKeypadPeriod, NULL, "NumpadDecimal"},
    {UIKeyboardHIDUsageKeyboard0, NULL, "Digit0"},
    {UIKeyboardHIDUsageKeypad0, NULL, "Numpad0"},
};

static const Named *find(const Named *all, size_t count, UIKeyboardHIDUsage usage) {
    for (size_t i = 0; i < count; i++) {
        if (all[i].usage == usage) return &all[i];
    }
    return NULL;
}

NSString *TBKeyName(UIKey *key) {
    UIKeyboardHIDUsage usage = key.keyCode;
    const Named *named = find(kNamed, sizeof kNamed / sizeof *kNamed, usage);
    if (named) return @(named->name);
    if (usage >= UIKeyboardHIDUsageKeyboardF1 && usage <= UIKeyboardHIDUsageKeyboardF12) {
        return [NSString stringWithFormat:@"F%d", (int)(usage - UIKeyboardHIDUsageKeyboardF1) + 1];
    }
    // With the command key, the text is one for the system rather than for a field.
    UIKeyModifierFlags commands = UIKeyModifierCommand | UIKeyModifierControl;
    NSString *text = key.modifierFlags & commands ? key.charactersIgnoringModifiers : key.characters;
    // Names of other keys such as "UIKeyInputF13" are no text.
    BOOL isText = text.length > 0 && text.length <= 4 && [text characterAtIndex:0] >= ' ';
    return isText ? text : nil;
}

NSString *TBKeyCode(UIKey *key) {
    UIKeyboardHIDUsage usage = key.keyCode;
    const Named *named = find(kNamed, sizeof kNamed / sizeof *kNamed, usage);
    if (named) return @(named->code ?: named->name);
    named = find(kCodes, sizeof kCodes / sizeof *kCodes, usage);
    if (named) return @(named->code);
    if (usage >= UIKeyboardHIDUsageKeyboardA && usage <= UIKeyboardHIDUsageKeyboardZ) {
        return [NSString stringWithFormat:@"Key%c", (char)('A' + (usage - UIKeyboardHIDUsageKeyboardA))];
    }
    if (usage >= UIKeyboardHIDUsageKeyboard1 && usage <= UIKeyboardHIDUsageKeyboard9) {
        return [NSString stringWithFormat:@"Digit%d", (int)(usage - UIKeyboardHIDUsageKeyboard1) + 1];
    }
    if (usage >= UIKeyboardHIDUsageKeypad1 && usage <= UIKeyboardHIDUsageKeypad9) {
        return [NSString stringWithFormat:@"Numpad%d", (int)(usage - UIKeyboardHIDUsageKeypad1) + 1];
    }
    if (usage >= UIKeyboardHIDUsageKeyboardF1 && usage <= UIKeyboardHIDUsageKeyboardF12) {
        return [NSString stringWithFormat:@"F%d", (int)(usage - UIKeyboardHIDUsageKeyboardF1) + 1];
    }
    return @"";
}
