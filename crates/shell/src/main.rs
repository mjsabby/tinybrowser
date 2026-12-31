//! `tb`: shows pages in a window, makes pictures of them and runs their scripts.

mod args;
mod headless;
mod save;
mod window;

use args::{Args, Parsed};
use std::io::Read;
use std::process::ExitCode;
use std::sync::Arc;
use tinybrowser::{Color, Config, LogLevel, Network, Url, View};

fn main() -> ExitCode {
    let args = match args::parse(std::env::args_os().skip(1)) {
        Ok(Parsed::Run(a)) => a,
        Ok(Parsed::Tell(text)) => {
            print!("{text}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("tb: {e}");
            return ExitCode::from(2);
        }
    };
    let is_headless = args.headless || args.screenshot.is_some() || !args.eval.is_empty();
    let done = Page::find(&args.page).and_then(|page| {
        let config = config(&args, &page)?;
        if is_headless { headless::run(&args, page, config) } else { window::run(&args, page, config) }
    });
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("tb: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Where a page comes from.
enum Page {
    Address(Url),
    Text(String),
}

impl Page {
    fn find(name: &str) -> Result<Page, String> {
        if name == "-" {
            let mut bytes = Vec::new();
            std::io::stdin().read_to_end(&mut bytes).map_err(|e| format!("Cannot read the page: {e}"))?;
            return Ok(Page::Text(String::from_utf8_lossy(&bytes).into_owned()));
        }
        // A file wins, and `C:\a.html` is not an address.
        let path = std::path::absolute(name).map_err(|e| e.to_string())?;
        let is_drive = name.as_bytes().get(1) == Some(&b':');
        if !path.exists()
            && !is_drive
            && let Some(url) = Url::parse(name)
        {
            return Ok(Page::Address(url));
        }
        if !path.is_file() {
            return Err(format!("There is no file {}", path.display()));
        }
        Url::from_file_path(&path).map(Page::Address).ok_or_else(|| format!("{name} is not the name of a file"))
    }

    fn open(self, view: &mut View) {
        match self {
            Page::Address(url) => view.load_url(&url.to_string()),
            Page::Text(html) => {
                // What it refers to is looked for in the current folder.
                let folder = std::env::current_dir().ok().and_then(|d| Url::from_file_path(&d.join("page.html")));
                view.load_html(&html, &folder.map_or_else(|| "about:blank".into(), |u| u.to_string()));
            }
        }
    }
}

#[cfg(unix)]
fn network(n: Network) -> Network {
    n.or(tinybrowser::Curl::default())
}
#[cfg(windows)]
fn network(n: Network) -> Network {
    n.or(tb_win32::WinHttp::default())
}

fn config(a: &Args, page: &Page) -> Result<Config, String> {
    // Pages from elsewhere must not read files of the user.
    let is_here = !matches!(page, Page::Address(u) if u.scheme() != "file");
    let net = if is_here { Network::with_files() } else { Network::default() };
    let read = |(family, path): &(String, std::path::PathBuf)| {
        let bytes = std::fs::read(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
        Ok::<_, String>((family.clone(), bytes))
    };
    let scale = a.scale.unwrap_or(1.0);
    let mut c = Config {
        width: (a.size.0 as f32 * scale).round() as u32,
        height: (a.size.1 as f32 * scale).round() as u32,
        scale,
        loader: Arc::new(network(net)),
        dark: a.dark,
        reduced_motion: a.reduced_motion,
        touch: a.touch,
        timezone: a.timezone.clone(),
        fonts: a.fonts.iter().map(read).collect::<Result<_, _>>()?,
        memory_limit: a.memory,
        storage: a.storage.clone(),
        ..Config::default()
    };
    if a.transparent {
        c.background = Color::rgba8(0, 0, 0, 0);
    }
    if let Some(l) = a.lang.clone().or_else(system_language) {
        c.language = l;
    }
    Ok(c)
}

/// The language of the user as `de-CH`, from variables such as `de_CH.UTF-8`.
fn system_language() -> Option<String> {
    let value =
        ["LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|n| std::env::var(n).ok().filter(|v| !v.is_empty()))?;
    let name = value.split(['.', '@']).next()?.replace('_', "-");
    (name.len() >= 2 && name != "POSIX").then_some(name)
}

fn print_log(level: LogLevel, text: &str) {
    let level = match level {
        LogLevel::Debug => "debug",
        LogLevel::Log | LogLevel::Info => "",
        LogLevel::Warn => "warning",
        LogLevel::Error => "error",
    };
    if level.is_empty() { eprintln!("{text}") } else { eprintln!("{level}: {text}") }
}
