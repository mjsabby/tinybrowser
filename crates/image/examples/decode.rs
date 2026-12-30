//! Decodes images and writes the raw pixels next to them:
//! `cargo run --example decode -- file…` creates `file.0.rgba`, `file.1.rgba`, …
//! and prints size, delays and loops.

fn main() {
    for path in std::env::args().skip(1) {
        let data = std::fs::read(&path).expect("readable file");
        let size = tb_image::size(&data);
        match tb_image::decode(&data) {
            Ok(p) => {
                assert_eq!(size, Some((p.width, p.height)), "{path}: size from the header");
                let delays: Vec<u32> = p.frames.iter().map(|f| f.delay).collect();
                println!("{path} {} {} {:?} {delays:?}", p.width, p.height, p.loops);
                for (i, f) in p.frames.iter().enumerate() {
                    let raw: Vec<u8> = f.pixels.iter().flat_map(|p| p.to_le_bytes()).collect();
                    std::fs::write(format!("{path}.{i}.rgba"), raw).expect("writable directory");
                }
            }
            Err(e) => println!("{path}: {e}"),
        }
    }
}
