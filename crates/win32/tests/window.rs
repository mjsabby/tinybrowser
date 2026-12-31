//! Opens windows and does what a user would do.
#![cfg(windows)]
#![allow(non_snake_case)]

use std::cell::RefCell;
use std::ffi::c_void;
use std::rc::Rc;
use std::time::{Duration, Instant};
use tb_win32::{Options, Window};
use tinybrowser::{Config, Event};

type Handle = *mut c_void;

#[link(name = "user32")]
unsafe extern "system" {
    fn PostMessageW(window: Handle, message: u32, w: usize, l: isize) -> i32;
    fn SendMessageW(window: Handle, message: u32, w: usize, l: isize) -> isize;
    fn GetWindowTextW(window: Handle, out: *mut u16, count: i32) -> i32;
    fn SetWindowPos(window: Handle, after: Handle, x: i32, y: i32, width: i32, height: i32, flags: u32) -> i32;
    fn CreateWindowExW(
        extended: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Handle,
        menu: Handle,
        instance: Handle,
        data: *mut c_void,
    ) -> Handle;
    fn DestroyWindow(window: Handle) -> i32;
    fn IsWindow(window: Handle) -> i32;
    fn GetDC(window: Handle) -> Handle;
    fn ReleaseDC(window: Handle, dc: Handle) -> i32;
    fn PeekMessageW(m: *mut [u64; 6], window: Handle, first: u32, last: u32, remove: u32) -> i32;
    fn TranslateMessage(m: *const [u64; 6]) -> i32;
    fn DispatchMessageW(m: *const [u64; 6]) -> isize;
}
#[link(name = "gdi32")]
unsafe extern "system" {
    fn GetPixel(dc: Handle, x: i32, y: i32) -> u32;
}

fn page(body: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=en><head><meta charset=utf-8><title>Tést</title>\
         <style>body{{margin:0}} body>*{{position:absolute;left:0}}</style></head><body>{body}</body></html>"
    )
}

fn window(body: &str) -> Window {
    let config = Config { scrollbars: false, ..Config::default() };
    let options = Options { width: 300, height: 200, scale: Some(1.0), config, ..Options::default() };
    let mut w = Window::new(options).expect("a window");
    w.view().load_html(&page(body), "about:blank");
    run(&mut w, 200);
    w
}

fn run(w: &mut Window, ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end && w.is_open() {
        w.step(Duration::from_millis(5), &mut |_, e| Some(e));
    }
}

fn text(w: &Window, script: &str) -> String {
    let v = w.view().eval(script).expect("no error");
    v.as_str().map_or_else(|| v.to_json(), |s| s.to_string())
}

fn pixel(window: isize, x: i32, y: i32) -> u32 {
    // SAFETY: The window exists.
    unsafe {
        let dc = GetDC(window as Handle);
        let p = GetPixel(dc, x, y);
        ReleaseDC(window as Handle, dc);
        p
    }
}

fn post(w: &mut Window, message: u32, a: usize, b: isize) {
    // SAFETY: The window exists.
    unsafe { PostMessageW(w.handle() as Handle, message, a, b) };
    run(w, 10);
}

fn press(w: &mut Window, key: usize, scan: isize) {
    post(w, 0x100, key, 1 | scan << 16);
    post(w, 0x101, key, 1 | scan << 16 | 0xc000_0000);
}

#[test]
fn everything_in_a_window() {
    let mut w = window(
        "<div id=d style='top:0;width:100px;height:50px;background:#f80;cursor:pointer'></div>\
         <input id=i style='top:60px;width:200px;height:30px'><div style='top:1000px'>end</div>\
         <script>var log = [];\
         for (const k of ['mousedown', 'click', 'contextmenu', 'dblclick', 'mouseleave'])\
             d.addEventListener(k, (e) => log.push(k + e.button + '@' + e.clientX + ',' + e.clientY));\
         i.addEventListener('keydown', (e) => log.push(e.key + '/' + e.code + (e.repeat ? '!' : '')));</script>",
    );
    let mut title = [0; 100];
    // SAFETY: There is as much room as it is told.
    let n = unsafe { GetWindowTextW(w.handle() as Handle, title.as_mut_ptr(), 100) };
    assert_eq!(String::from_utf16_lossy(&title[..n as usize]), "Tést");
    assert_eq!(text(&w, "innerWidth + ' ' + innerHeight"), "300 200");
    // The lowest byte is red.
    assert_eq!((pixel(w.handle(), 10, 10), pixel(w.handle(), 150, 10)), (0x0088ff, 0xffffff));

    let at = |x: isize, y: isize| x | y << 16;
    for (message, keys, l) in [
        (0x200, 0, at(20, 30)),
        (0x201, 1, at(20, 30)),
        (0x202, 0, at(20, 30)),
        (0x204, 2, at(25, 30)),
        (0x205, 0, at(25, 30)),
        (0x200, 0, at(250, 30)),
    ] {
        post(&mut w, message, keys, l);
    }
    assert_eq!(
        // The mouse of the computer is somewhere else, which can be told in between.
        text(&w, "log.splice(0).filter((l) => !l.includes('@-1')).join(' ')"),
        "mousedown0@20,30 click0@20,30 mousedown2@25,30 contextmenu2@25,30 mouseleave0@250,30"
    );
    post(&mut w, 0x201, 1, at(50, 75));
    post(&mut w, 0x202, 0, at(50, 75));
    press(&mut w, 0x41, 0x1e);
    press(&mut w, 0x31, 0x02);
    for c in "ä€😀".encode_utf16() {
        post(&mut w, 0x102, c as usize, 0);
    }
    assert_eq!(text(&w, "i.value"), "a1ä€😀");
    press(&mut w, 0x08, 0x0e);
    press(&mut w, 0x25, 0x14b);
    press(&mut w, 0x2e, 0x153);
    assert_eq!(text(&w, "i.value + i.selectionStart"), "a1ä3");
    assert_eq!(
        text(&w, "log.splice(0).join(' ')"),
        "a/KeyA 1/Digit1 Backspace/Backspace ArrowLeft/ArrowLeft Delete/Delete"
    );

    text(&w, "i.select(); document.execCommand('cut')");
    run(&mut w, 50);
    assert_eq!(text(&w, "i.value"), "");
    let control = tinybrowser::Modifiers { control: true, ..Default::default() };
    w.view().key(&tinybrowser::Key::down("v", "KeyV", control));
    run(&mut w, 50);
    assert_eq!(text(&w, "i.value"), "a1ä");

    // One step of the wheel towards the user, in the middle of the window.
    let wheel = (-120i16 as u16 as usize) << 16;
    // SAFETY: The window exists.
    unsafe { SetWindowPos(w.handle() as Handle, std::ptr::null_mut(), 0, 0, 0, 0, 0x1 | 0x4) };
    post(&mut w, 0x20a, wheel, at(100, 100));
    run(&mut w, 400);
    assert_eq!(text(&w, "scrollY"), "100");

    text(&w, "scrollTo(0, 0); document.documentElement.style.background = '#00f'");
    // SAFETY: The window exists.
    unsafe { SetWindowPos(w.handle() as Handle, std::ptr::null_mut(), 0, 0, 500, 400, 0x2 | 0x4) };
    run(&mut w, 100);
    let size = text(&w, "innerWidth + ' ' + innerHeight");
    let (width, height) = size.split_once(' ').expect("two numbers");
    let (width, height): (i32, i32) = (width.parse().unwrap(), height.parse().unwrap());
    assert!((400..=500).contains(&width) && (300..400).contains(&height), "{size}");
    assert_eq!((pixel(w.handle(), width - 5, height - 5), pixel(w.handle(), 10, 10)), (0xff0000, 0x0088ff));

    // Animations go on by themselves.
    let start = Instant::now();
    text(&w, "var n = 0; (function f() { if (++n < 30) requestAnimationFrame(f) })()");
    while text(&w, "n") != "30" && start.elapsed() < Duration::from_secs(5) {
        run(&mut w, 5);
    }
    let time = start.elapsed().as_millis();
    assert!((200..1500).contains(&time), "30 pictures took {time} ms");

    let handle = w.handle();
    post(&mut w, 0x10, 0, 0);
    assert!(!w.is_open());
    // SAFETY: Nothing else is asked for than whether it exists.
    assert_eq!(unsafe { IsWindow(handle as Handle) }, 0);
}

/// What another program does that has a loop of its own.
fn host_loop(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    let mut m = [0; 6];
    while Instant::now() < end {
        // SAFETY: The message is filled in before it is used.
        unsafe {
            while PeekMessageW(&mut m, std::ptr::null_mut(), 0, 0, 1) != 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn part_of_another_window() {
    let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
    let none = std::ptr::null_mut();
    // SAFETY: The texts live until this returns.
    let parent = unsafe {
        CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0x10cf_0000, 0, 0, 400, 300, none, none, none, none)
    };
    assert!(!parent.is_null());
    let options =
        Options { width: 200, height: 100, scale: Some(1.0), parent: Some(parent as isize), ..Options::default() };
    let mut w = Window::new(options).expect("a window");
    let events = Rc::new(RefCell::new(Vec::new()));
    let own = events.clone();
    w.on_event(move |w, e| {
        // The view can be used here.
        own.borrow_mut().push(format!("{} {}", e.clone().to_value().0, w.view().url()));
        match e {
            Event::Close => None,
            e => Some(e),
        }
    });
    w.view().bind("ask", |_| {
        // Such as a dialog that a function of the program opens.
        host_loop(30);
        Ok(1.0.into())
    });
    w.view().load_html(&page("<div style='width:50px;height:50px;background:#0f0'></div>"), "https://a.example/");
    host_loop(200);
    assert_eq!(pixel(w.handle(), 10, 10), 0x00ff00);
    assert!(events.borrow().contains(&"title https://a.example/".to_string()), "{:?}", events.borrow());
    assert!(events.borrow().contains(&"loaded https://a.example/".to_string()));
    w.view()
        .eval("setTimeout(() => { addEventListener('mousemove', () => n++); host.ask(); n += 10 }, 1); var n = 0")
        .unwrap();
    host_loop(15);
    // SAFETY: The window exists. This arrives while the script waits.
    unsafe { PostMessageW(w.handle() as Handle, 0x200, 0, 5 | 5 << 16) };
    host_loop(200);
    assert_eq!(text(&w, "n"), "11");
    w.view().eval("close()").unwrap();
    host_loop(50);
    assert!(w.is_open() && events.borrow().iter().any(|e| e.starts_with("close")));
    // SAFETY: Nobody uses the parent after this.
    unsafe {
        assert_eq!(SendMessageW(w.handle() as Handle, 0x87, 0, 0) & 4, 4);
        DestroyWindow(parent);
    }
    assert!(!w.is_open() && w.handle() == 0);
}

#[test]
fn time_zone() {
    let zone = tb_win32::time_zone().expect("a zone");
    assert!(zone == "UTC" || zone.contains('/'), "{zone}");
}
