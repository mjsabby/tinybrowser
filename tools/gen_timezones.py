#!/usr/bin/env python3
"""Writes crates/js/src/builtins/zones.bin: the time zones for systems that do not have them.

usage: gen_timezones.py TZDATA CLDR

TZDATA is the folder `tzdata` of the package of that name on PyPI, CLDR that of the npm package
`cldr-core`, which knows what Windows calls the zones.

The file has all numbers with the lowest byte first (`v` is a number of 7 bits per byte):
    u16 zones, and for each of them
        u16 length of the rest
        u8 types, each: i32 seconds east of UTC, u8 length, abbreviation
        u8 length, rule for the time after the last transition
        v transitions, each: v time since the one before (hours * 2 or seconds * 2 + 1), u8 type
    u16 names, each: u8 length, name, u16 zone (+ 0x8000 if it is another name for a zone)
    u16 names on Windows, each: u8 length, name, u16 name
"""
import json
import pathlib
import struct
import sys

FIRST = -(1 << 33)


def read(d):
    def header(at):
        assert d[at : at + 4] == b"TZif"
        return struct.unpack(">6I", d[at + 20 : at + 44])

    isut, isstd, leap, times, types, chars = header(0)
    at = 44 + times * 5 + types * 6 + chars + leap * 8 + isstd + isut
    isut, isstd, leap, times, types, chars = header(at)
    at += 44
    when = struct.unpack(f">{times}q", d[at : at + 8 * times])
    at += 8 * times
    which = d[at : at + times]
    at += times
    kinds = [struct.unpack(">iBB", d[at + 6 * i : at + 6 * i + 6]) for i in range(types)]
    at += 6 * types
    text = d[at : at + chars]
    at += chars + leap * 12 + isstd + isut
    tail = d[at + 1 : d.index(b"\n", at + 1)]
    return when, which, tuple((o, text[a : text.index(b"\0", a)]) for o, _, a in kinds), tail


def number(n):
    out = bytearray()
    while n > 127:
        out.append(n & 127 | 128)
        n >>= 7
    out.append(n)
    return bytes(out)


def short(b):
    assert len(b) < 256
    return bytes([len(b)]) + b


def write(zone):
    when, which, types, tail = zone
    out = bytes([len(types)]) + b"".join(struct.pack("<i", o) + short(a) for o, a in types)
    out += short(tail) + number(len(when))
    last = FIRST
    for t, k in zip(when, which):
        d = t - last
        out += number(d // 3600 * 2 if d % 3600 == 0 else d * 2 + 1) + bytes([k])
        last = t
    return struct.pack("<H", len(out)) + out


def main():
    tzdata, cldr = map(pathlib.Path, sys.argv[1:])
    names = sorted(tzdata.joinpath("zones").read_text().split(), key=str.lower)
    lines = tzdata.joinpath("zoneinfo/tzdata.zi").read_text().splitlines()
    print(lines[0])
    main_names = {l.split()[1] for l in lines if l.startswith("Z ")}
    zones, index = [], []
    for n in names:
        z = read(tzdata.joinpath("zoneinfo", n).read_bytes())
        if z not in zones:
            zones.append(z)
        index.append(zones.index(z) | (0 if n in main_names else 0x8000))
    out = struct.pack("<H", len(zones)) + b"".join(map(write, zones))
    out += struct.pack("<H", len(names))
    out += b"".join(short(n.encode()) + struct.pack("<H", i) for n, i in zip(names, index))
    data = json.loads(cldr.joinpath("supplemental/windowsZones.json").read_text())
    windows = [m["mapZone"] for m in data["supplemental"]["windowsZones"]["mapTimezones"]]
    windows = [(m["_other"], m["_type"].split()[0]) for m in windows if m["_territory"] == "001"]
    known = [(w, z) for w, z in windows if z in names]
    print("not known:", [w for w in windows if w not in known])
    out += struct.pack("<H", len(known))
    out += b"".join(short(w.encode()) + struct.pack("<H", names.index(z)) for w, z in known)
    to = pathlib.Path(__file__).parent.parent / "crates/js/src/builtins/zones.bin"
    to.write_bytes(out)
    print(f"{len(zones)} zones, {len(names)} names, {len(known)} names on Windows, {len(out)} bytes")


main()
