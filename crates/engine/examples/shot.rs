//! Makes a picture of a page: `shot page.html out.png [--size WxH] [--scale S] [--eval code] [--wait ms]`.

use std::time::{Duration, Instant};
use tinybrowser::{Config, Curl, Event, Network, Url, View};

fn main() {
    let mut files = Vec::new();
    let (mut size, mut scale, mut code) = ((800, 600), 1.0, Vec::new());
    let (mut time, mut wait) = (false, 0);
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut next = || args.next().unwrap_or_default();
        match &a[..] {
            "--size" => {
                let text = next();
                let (w, h) = text.split_once('x').expect("a size such as 800x600");
                size = (w.parse().expect("a width"), h.parse().expect("a height"));
            }
            "--scale" => scale = next().parse().expect("a number"),
            "--eval" => code.push(next()),
            "--wait" => wait = next().parse().expect("milliseconds"),
            "--time" => time = true,
            _ => files.push(a),
        }
    }
    let config = Config {
        width: (size.0 as f32 * scale) as u32,
        height: (size.1 as f32 * scale) as u32,
        scale,
        scrollbars: false,
        loader: std::sync::Arc::new(Network::with_files().or(Curl::default())),
        ..Config::default()
    };
    let start = Instant::now();
    let mut view = View::new(config);
    if time {
        eprintln!("view: {:?}", start.elapsed());
    }
    let url = match Url::parse(&files[0]) {
        Some(u) => u,
        None => Url::from_file_path(&std::path::absolute(&files[0]).expect("a path")).expect("a path"),
    };
    let start = Instant::now();
    view.load_url(&url.to_string());
    let done = view.settle(Duration::from_secs(20));
    if time {
        eprintln!("page: {:?} {done}", start.elapsed());
    }
    for c in code {
        match view.eval(&c) {
            Ok(v) => println!("{}", v.to_json()),
            Err(e) => println!("{e}"),
        }
        view.settle(Duration::from_secs(5));
    }
    view.run_for(Duration::from_millis(wait));
    let start = Instant::now();
    let (w, h, pixels) = view.picture();
    if time {
        eprintln!("picture: {:?}", start.elapsed());
    }
    for e in view.take_events() {
        match e {
            Event::Console { level, text } => eprintln!("{level:?}: {text}"),
            Event::Failed { url, why } => eprintln!("{url}: {why}"),
            _ => {}
        }
    }
    if let Some(out) = files.get(1) {
        let image = tb_gfx::Image::new(w, h, pixels);
        std::fs::write(out, tb_image::encode_png(w, h, &image.to_rgba8())).expect("can write");
    }
}
