# tinybrowser

A web browser engine to embed in your own applications on Windows, Linux, Android and iPhone. It is
made for pages that you write yourself, above all for showing and analysing data. HTML, CSS, layout,
drawing, fonts, pictures and JavaScript are all implemented here, in Rust, without any dependency.

![The example dashboard, drawn by tinybrowser](docs/dashboard.png)

- **Only current features.** Valid HTML, modern CSS (flexbox, grid, container queries, nesting, layers,
  animations), modules and strict JavaScript. No quirks mode, no floats, no `with`.
  [docs/SUPPORTED.md](docs/SUPPORTED.md) has the details, including what is missing.
- **Embeddable.** The engine draws into memory that you give it and never opens a window or starts a loop
  of its own. There are ready-made controls for Win32, X11, Android and iOS, a C interface, and a Rust one.
  See [docs/EMBEDDING.md](docs/EMBEDDING.md).
- **Your data, quickly.** Columns of numbers go to scripts as typed arrays:
  `view.bind("prices", |_| Ok(Value::Floats(prices())))` makes `host.prices()` a `Float64Array`.
- **Unsafe code only at the edges.** `unsafe` is forbidden for the whole workspace. Three crates are exempt,
  as they talk to other languages or systems: the C interface, the Java interface and Win32. A test checks it.
- **Small.** One library of about 8.5 MB; 14 MB of memory for a simple page and about 40 MB for the page above.

It runs unmodified releases of D3, Chart.js, uPlot, Observable Plot, ECharts, Vega-Lite, Arquero, Danfo.js,
math.js and others.

## Try it

Rust 1.88 or later is all that is needed.

```sh
cargo build --release -p tb-shell
target/release/tb examples/dashboard/index.html                             # in a window
target/release/tb --screenshot dashboard.png examples/dashboard/index.html  # as a picture
target/release/tb --eval "document.title" examples/dashboard/index.html     # what a script finds out
```

## Use it

```rust
use std::time::Duration;
use tinybrowser::{Config, Value, View};

let mut view = View::new(Config { width: 800, height: 600, ..Config::default() });
view.bind("prices", |_| Ok(Value::Floats(vec![9.5, 12.0, 11.25])));
view.load_html("<!DOCTYPE html><title>Prices</title><p id=out></p><script>out.textContent = Math.max(...host.prices())</script>", "about:blank");
view.settle(Duration::from_secs(5));
let (width, height, pixels) = view.picture(); // RGBA
```

Complete programs: [a window in Rust](crates/shell/examples/window.rs), [C](examples/embed.c),
[Android](platforms/android/sample). All show the page [examples/dashboard](examples/dashboard/index.html) or
one of their own with data of the application.

## How it is put together

| Crate | |
|---|---|
| `tb-js` | JavaScript: parser, bytecode compiler, interpreter, garbage collector, built-in objects |
| `tb-dom`, `tb-css` | HTML parser and document; style sheets, cascade, animations |
| `tb-text`, `tb-unicode` | Fonts (TrueType, CFF, WOFF, WOFF2, variable, colour), shaping, bidirectional text, line breaks |
| `tb-layout`, `tb-paint`, `tb-gfx` | Layout; turning boxes into drawing; drawing paths, gradients, filters and pictures |
| `tb-image`, `tb-net` | PNG, JPEG, GIF, WebP, deflate, Brotli; addresses and HTTP |
| `tinybrowser` | All of it together: the `View` |
| `tb-ffi`, `tb-jni` | For C and for Java |
| `tb-win32`, `tb-x11` | Windows on the desktop |
| `tb-shell` | The program `tb` |

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) explains how these work.

## How well it works

All numbers are from this repository's tools on Linux with 4 cores.

- **test262**, the test suite for JavaScript: 97.3 % of the language tests and 93 % of the tests of built-in
  objects that apply (strict mode, no features that are left out on purpose).
- **Against Chromium**: tests compare layout, computed styles, painting and what happens on input with
  recordings of Chromium. Remaining differences are written down in files next to the tests.
- **Speed**: a new view takes about 3 ms, the dashboard above about 90 ms from nothing to a finished picture
  (it generates and sums up 40,000 orders), and a repaint 1 ms.
- **Scripts are interpreted, there is no JIT compiler.** This keeps the engine safe and lets it run where
  compiling at run time is not allowed, as on iPhones. It is about as fast as V8 without its compilers. Loops
  over numbers are 20 to 70 times slower than with them, so leave big calculations to your application.

  <details><summary>Milliseconds for typical work with data (median of 3)</summary>

  | | tinybrowser | V8 without JIT | V8 |
  |---|--:|--:|--:|
  | Make 200,000 objects | 51 | 60 | 16 |
  | `JSON.parse` of 10 MB | 38 | 53 | 41 |
  | `JSON.stringify` of 200,000 rows | 90 | 53 | 55 |
  | Build a CSV text | 65 | 108 | 67 |
  | Take a CSV text apart | 67 | 119 | 64 |
  | `filter`, `map`, `reduce` | 21 | 11 | 6 |
  | Group with a `Map` | 17 | 17 | 4 |
  | Sort objects by a number | 11 | 157 | 78 |
  | Sort texts | 63 | 46 | 47 |
  | Sort a `Float64Array` | 11 | 13 | 13 |
  | Sum up a `Float64Array` in a loop | 7 | 5 | 0.1 |
  | Linear regression | 8 | 12 | 0.2 |
  | Multiply matrices of 120×120 | 51 | 62 | 2 |

  </details>

## Tests

```sh
cargo test --workspace --profile fast   # everything that runs on this system
tools/test_windows.sh                   # the Windows version with Wine
```

GitHub Actions ([check.yml](.github/workflows/check.yml)) builds and tests on Linux and Windows, builds the
Android library and tests its Java side on a computer, and runs the iOS view in the simulator. Nothing has been
tried on real phones yet.
