//! Does with a page what a file says: `drive page.html actions.txt [picture.png]`. Used to compare the
//! behaviour with that of other browsers.

#[path = "../tests/driver/mod.rs"]
mod driver;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut d = driver::Driver::new(args[0].as_ref());
    d.run_all(&std::fs::read_to_string(&args[1]).expect("can be read"));
    println!("{}", d.out.join("\n"));
    if let Some(out) = args.get(2) {
        let (w, h, pixels) = d.view.picture();
        let image = tb_gfx::Image::new(w, h, pixels);
        std::fs::write(out, tb_image::encode_png(w, h, &image.to_rgba8())).expect("can write");
    }
}
