//! A program that shows its own data in a window, on Linux and on Windows:
//!
//!     cargo run --release -p tb-shell --example window
//!
//! The page asks for the data with `host.sales()`. A thread collects it meanwhile, so that the
//! window can already be used.

#[cfg(windows)]
use tb_win32::{Options, Window};
#[cfg(unix)]
use tb_x11::{Options, Window};
use tinybrowser::{Event, Value};

const PAGE: &str = include_str!("../../../examples/dashboard/index.html");
const PRODUCTS: [(&str, &str, f64); 5] = [
    ("Desk lamp", "Lighting", 39.0),
    ("Floor lamp", "Lighting", 119.0),
    ("Kettle", "Kitchen", 45.0),
    ("Teapot", "Kitchen", 28.0),
    ("Chair", "Office", 210.0),
];

/// Columns of numbers become typed arrays, which scripts can go through quickly.
fn sales(count: usize) -> Value {
    let mut state = 1u32;
    let mut random = move || {
        state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
        f64::from(state >> 16) / 65536.0
    };
    let (mut time, mut region, mut product) = (Vec::new(), Vec::new(), Vec::new());
    let (mut value, mut returned) = (Vec::new(), Vec::new());
    for _ in 0..count {
        let p = (random() * PRODUCTS.len() as f64) as usize;
        let hour = (random() * 365.0 * 24.0).floor();
        time.push(1_735_689_600_000.0 + hour * 3_600_000.0);
        region.push(i32::from(random() < 0.4));
        product.push(p as i32);
        value.push(PRODUCTS[p].2 * (1.0 + (random() * 3.0).floor()));
        returned.push(u8::from(random() < 0.04));
    }
    let text = |s: &str| Value::Text(s.into());
    let map = |m: Vec<(&str, Value)>| Value::Map(m.into_iter().map(|(k, v)| (k.into(), v)).collect());
    let products = PRODUCTS
        .map(|(name, kind, price)| map(vec![("name", text(name)), ("category", text(kind)), ("price", price.into())]));
    map(vec![
        ("source", text("Orders of a Rust program")),
        ("regions", Value::List(vec![text("Shops"), text("Online")])),
        ("products", Value::List(products.into())),
        ("time", Value::Floats(time)),
        ("region", Value::Ints(region)),
        ("product", Value::Ints(product)),
        ("value", Value::Floats(value)),
        ("returned", Value::Bytes(returned)),
    ])
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut window = Window::new(Options { width: 1000, height: 800, ..Options::default() })?;
    {
        #[cfg_attr(unix, allow(unused_mut))]
        let mut view = window.view();
        view.bind_async("sales", |_, answer| {
            std::thread::spawn(move || answer.give(Ok(sales(100_000))));
        });
        view.load_html(PAGE, "about:blank");
    }
    // What is returned gets the usual treatment, such as a new title or a different pointer.
    window.run(|_, event| {
        if let Event::Console { text, .. } = &event {
            eprintln!("{text}");
        }
        Some(event)
    });
    Ok(())
}
