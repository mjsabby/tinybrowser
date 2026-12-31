//! Pages in a window.

use crate::args::Args;
use crate::{Page, print_log, save};
use tb_x11::{Options, Window};
use tinybrowser::{Config, Event};

pub fn run(args: &Args, page: Page, config: Config) -> Result<(), String> {
    let options = Options {
        title: args.page.clone(),
        width: args.size.0,
        height: args.size.1,
        scale: args.scale,
        shortcuts: true,
        config,
        ..Options::default()
    };
    let mut window = Window::new(options).map_err(|e| format!("Cannot open a window: {e}"))?;
    page.open(&mut window.view);
    if args.fullscreen {
        window.set_fullscreen(true);
    }
    window.run(|w, e| match e {
        Event::Console { level, text } => {
            print_log(level, &text);
            None
        }
        Event::Failed { url, why } => {
            eprintln!("{url}: {why}");
            None
        }
        Event::Message(v) => {
            println!("{}", v.to_json());
            None
        }
        Event::Download { name, bytes, .. } => {
            let folder = args.downloads.clone().unwrap_or_else(save::folder);
            match save::save(&folder, &name, &bytes) {
                Ok(path) => eprintln!("saved: {}", path.display()),
                Err(e) => eprintln!("Cannot save {name}: {e}"),
            }
            None
        }
        Event::Navigate { url, new_window: true } => {
            // Pages from elsewhere must not show files of the user.
            if url.starts_with("http") || url.starts_with("file:") && w.view.url().starts_with("file:") {
                open_another(&url);
            }
            None
        }
        e => Some(e),
    });
    Ok(())
}

/// Shows a page in a window of its own.
fn open_another(url: &str) {
    let started = std::env::current_exe().and_then(|p| std::process::Command::new(p).arg(url).spawn());
    match started {
        // Somebody has to wait for it.
        Ok(mut child) => drop(std::thread::spawn(move || child.wait())),
        Err(e) => eprintln!("Cannot open {url}: {e}"),
    }
}
