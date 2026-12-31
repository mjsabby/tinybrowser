# Embedding

- [The idea](#the-idea) · [Data](#data) · [Events](#events) · [Loading](#loading)
- [Rust](#rust) · [C and C++](#c-and-c) · [Windows](#windows) · [Linux](#linux) · [Android](#android) ·
  [iPhone and iPad](#iphone-and-ipad)
- [Security](#security)

## The idea

A *view* is one page in a rectangle. Your application

1. tells it what the user does (`pointer`, `wheel`, `key`, `text`),
2. calls `run()`, which does everything that is due and says what to wait for,
3. when the screen is ready for a new picture, calls `frame()` for the areas that have changed and `paint()`
   to draw them into a buffer of yours,
4. takes the events, such as a new title or a message of the page.

| `run()` returns | What to do |
|---|---|
| `Frame` | Something has changed: call `frame()` and `paint()` at the next refresh of the screen |
| `Until` | Call `run()` again after that time |
| `Idle` | Wait for the user, or for the `wake` function that you have set, which is called on any thread |

The controls for Windows, Linux, Android and iOS do all of this for you. You only need the steps when you
draw pages in a place of your own, such as a game or another toolkit.

A view belongs to the thread that has made it. Only answers, replies and the handle to interrupt scripts can
be used on any thread.

## Data

Functions of the application become functions of the object `host` on the page:

| The application | The page |
|---|---|
| `bind("name", f)` | `host.name(…)` returns the result, or throws |
| `bind_async("name", f)` | `host.name(…)` returns a promise; the answer can come later, from any thread |
| `post_message(value)` | `host.addEventListener('message', (e) => e.data)` |
| event `message` | `host.postMessage(value)` |
| `eval(script)` | the value of the last statement |

Functions stay available for every page that the view shows, so bind them before loading.

| Script | Rust | C | Java | Objective-C, Swift |
|---|---|---|---|---|
| `null`, `undefined` | `Null` | `TB_NULL` | `null` | `NSNull` |
| boolean | `Bool` | `TB_BOOL` | `Boolean` | `NSNumber` |
| number | `Number` | `TB_NUMBER` | `Double` | `NSNumber` |
| string | `Text` | `TB_TEXT` | `String` | `NSString` |
| `Uint8Array`, `ArrayBuffer` | `Bytes` | `TB_BYTES` | `byte[]` | `NSData` |
| `Float64Array` | `Floats` | `TB_DOUBLES` | `double[]` | `TBNumbers` |
| `Float32Array` | `Singles` | `TB_FLOATS` | `float[]` | `TBNumbers` |
| `Int32Array` | `Ints` | `TB_INTS` | `int[]` | `TBNumbers` |
| array | `List` | `TB_LIST` | `List` | `NSArray` |
| object | `Map` | `TB_MAP` | `Map` | `NSDictionary` |

Hand over tables as one array of numbers for each column rather than as one object for each row: it takes a
copy of memory instead of making millions of objects, and scripts go through the numbers faster.

## Events

The names are those for Android and iOS and in `tb_event.name`; Rust has the enum `Event`, and C also has
`TB_EVENT_…`. The controls do what is usual, such as changing the pointer or asking for files, unless your
handler has taken care of it. Handlers say so by returning `true` on Android and iOS, `false` in C, and `None` in
Rust, where they return the events that are left to the window.

| Name | Value | |
|---|---|---|
| `title` | text | The page has a new title |
| `themecolor` | text | The page wants this colour around it (`<meta name="theme-color">`) |
| `cursor` | text | The pointer, by its name in CSS |
| `console` | `{ level, text }` | From `console`, exceptions, and warnings about HTML and CSS that is not supported. The level is `debug`, `log`, `info`, `warn` or `error` |
| `message` | any | `host.postMessage(value)` |
| `navigate` | `{ url, newWindow }` | A link that the view does not follow itself: one for a new window, or any if `follow_links` is off |
| `started` | text | Another page is shown now; its address |
| `loaded` | | All of it has been loaded |
| `failed` | `{ url, why }` | The page could not be loaded |
| `address` | text | The address has changed without loading anything |
| `copy` | text | For the clipboard |
| `paste` | | The page wants the clipboard: answer with `paste()` |
| `download` | `{ name, type, bytes }` | A file for the user |
| `choosefiles` | `{ multiple, accept }` | Answer with `choose_files()` |
| `textinput` | `{ caret: [x, y, width, height], type, multiline }` or null | Text can be entered: show the keyboard; or no longer |
| `fullscreen` | boolean | The page wants the whole screen, or no longer |
| `alert` | text | `alert()`, which does not wait. `confirm()` and `prompt()` also send it and return `false` and `null`; use `<dialog>` instead |
| `print` | | `window.print()` |
| `close` | | `window.close()` |

## Loading

The view loads `http:` and `data:` addresses, and `file:` where that is allowed (`Network::with_files()`,
`config.read_files`, `readFiles`). `https:` is left to the system, or
to the program `curl` on Linux and macOS. You can answer requests yourself, for instance with files that are
part of your program:

```rust
use std::sync::Arc;
use tinybrowser::{Config, Content, Network, View};

let mut network = Network::default();
network.provider = Some(Arc::new(|url| match url.path() {
    "/app.css" => Some(Content::new("text/css", *b"p { color: teal }")),
    _ => None, // left to the network
}));
let mut view = View::new(Config { loader: Arc::new(network), ..Config::default() });
view.load_html("<!DOCTYPE html><title>T</title><link rel=stylesheet href=/app.css><p>Hello", "http://app.local/");
```

C has `config.load`, Android `Engine.Config.loader`, and iOS `TBConfiguration.loader`.

## Rust

Add `tinybrowser` from this repository and, for a window, `tb-x11` or `tb-win32`, which have the same interface.
[`crates/shell/examples/window.rs`](../crates/shell/examples/window.rs) is a complete program.

Without a window, for pictures in reports or for tests:

```rust
use std::time::Duration;
use tinybrowser::{Config, View};

let mut view = View::new(Config { width: 640, height: 400, scale: 2.0, ..Config::default() });
view.load_html("<!DOCTYPE html><title>T</title><h1>Report</h1>", "about:blank");
view.settle(Duration::from_secs(10)); // until nothing changes any more
let (width, height, rgba) = view.picture();
assert_eq!(rgba.len() as u32, width * height);
```

Your own loop looks like this:

```rust,no_run
use std::sync::Arc;
use tinybrowser::{Config, Network, View, Wait};

let mut view = View::new(Config { loader: Arc::new(Network::with_files()), ..Config::default() });
view.load_url("file:///home/me/report.html");
let (width, height) = view.size();
let mut pixels = vec![0u32; (width * height) as usize];
loop {
    match view.run() {
        Wait::Frame => {
            for area in view.frame() {
                view.paint(&mut pixels, width as usize, area);
                // show this area of `pixels`
            }
        }
        Wait::Until(_time) => { /* wait for events of the user, but not longer than this */ }
        Wait::Idle => { /* wait for events of the user or for `Config::wake` */ }
    }
    for event in view.take_events() {
        println!("{event:?}");
    }
}
```

## C and C++

```sh
cargo build --release -p tb-ffi
```

makes `libtinybrowser.a` and `libtinybrowser.so` (`tinybrowser.lib` and `.dll` on Windows) in `target/release`.
The header [`tinybrowser.h`](../crates/ffi/include/tinybrowser.h) documents everything.
[`examples/embed.c`](../examples/embed.c) is a complete program. Any language that can call C can use the library.

Pixels are 4 bytes, premultiplied with alpha: `TB_BGRA` for Windows, X11, Cairo, GTK, Qt and Direct3D, `TB_RGBA` for
OpenGL, Android and iOS.

## Windows

`tb_window_new(parent, &config, on_event, user)` makes a child window (or a window of its own if there is no parent)
that takes care of drawing, mouse, touch, keyboard, input methods, clipboard, high resolutions and files. It works
with any message loop. `tb_win32::Window` is the same for Rust. `https:` uses WinHTTP with the settings of the user.

Build with the MSVC toolchain. If you use MinGW, its linker has to be newer than 2.41, or lld: the older ones break
thread-local variables of Rust in programs and libraries that Windows loads to another address, which it usually
does. [`tools/test_windows.sh`](../tools/test_windows.sh) shows how to link with lld.

## Linux

`tb_x11::Window` opens a window on X11 and on Wayland with Xwayland. For GTK, Qt or Wayland itself, use the steps
[above](#the-idea) in a widget of yours. Fonts come from the usual folders of the system.

## Android

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
ANDROID_NDK_HOME=… platforms/android/build-native.sh
cd platforms/android && gradle :tinybrowser:assembleRelease
```

The result is an AAR with `org.tinybrowser.BrowserView` for Android 7 (API 24) and later:

```java
BrowserView view = new BrowserView(context);
view.engine().bind("rows", arguments -> new double[] {1, 2, 3});
view.setListener((v, name, value) -> false); // see the events above
view.loadUrl("file:///android_asset/report.html");
```

Call `destroy()` when it is not needed any more. The library asks for the permission `INTERNET`.
[`platforms/android/sample`](../platforms/android/sample) is a complete application.

Missing: a toolbar for selected text, information for screen readers, and nested scrolling with other views.

## iPhone and iPad

On a Mac with Xcode:

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios
platforms/ios/build-native.sh
```

Then add `platforms/ios` as a Swift package to your application, for iOS 15 and later:

```swift
let view = TBView(frame: bounds, configuration: TBConfiguration())
view.bind("rows") { _ in [1, 2, 3] }
view.loadURL("file://" + Bundle.main.path(forResource: "report", ofType: "html")!)
```

Scripts are interpreted, so no special permission is needed. The same things as on Android are missing.

## Security

The engine is made for **pages that you trust**. It is written in safe Rust, so a broken file cannot corrupt memory,
but it has no sandbox and does not separate pages from different origins: requests to other servers are not
restricted (no CORS), and every page gets your `host` functions. Do not use it to browse the web.

- Only bind functions that every page you show may call, and check their arguments.
- Turn off `follow_links` and decide about each `navigate` event if pages contain links to elsewhere.
- Set `memory_limit`, and use the interrupt handle to stop scripts that run too long.
