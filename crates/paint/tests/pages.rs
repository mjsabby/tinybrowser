//! Pages look like in Chromium, whose pictures are next to them (`record.js`). Where edges
//! are between pixels small differences are expected.

mod common;

use common::Shot;
use std::path::Path;

/// The share of pixels in percent that may be different by more than 32 of 255 steps.
const PAGES: [(&str, f32); 5] =
    [("backgrounds", 0.05), ("borders", 0.35), ("stacking", 0.15), ("svg", 0.25), ("text", 0.2)];

#[test]
fn looks_like_in_chromium() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/pages");
    let mut wrong = Vec::new();
    for (name, limit) in PAGES {
        let source = std::fs::read_to_string(folder.join(format!("{name}.html"))).unwrap();
        let mut shot = Shot::new(&source);
        shot.files.folder = folder.clone();
        let ours = shot.pixels(4);
        let bytes = std::fs::read(folder.join(format!("{name}.png"))).unwrap();
        let theirs = tb_image::decode(&bytes).unwrap().frames.remove(0).pixels;
        assert_eq!(ours.len(), theirs.len());
        let far = |(a, b): (&u32, &u32)| a.to_le_bytes().iter().zip(b.to_le_bytes()).any(|(a, b)| a.abs_diff(b) > 32);
        let share = ours.iter().zip(&theirs).filter(|p| far(*p)).count() as f32 / ours.len() as f32 * 100.0;
        println!("{name}: {share:.3} %");
        if share > limit {
            wrong.push(format!("{name}: {share:.3} % of the pixels are different"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
