# Architecture

## From a page to a picture

```
 bytes ──tb-net──▶ text ──tb-dom──▶ document ──tb-css──▶ styles ──tb-layout──▶ boxes
                                       ▲                                         │
                                       │ changes                              tb-paint
 scripts ──────────tb-js───────────────┘                                         ▼
                                                 pixels ◀──────tb-gfx──────── drawing list
```

`View` (crate `tinybrowser`) owns all of this for one page and does nothing on its own. `run()` does what is
due (data that has arrived, timers, scripts, animations) and says when to call it again. `frame()` updates
styles, layout and the drawing list and returns the rectangles that look different. `paint()` draws one of
them into the application's buffer.

- **Only what has changed is done again.** Changes to the document mark elements. Styles are computed again for
  those and for what depends on them, layout keeps the results for boxes whose surroundings are the same, and
  the new drawing list is compared with the old one to find the rectangles.
- **Drawing** is split into strips for several threads (`Config::threads`). Everything else happens on the
  thread of the view.
- **Lengths** in layout are whole multiples of 1/64 pixel, as in Chromium, so that places agree.

## JavaScript (`tb-js`)

- A value is 8 bytes: a number, or a NaN whose bits say what else it is. Objects, texts and so on are numbers
  of slots in tables of the heap instead of pointers. That is why the garbage collector needs no unsafe
  code: a mistake could at worst give the wrong object, never invalid memory.
- The compiler makes bytecode for a machine with registers. Objects with the same properties share a *shape*,
  and instructions remember the shape and place of what they have found (inline caches).
- The collector marks and sweeps, and only at certain points between instructions. Native functions hold it
  off while they run, or protect the values that they need.
- `for…of`, spread and similar step through arrays, maps and generators directly, as long as nobody has
  replaced the methods that are responsible.
- Scripts cannot exhaust the machine: `memory_limit` bounds the heap, the depth of calls is limited, and
  `interrupt_handle()` stops a script from another thread.

## Unsafe code

`Cargo.toml` forbids `unsafe_code` for the workspace. The exceptions are listed in
[`tools/unsafe-allowlist.txt`](../tools/unsafe-allowlist.txt):

| Where | Why |
|---|---|
| `crates/ffi/src` | C hands over pointers |
| `crates/jni/src/lib.rs`, `java.rs` | functions of the Java virtual machine |
| `crates/win32/src` | functions of Windows |

`cargo test -p tb-shell --test unsafe_policy` checks that there is no `unsafe` elsewhere and no dependency from
outside of the workspace. For X11, the engine speaks the protocol over a socket, which needs neither.

Panics are bugs, but they do not cross the borders: the C and Java interfaces catch them.

## Network

A `Loader` gets a request and answers piece by piece from any thread. The built-in `Network` knows `data:`,
`file:` (if allowed) and `http:`. Encryption is left to the system: WinHTTP on Windows, `HttpURLConnection` on
Android, `NSURLSession` on iOS, and the program `curl` on Linux and macOS. An application can replace all of it.

## Tests

| | |
|---|---|
| `crates/js/tests/cases` | scripts whose output Node has recorded (`record.sh`) |
| `crates/js/examples/test262.rs` | runs a checkout of [test262](https://github.com/tc39/test262) |
| `crates/css/tests`, `layout/tests`, `paint/tests` | computed styles, places and pictures of pages, recorded with Chromium |
| `crates/engine/tests/input` | what pages notice when a user does something, recorded with Chromium (`record.js`) |
| `crates/engine/tests/big.rs` | pages with thousands of the same thing, whose time must not grow with the square |
| `crates/paint/tests/repaint.rs`, `layout/tests/update.rs` | partial updates have to give the same as doing everything again |
| `crates/image/tests`, `text/examples`, `unicode/examples` | against pictures of Pillow, HarfBuzz, and the files of the Unicode consortium |
| `crates/ffi/tests`, `jni/tests`, `win32/tests`, `x11/tests` | from C, from Java, in real windows |

Known differences stand in `.diff` files and in `computed-differences.txt`. A test fails if one appears, and also
if one goes away without being removed from the file.

Profiles: `--profile fast` is nearly as quick as `release` and builds in a fraction of the time.
