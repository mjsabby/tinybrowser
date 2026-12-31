//! Pages without a window.

use crate::args::Args;
use crate::{Page, print_log, save};
use std::path::Path;
use std::time::{Duration, Instant};
use tinybrowser::{Config, Event, View};

/// Pictures larger than this are not made; it is about a gigabyte.
const MAX_PIXELS: u64 = 1 << 28;

pub fn run(args: &Args, page: Page, mut config: Config) -> Result<(), String> {
    config.scrollbars = false;
    let mut last = Instant::now();
    let mut time = |what: &str| {
        if args.time {
            eprintln!("{what}: {:.2} ms", last.elapsed().as_secs_f64() * 1000.0);
        }
        last = Instant::now();
    };
    let scale = config.scale;
    let mut view = View::new(config);
    time("view");
    page.open(&mut view);
    if !view.settle(args.timeout) {
        eprintln!("warning: the page is still busy after {} seconds", args.timeout.as_secs());
    }
    if !args.wait.is_zero() {
        view.run_for(args.wait);
    }
    time("page");
    tell(args, &mut view)?;
    let mut failed = None;
    for code in &args.eval {
        match view.eval_wait(code, args.timeout) {
            Ok(v) => println!("{}", v.to_json()),
            Err(e) => failed = failed.or(Some(e)),
        }
        view.settle(args.timeout);
        time("script");
        tell(args, &mut view)?;
    }
    if let Some(path) = &args.screenshot {
        if args.full {
            let size = "(e => [e.scrollWidth, e.scrollHeight])(document.scrollingElement)";
            let size = view.eval(size)?;
            let at = |i: usize| size.as_list().and_then(|l| l.get(i)?.as_f64()).unwrap_or(0.0) as f32 * scale;
            let (width, height) = (at(0).ceil().max(1.0) as u32, at(1).ceil().max(1.0) as u32);
            if width as u64 * height as u64 > MAX_PIXELS || width.max(height) > 65535 {
                return Err(format!("A picture of {width}x{height} pixels is too large"));
            }
            view.resize(width, height, scale);
            view.settle(Duration::from_secs(5));
        }
        let (width, height, pixels) = view.picture();
        time("picture");
        write(path, width, height, pixels)?;
        time("file");
        tell(args, &mut view)?;
    }
    failed.map_or(Ok(()), Err)
}

/// Prints what the page tells.
fn tell(args: &Args, view: &mut View) -> Result<(), String> {
    let mut failed = None;
    for e in view.take_events() {
        match e {
            Event::Console { level, text } => print_log(level, &text),
            Event::Failed { url, why } => failed = Some(format!("{url}: {why}")),
            Event::Alert(text) => eprintln!("alert: {text}"),
            Event::Message(v) => println!("{}", v.to_json()),
            Event::Download { name, bytes, .. } => {
                let folder = args.downloads.clone().unwrap_or_else(|| ".".into());
                let path = save::save(&folder, &name, &bytes).map_err(|e| format!("Cannot save {name}: {e}"))?;
                eprintln!("saved: {}", path.display());
            }
            Event::ChooseFiles { .. } => view.choose_files(Vec::new()),
            _ => {}
        }
    }
    failed.map_or(Ok(()), Err)
}

fn write(path: &Path, width: u32, height: u32, pixels: Vec<u32>) -> Result<(), String> {
    let rgba = tb_gfx::Image::new(width, height, pixels).to_rgba8();
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let bytes = match &extension[..] {
        "jpg" | "jpeg" => {
            // There is no transparency; what is behind is white.
            let over = |p: &[u8]| {
                let a = p[3] as u32;
                [p[0], p[1], p[2]].map(|c| ((c as u32 * a + 255 * (255 - a) + 127) / 255) as u8)
            };
            let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(over).collect();
            tb_image::encode_jpeg(width, height, &rgb, 90)
        }
        "png" => tb_image::encode_png(width, height, &rgba),
        _ => return Err(format!("{}: only .png and .jpg can be written", path.display())),
    };
    std::fs::write(path, bytes).map_err(|e| format!("Cannot write {}: {e}", path.display()))
}
