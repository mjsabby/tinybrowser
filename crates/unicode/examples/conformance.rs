//! Runs the test files of the Unicode character database:
//!
//!     cargo run --release -p tb-unicode --example conformance -- /usr/share/unicode
//!
//! (the directory of the Debian package `unicode-data`). The files belong to one
//! version of Unicode, so a few differences to newer rules are expected.

use tb_unicode::*;

fn main() {
    let dir = std::env::args().nth(1).expect("the directory with the Unicode data");
    let show: usize = std::env::args().nth(2).and_then(|v| v.parse().ok()).unwrap_or(5);
    let read = |name: &str| std::fs::read_to_string(format!("{dir}/{name}")).unwrap_or_default();
    let report = |name: &str, total: usize, failed: Vec<String>| {
        println!("{name}: {} of {total} passed", total - failed.len());
        for f in failed.iter().take(show) {
            println!("    {f}");
        }
    };
    let hex = |s: &str| u32::from_str_radix(s, 16).unwrap();
    let as_char = |cp: u32| char::from_u32(cp).unwrap_or('\u{fffd}');

    for (name, lines) in [("LineBreakTest", true), ("GraphemeBreakTest", false)] {
        let (mut total, mut failed) = (0, Vec::new());
        for line in read(&format!("auxiliary/{name}.txt")).lines() {
            let data = line.split('#').next().unwrap().trim();
            if data.is_empty() {
                continue;
            }
            let (mut text, mut expected) = (String::new(), Vec::new());
            for part in data.split_whitespace() {
                match part {
                    "×" => {}
                    "÷" => expected.push(text.len()),
                    c => text.push(as_char(hex(c))),
                }
            }
            expected.retain(|&e| e > 0 && e < text.len());
            let mut got = Vec::new();
            if lines {
                // The files are about the plain algorithm, where small kana do not
                // start lines.
                line_breaks(&text, |_| (WordBreak::Normal, LineBreak::Strict), |at, _| got.push(at));
            } else {
                got = grapheme_boundaries(&text);
                got.retain(|&e| e > 0 && e < text.len());
            }
            total += 1;
            if got != expected {
                failed.push(format!("{data}  got {got:?} expected {expected:?}"));
            }
        }
        report(name, total, failed);
    }

    let per_char = |text: &str, runs: &[(usize, u8)]| -> Vec<u8> {
        text.char_indices().map(|(i, _)| runs[runs.partition_point(|r| r.0 <= i)].1).collect()
    };
    let removed = |c: u32| {
        use BidiClass::*;
        matches!(bidi_class(c), RLE | LRE | RLO | LRO | PDF | BN)
    };
    let matches = |codes: &[u32], levels: &[u8], expected: &[&str]| {
        codes.iter().zip(levels).zip(expected).all(|((&c, l), e)| *e == "x" && removed(c) || *e == l.to_string())
    };
    let (mut total, mut failed) = (0, Vec::new());
    for line in read("BidiCharacterTest.txt").lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        let fields: Vec<&str> = line.split(';').collect();
        let codes: Vec<u32> = fields[0].split(' ').map(hex).collect();
        let text: String = codes.iter().map(|&c| as_char(c)).collect();
        let base = match fields[1] {
            "0" => 0,
            "1" => 1,
            _ => first_strong(&text).unwrap_or(0),
        };
        let expected: Vec<&str> = fields[3].split(' ').collect();
        let got = per_char(&text, &levels(&text, base));
        let shown: Vec<usize> = (0..codes.len()).filter(|&i| expected[i] != "x").collect();
        let order: Vec<u8> = shown.iter().map(|&i| got[i]).collect();
        let order: Vec<String> = visual_order(&order).into_iter().map(|i| shown[i].to_string()).collect();
        total += 1;
        if base.to_string() != fields[2] || !matches(&codes, &got, &expected) || order.join(" ") != fields[4] {
            failed.push(format!("{line}  got {got:?}"));
        }
    }
    report("BidiCharacterTest", total, failed);

    let sample = |class: &str| match class {
        "L" => 0x61,
        "R" => 0x5d0,
        "EN" => 0x30,
        "ES" => 0x2b,
        "ET" => 0x23,
        "AN" => 0x660,
        "CS" => 0x2c,
        "B" => 0x2029,
        "S" => 9,
        "WS" => 0x20,
        "ON" => 0x21,
        "NSM" => 0x300,
        "AL" => 0x627,
        "BN" => 0xad,
        "LRE" => 0x202a,
        "RLE" => 0x202b,
        "PDF" => 0x202c,
        "LRO" => 0x202d,
        "RLO" => 0x202e,
        "LRI" => 0x2066,
        "RLI" => 0x2067,
        "FSI" => 0x2068,
        "PDI" => 0x2069,
        c => panic!("class {c}"),
    };
    let (mut total, mut failed) = (0, Vec::new());
    let mut expected: Vec<String> = Vec::new();
    for line in read("BidiTest.txt").lines().filter(|l| !l.starts_with('#') && !l.is_empty()) {
        if let Some(l) = line.strip_prefix("@Levels:") {
            expected = l.split_whitespace().map(String::from).collect();
        }
        if line.starts_with('@') {
            continue;
        }
        let (classes, bits) = line.split_once(';').unwrap();
        let codes: Vec<u32> = classes.split_whitespace().map(sample).collect();
        let text: String = codes.iter().map(|&c| as_char(c)).collect();
        let bits: u32 = bits.trim().parse().unwrap();
        let expected: Vec<&str> = expected.iter().map(String::as_str).collect();
        for (bit, base) in [(1, first_strong(&text).unwrap_or(0)), (2, 0), (4, 1)] {
            if bits & bit != 0 {
                total += 1;
                let got = per_char(&text, &levels(&text, base));
                if !matches(&codes, &got, &expected) {
                    failed.push(format!("{line} base {base}  got {got:?} expected {expected:?}"));
                }
            }
        }
    }
    report("BidiTest", total, failed);
}
