//! A font for tests.

use crate::woff::assemble;

/// Makes a font whose characters are all black squares as wide and high as the font
/// size, reaching three sixteenths below the baseline. A space is as wide but empty. With it
/// the places of text can be worked out by hand and are the same everywhere.
pub fn box_font() -> Vec<u8> {
    let words = |v: &[i32]| -> Vec<u8> { v.iter().flat_map(|v| (*v as u16).to_be_bytes()).collect() };
    let table = |size: usize, values: &[(usize, i32)]| {
        let mut t = vec![0; size];
        values.iter().for_each(|(at, v)| t[*at..at + 2].copy_from_slice(&(*v as u16).to_be_bytes()));
        t
    };
    let head = [(0, 1), (12, 0x5f0f), (14, 0x3cf5), (18, 1024), (38, -192), (40, 1024), (42, 832), (50, 1)];
    let head = table(54, &head);
    let hhea = table(36, &[(0, 1), (4, 832), (6, -192), (34, 1)]);
    let maxp = table(32, &[(0, 1), (4, 3), (6, 4), (8, 1), (14, 2)]);
    let post = table(32, &[(0, 3), (8, -100), (10, 50)]);
    let os2 = table(96, &[(0, 4), (4, 400), (6, 5), (62, 0x40), (68, 832), (70, -192), (86, 832), (88, 832)]);
    // One width for all, and no bearings on the left.
    let hmtx = words(&[1024, 0, 0, 0]);
    // Ranges of characters with one glyph for all.
    let ranges: [[u32; 3]; 5] =
        [[0x01, 0x1f, 2], [0x20, 0x20, 1], [0x21, 0x9f, 2], [0xa0, 0xa0, 1], [0xa1, 0x10_ffff, 2]];
    let mut cmap = words(&[0, 1, 3, 10, 0, 12, 13, 0]);
    cmap.extend([16 + ranges.len() as u32 * 12, 0, ranges.len() as u32].iter().flat_map(|v| v.to_be_bytes()));
    cmap.extend(ranges.iter().flatten().flat_map(|v| v.to_be_bytes()));
    let square = {
        // One contour of four points on the curve.
        let mut g = words(&[1, 0, -192, 1024, 832, 3, 0]);
        g.extend([1, 1, 1, 1]);
        g.extend(words(&[0, 0, 1024, 0, -192, 1024, 0, -1024]));
        g
    };
    let loca: Vec<u8> = [0u32, square.len() as u32, square.len() as u32, 2 * square.len() as u32]
        .iter()
        .flat_map(|v| v.to_be_bytes())
        .collect();
    let glyf = [square.clone(), square].concat();
    let name = {
        let text = words(&"Boxes".encode_utf16().map(i32::from).collect::<Vec<_>>());
        let mut n = words(&[0, 1, 18, 3, 1, 0x409, 1, text.len() as i32, 0]);
        n.extend(text);
        n
    };
    let tables = [
        (b"head", head),
        (b"hhea", hhea),
        (b"maxp", maxp),
        (b"OS/2", os2),
        (b"hmtx", hmtx),
        (b"cmap", cmap),
        (b"loca", loca),
        (b"glyf", glyf),
        (b"name", name),
        (b"post", post),
    ];
    assemble(0x10000, tables.map(|(tag, t)| (u32::from_be_bytes(*tag), t)).to_vec())
}
