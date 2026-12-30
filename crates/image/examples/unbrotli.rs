//! Unpacks a file made with Brotli: `unbrotli in out`. Without `out`, prints the size
//! and the time it takes.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let data = std::fs::read(&args[0]).expect("a file");
    let start = std::time::Instant::now();
    match tb_image::unbrotli(&data, 1 << 30) {
        Ok(v) => match args.get(1) {
            Some(out) => std::fs::write(out, v).expect("writing works"),
            None => println!("{} bytes in {:?}", v.len(), start.elapsed()),
        },
        Err(e) => {
            println!("{e}");
            std::process::exit(1);
        }
    }
}
