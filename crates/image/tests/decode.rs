//! Compares decoded images with what Pillow makes of them (`tests/record.py`) and
//! checks that damaged files do no harm.

use std::path::PathBuf;
use tb_image::deflate::crc32;

fn data(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data").join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

fn expected() -> Vec<(String, usize, u32, u32, String)> {
    let text = String::from_utf8(data("expected.txt")).unwrap();
    let parse = |l: &str| {
        let p: Vec<&str> = l.split(' ').collect();
        (p[0].to_string(), p[1].parse().unwrap(), p[2].parse().unwrap(), p[3].parse().unwrap(), p[4].to_string())
    };
    text.lines().map(parse).collect()
}

#[test]
fn agrees_with_pillow() {
    let all = expected();
    assert!(all.len() > 30);
    for (name, frame, w, h, sum) in all {
        let file = data(&name);
        let p = tb_image::decode(&file).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!((p.width, p.height), (w, h), "{name}");
        assert_eq!(tb_image::size(&file), Some((w, h)), "{name}");
        let visible = |p: &u32| if p >> 24 == 0 { 0 } else { *p };
        let bytes: Vec<u8> = p.frames[frame].pixels.iter().flat_map(|p| visible(p).to_le_bytes()).collect();
        assert_eq!(format!("{:08x}", crc32(&bytes)), sum, "{name}, frame {frame}");
    }
}

#[test]
fn animations() {
    let delays = |name| {
        let p = tb_image::decode(&data(name)).unwrap();
        (p.loops, p.frames.iter().map(|f| f.delay).collect::<Vec<_>>())
    };
    assert_eq!(delays("anim.webp"), (Some(3), vec![50, 120, 90, 200, 40]));
    assert_eq!(delays("animl.webp"), (None, vec![50, 120, 90, 200, 40]));
    assert_eq!(delays("anim3.gif"), (Some(4), vec![50, 120, 90, 200, 40]));
}

/// Files that end too early or have wrong bytes give an error or some picture,
/// but never a crash.
#[test]
fn damaged_files() {
    let mut names: Vec<String> = expected().into_iter().map(|e| e.0).collect();
    names.dedup();
    let mut seed = 12345u32;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as usize
    };
    for name in names {
        let good = data(&name);
        for i in 0..150 {
            let mut bad = good.clone();
            if i % 3 == 0 {
                bad.truncate(random() % good.len());
            }
            for _ in 0..i % 4 {
                if !bad.is_empty() {
                    let at = random() % bad.len();
                    bad[at] = random() as u8;
                }
            }
            // Sizes made up by the damage could take long.
            if tb_image::size(&bad).is_some_and(|(w, h)| w as u64 * (h as u64) < 1 << 20) {
                let _ = tb_image::decode(&bad);
            }
        }
    }
}
