#!/usr/bin/env python3
"""Writes crates/x11/src/keysyms.rs: the characters of keys with old names, from X11's keysymdef.h.

usage: gen_keysyms.py /usr/include/X11/keysymdef.h
"""
import pathlib
import re
import sys

found = {}
for l in pathlib.Path(sys.argv[1]).read_text().splitlines():
    m = re.match(r"#define XK_\w+\s+0x([0-9a-f]+)\s*/\*[ (]*U\+([0-9A-F]{4,6})", l)
    if m:
        sym, char = int(m[1], 16), int(m[2], 16)
        # The others are characters by their numbers.
        if 0x100 <= sym < 0xFE00:
            found.setdefault(sym, char)
out = "//! Written by `tools/gen_keysyms.py`.\n\n/// Numbers of keys and their characters.\n#[rustfmt::skip]\npub const KEYSYMS: &[(u16, u16)] = &[\n"
items = [f"(0x{s:x}, 0x{c:x})," for s, c in sorted(found.items())]
for i in range(0, len(items), 6):
    out += "    " + " ".join(items[i : i + 6]) + "\n"
to = pathlib.Path(__file__).parent.parent / "crates/x11/src/keysyms.rs"
to.write_text(out + "];\n")
print(len(found), "keys")
