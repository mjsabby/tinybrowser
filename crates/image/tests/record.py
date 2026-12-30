"""Writes down what Pillow makes of the images in tests/data, for tests/decode.rs.

An interlaced PNG cannot be made with Pillow, so one is put together here."""
import glob, os, struct, zlib
import numpy as np
from PIL import Image, ImageOps

here = os.path.dirname(os.path.abspath(__file__))
source = Image.open(f"{here}/data/rgba_33x47.png")
a = np.asarray(source)
h, w, _ = a.shape
raw = b""
for x0, y0, dx, dy in [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]:
    for row in a[y0::dy, x0::dx]:
        raw += b"\0" + row.tobytes()
chunk = lambda k, b: struct.pack(">I", len(b)) + k + b + struct.pack(">I", zlib.crc32(k + b))
head = struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 1)
with open(f"{here}/data/interlaced.png", "wb") as f:
    f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))

lines = []
for path in sorted(glob.glob(f"{here}/data/*.*")):
    if path.endswith(".txt"):
        continue
    im = Image.open(path)
    for i in range(getattr(im, "n_frames", 1)):
        im.seek(i)
        g = ImageOps.exif_transpose(im) if path.endswith(".jpg") else im.copy()
        if g.mode == "I;16":
            v = np.round(np.asarray(g) / 257).astype("uint8")
            p = np.stack([v, v, v, np.full_like(v, 255)], -1)
        else:
            p = np.array(g.convert("RGBA"))
        # The colour of transparent pixels does not matter.
        p[p[..., 3] == 0] = 0
        lines.append(f"{os.path.basename(path)} {i} {p.shape[1]} {p.shape[0]} {zlib.crc32(p.tobytes()):08x}")
with open(f"{here}/data/expected.txt", "w") as f:
    f.write("\n".join(lines) + "\n")
