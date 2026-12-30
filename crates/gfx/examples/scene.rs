//! Draws a page of shapes and writes it as a PNG file, for comparison with the
//! same page drawn by a browser (`scene.html`).
//!
//! `cargo run --example scene -- out.png` or `-- bench` to measure the speed.

use std::sync::Arc;
use tb_gfx::*;

fn stops(list: &[(f32, &str)]) -> Vec<Stop> {
    list.iter().map(|&(at, c)| Stop { at, color: Color::hex(u32::from_str_radix(c, 16).unwrap_or(0)) }).collect()
}

fn gradient(shape: Shape, list: &[(f32, &str)]) -> Paint {
    Paint::Gradient(Arc::new(Gradient::new(shape, stops(list))))
}

fn scene(c: &mut Canvas) {
    let hex = |c| Paint::Color(Color::hex(c));
    c.fill_all(&hex(0xffffff));
    // Fills.
    c.fill_rect(Rect::new(10.0, 10.0, 80.0, 50.0), &hex(0x3366cc));
    c.fill_rect(Rect::new(20.5, 20.25, 80.0, 50.5), &Color::hex(0xdc3912).with_alpha(0.5).into());
    c.fill_rrect(&RRect::uniform(Rect::new(120.0, 10.0, 90.0, 60.0), 12.0), &hex(0xff9900));
    let mut p = Path::new();
    p.ellipse(Rect::new(230.0, 10.0, 90.0, 60.0));
    c.fill_path(&p, FillRule::NonZero, &hex(0x109618));
    let star = Path::parse_svg("M380 10L398 65L351 31L409 31L362 65Z");
    c.fill_path(&star, FillRule::NonZero, &hex(0x990099));
    let mut star2 = Path::new();
    star2.extend(&star, &Transform::translate(70.0, 0.0));
    c.fill_path(&star2, FillRule::EvenOdd, &hex(0x990099));
    // Strokes.
    let zig = Path::parse_svg("M20 100L50 140L80 100L90 140");
    for (i, (join, cap)) in
        [(Join::Miter, Cap::Butt), (Join::Round, Cap::Round), (Join::Bevel, Cap::Square)].into_iter().enumerate()
    {
        c.save();
        c.translate(i as f32 * 100.0, 0.0);
        c.stroke_path(&zig, &Stroke { join, cap, ..Stroke::new(12.0) }, &hex(0x0099c6));
        c.stroke_path(&zig, &Stroke::new(1.0), &hex(0x000000));
        c.restore();
    }
    let curve = Path::parse_svg("M320 140C340 60 380 180 400 100S460 140 480 100");
    c.stroke_path(&curve, &Stroke::new(5.0), &hex(0xdd4477));
    let dashed = Stroke { dash: vec![10.0, 4.0, 2.0, 4.0], ..Stroke::new(2.0) };
    c.stroke_path(&Path::parse_svg("M320 160H480"), &dashed, &hex(0x000000));
    // Lines at many angles.
    for i in 0..24 {
        let a = i as f32 * std::f32::consts::TAU / 24.0;
        let mut p = Path::new();
        p.move_to(pt(540.0 + 10.0 * a.cos(), 80.0 + 10.0 * a.sin()));
        p.line_to(pt(540.0 + 60.0 * a.cos(), 80.0 + 60.0 * a.sin()));
        c.stroke_path(&p, &Stroke::new(0.5 + i as f32 / 12.0), &hex(0x222222));
    }
    // Gradients.
    let rainbow = [(0.0, "ff0000"), (0.3, "ffff00"), (0.6, "00ffff"), (1.0, "0000ff")];
    let g = gradient(Shape::Linear { from: pt(10.0, 180.0), to: pt(110.0, 240.0) }, &rainbow);
    c.fill_rect(Rect::new(10.0, 180.0, 100.0, 60.0), &g);
    let g = gradient(Shape::Radial { from: pt(180.0, 210.0), r0: 0.0, to: pt(180.0, 210.0), r1: 45.0 }, &rainbow);
    c.fill_rect(Rect::new(130.0, 180.0, 100.0, 60.0), &g);
    let g = gradient(Shape::Radial { from: pt(290.0, 200.0), r0: 5.0, to: pt(305.0, 210.0), r1: 40.0 }, &rainbow);
    c.fill_rect(Rect::new(250.0, 180.0, 100.0, 60.0), &g);
    let g = gradient(Shape::Conic { center: pt(420.0, 210.0), angle: 0.5 }, &rainbow);
    c.fill_rect(Rect::new(370.0, 180.0, 100.0, 60.0), &g);
    // Transforms and clips.
    c.save();
    c.translate(60.0, 300.0);
    c.concat(&Transform::rotate(0.4));
    c.fill_rect(Rect::new(-40.0, -20.0, 80.0, 40.0), &hex(0x66aa00));
    c.concat(&Transform::scale(2.0, 0.5));
    c.stroke_path(&Path::from_rect(Rect::new(-15.0, -30.0, 30.0, 60.0)), &Stroke::new(4.0), &hex(0xb82e2e));
    c.restore();
    c.save();
    let mut p = Path::new();
    p.ellipse(Rect::new(130.0, 260.0, 100.0, 80.0));
    c.clip_path(&p, FillRule::NonZero);
    for i in 0..12 {
        c.fill_rect(Rect::new(130.0 + i as f32 * 10.0, 260.0, 5.0, 80.0), &hex(0x316395));
    }
    c.restore();
    // Blending.
    for (i, mode) in
        [BlendMode::Multiply, BlendMode::Screen, BlendMode::Overlay, BlendMode::Hue].into_iter().enumerate()
    {
        let x = 250.0 + i as f32 * 60.0;
        c.fill_rect(Rect::new(x, 260.0, 40.0, 40.0), &hex(0xe08030));
        c.set_blend(mode);
        c.fill_rect(Rect::new(x + 10.0, 280.0, 40.0, 40.0), &hex(0x4080c0));
        c.set_blend(BlendMode::SourceOver);
    }
    // Images: enlarged, shrunk and turned.
    let image = checkers();
    let whole = Rect::new(0.0, 0.0, 16.0, 16.0);
    c.draw_image(&image, whole, Rect::new(10.0, 360.0, 80.0, 80.0), Sampling::Smooth);
    c.draw_image(&image, whole, Rect::new(100.0, 360.0, 80.0, 80.0), Sampling::Pixelated);
    c.draw_image(&image, whole, Rect::new(190.0, 360.0, 11.0, 11.0), Sampling::Smooth);
    c.save();
    c.translate(260.0, 400.0);
    c.concat(&Transform::rotate(0.5));
    c.draw_image(&image, whole, Rect::new(-30.0, -30.0, 60.0, 60.0), Sampling::Smooth);
    c.restore();
    let transform = Transform::translate(320.0, 360.0);
    let pattern = Pattern { image, transform, x: Extend::Repeat, y: Extend::Repeat, sampling: Sampling::Smooth };
    c.fill_rect(Rect::new(320.0, 360.0, 90.0, 80.0), &Paint::Pattern(pattern));
    // Shadows.
    let r = RRect::uniform(Rect::new(440.0, 370.0, 120.0, 60.0), 10.0);
    c.draw_shadow(&Shadow::new(&r.translate(4.0, 6.0), 8.0), false, &Color::BLACK.with_alpha(0.5).into());
    c.fill_rrect(&r, &hex(0xffffff));
}

fn checkers() -> Image {
    let pixel = |i: u32| {
        let (x, y) = (i % 16, i / 16);
        if (x / 4 + y / 4) % 2 == 0 { 0xff00_0000 | (x * 16) | (y * 16) << 8 } else { 0xffff_c000 }
    };
    Image::new(16, 16, (0..256).map(pixel).collect())
}

fn main() {
    let out = std::env::args().nth(1).unwrap_or("scene.png".into());
    let (w, h) = (620u32, 460u32);
    if out == "bench" {
        return bench();
    }
    let mut c = Canvas::new(w, h);
    scene(&mut c);
    std::fs::write(&out, tb_image::encode_png(w, h, &c.snapshot().to_rgba8())).expect("writable file");
}

fn bench() {
    let (w, h) = (1920usize, 1080usize);
    let area = IRect::sized(w as u32, h as u32);
    let mut pixels = vec![0u32; w * h];
    let only = std::env::args().nth(2).unwrap_or_default();
    let run = |name: &str, pixels: &mut [u32], f: &(dyn Fn(&mut Canvas) + Sync)| {
        if !name.contains(&only) {
            return;
        }
        for threads in [1, 4] {
            let start = std::time::Instant::now();
            let mut n = 0;
            while n < 5 || start.elapsed().as_millis() < 200 {
                render_parallel(pixels, w, area, threads, f);
                n += 1;
            }
            let ms = start.elapsed().as_secs_f64() * 1000.0 / n as f64;
            print!("{name:34}{threads} threads {ms:8.3} ms    ");
        }
        println!();
    };
    let red = Paint::Color(Color::hex(0xcc3322));
    let glass = Paint::Color(Color::hex(0xcc3322).with_alpha(0.5));
    let full = area.to_rect();
    run("opaque fill", &mut pixels, &|c| c.fill_all(&red));
    run("transparent fill", &mut pixels, &|c| c.fill_all(&glass));
    let g = |x, y| {
        gradient(
            Shape::Linear { from: pt(0.0, 0.0), to: pt(x, y) },
            &[(0.0, "ff0000"), (0.4, "ffff00"), (1.0, "0000ff")],
        )
    };
    let (g1, g2) = (g(0.0, 1080.0), g(1920.0, 1080.0));
    run("vertical gradient", &mut pixels, &|c| c.fill_rect(full, &g1));
    run("diagonal gradient", &mut pixels, &|c| c.fill_rect(full, &g2));
    let r = gradient(
        Shape::Radial { from: full.center(), r0: 0.0, to: full.center(), r1: 900.0 },
        &[(0.0, "ff0000"), (1.0, "0000ff")],
    );
    run("radial gradient", &mut pixels, &|c| c.fill_rect(full, &r));
    run("1000 rounded rectangles 100×40", &mut pixels, &|c| {
        for i in 0..1000 {
            let r = Rect::new((i * 37 % 1800) as f32, (i * 91 % 1000) as f32 + 0.5, 100.0, 40.0);
            c.fill_rrect(&RRect::uniform(r, 6.0), &red);
        }
    });
    let mut line = Path::new();
    for i in 0..100_000 {
        let x = i as f32 * 1920.0 / 100_000.0;
        let y = 540.0 + 300.0 * (x / 50.0).sin() + ((i * 7919) % 101) as f32;
        if i == 0 { line.move_to(pt(x, y)) } else { line.line_to(pt(x, y)) }
    }
    run("line of 100000 points", &mut pixels, &|c| c.stroke_path(&line, &Stroke::new(1.5), &red));
    run("10000 circles", &mut pixels, &|c| {
        for i in 0..10_000 {
            let mut p = Path::new();
            p.ellipse(Rect::new((i * 37 % 1900) as f32, (i * 91 % 1060) as f32, 8.0, 8.0));
            c.fill_path(&p, FillRule::NonZero, &glass);
        }
    });
    let shadow = Shadow::new(&RRect::uniform(Rect::new(100.0, 100.0, 1700.0, 800.0), 20.0), 20.0);
    run("shadow", &mut pixels, &|c| c.draw_shadow(&shadow, false, &glass));
    run("blurred layer", &mut pixels, &|c| {
        c.push_layer(Layer { filters: vec![Filter::Blur(8.0)], ..Layer::default() });
        c.fill_rect(Rect::new(300.0, 300.0, 1000.0, 500.0), &red);
        c.pop_layer();
    });
    let image = checkers().resize(960, 540);
    let whole = Rect::new(0.0, 0.0, 960.0, 540.0);
    run("image enlarged", &mut pixels, &|c| c.draw_image(&image, whole, full, Sampling::Smooth));
    run("image shrunk", &mut pixels, &|c| {
        c.draw_image(&image, whole, Rect::new(0.0, 0.0, 700.0, 400.0), Sampling::Smooth)
    });
}
