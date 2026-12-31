//! Paints a page into a PNG file: `shot page.html out.png [--scale 2] [--time] [--ops]`.

#[path = "../tests/common/mod.rs"]
mod common;

use common::Shot;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let value = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1));
    let [from, to, ..] = &args[..] else {
        eprintln!("shot page.html out.png [--scale 2] [--time] [--ops]");
        std::process::exit(2);
    };
    let source = std::fs::read_to_string(from).expect("a readable page");
    let mut shot = Shot::new(&source);
    shot.files.folder = std::path::Path::new(from).parent().map(Into::into).unwrap_or_default();
    shot.scale = value("--scale").and_then(|s| s.parse().ok()).unwrap_or(1.0);
    let area = shot.area();
    let pixels = shot.pixels(4);
    let bytes: Vec<u8> = pixels.iter().flat_map(|p| p.to_le_bytes()).collect();
    let png = tb_image::encode_png(area.width() as u32, area.height() as u32, &bytes);
    std::fs::write(to, png).expect("a place to write to");
    if args.iter().any(|a| a == "--ops") {
        let scene = shot.scene();
        for o in &scene.ops {
            println!("{:?} {:?} {:?}", o.bounds, scene.states[o.state as usize], o.draw);
        }
    }
    if args.iter().any(|a| a == "--time") {
        let time = |name: &str, f: &mut dyn FnMut()| {
            f();
            let start = Instant::now();
            (0..20).for_each(|_| f());
            println!("{name}: {:.2} ms", start.elapsed().as_secs_f64() * 50.0);
        };
        time("scene", &mut || drop(shot.scene()));
        let scene = shot.scene();
        let mut pixels = pixels.clone();
        for threads in [1, 4] {
            let mut draw = || scene.render(&mut pixels, area.width() as usize, area, threads);
            time(&format!("{threads} threads"), &mut draw);
        }
        println!("{} operations", scene.ops.len());
    }
}
