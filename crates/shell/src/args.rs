//! What the program is told to do.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

pub const USAGE: &str = "\
Shows pages in a window, makes pictures of them and runs their scripts.

usage: tb [options] PAGE

PAGE is a file, an address, or - for a page from the standard input.

Without a window:
  --screenshot FILE   Write a picture of the page, as .png or .jpg
  --full              A picture of all of the page rather than what fits into the size
  --eval CODE         Run a script when the page has been loaded and print its value as JSON.
                      Can be given several times. Promises are waited for.
  --headless          Only load the page and print what it tells
  --wait MS           Let the page go on for some time before that
  --timeout SECONDS   Do not wait longer than this for the page [30]
  --time              Print how long everything takes

For all pages:
  --size WxH          The size in CSS pixels [1024x768]
  --scale S           Pixels of the screen for each CSS pixel
  --dark              Prefer dark colours
  --reduced-motion    Prefer less motion
  --touch             The user has fingers rather than a mouse
  --lang TAG          The language of the user, such as de-CH
  --timezone NAME     Such as Europe/Berlin
  --font NAME=FILE    Another font. Can be given several times
  --storage FILE      Where localStorage is kept
  --memory MB         How much memory scripts can use
  --transparent       No white behind the page
  --fullscreen        Use the whole screen
  --downloads FOLDER  Where to put files that a page gives to the user

  --help, --version
";

pub struct Args {
    pub page: String,
    pub screenshot: Option<PathBuf>,
    pub full: bool,
    pub eval: Vec<String>,
    pub headless: bool,
    pub wait: Duration,
    pub timeout: Duration,
    pub time: bool,
    pub size: (u32, u32),
    pub scale: Option<f32>,
    pub dark: bool,
    pub reduced_motion: bool,
    pub touch: bool,
    pub lang: Option<String>,
    pub timezone: Option<String>,
    pub fonts: Vec<(String, PathBuf)>,
    pub storage: Option<PathBuf>,
    pub memory: Option<usize>,
    pub transparent: bool,
    pub fullscreen: bool,
    pub downloads: Option<PathBuf>,
}

pub enum Parsed {
    Run(Box<Args>),
    /// Print this and stop.
    Tell(String),
}

pub fn parse(all: impl Iterator<Item = OsString>) -> Result<Parsed, String> {
    let mut a = Args {
        page: String::new(),
        screenshot: None,
        full: false,
        eval: Vec::new(),
        headless: false,
        wait: Duration::ZERO,
        timeout: Duration::from_secs(30),
        time: false,
        size: (1024, 768),
        scale: None,
        dark: false,
        reduced_motion: false,
        touch: false,
        lang: None,
        timezone: None,
        fonts: Vec::new(),
        storage: None,
        memory: None,
        transparent: false,
        fullscreen: false,
        downloads: None,
    };
    let mut pages = Vec::new();
    let mut all = all.map(|a| a.into_string().map_err(|a| format!("{} is not valid text", a.display())));
    while let Some(arg) = all.next().transpose()? {
        // Both `--size 1x1` and `--size=1x1`.
        let (name, value) = match arg.split_once('=').filter(|_| arg.starts_with("--")) {
            Some((n, v)) => (n.to_string(), Some(v.to_string())),
            None => (arg, None),
        };
        let mut used = false;
        let mut value_of = || -> Result<String, String> {
            used = true;
            match &value {
                Some(v) => Ok(v.clone()),
                None => all.next().transpose()?.ok_or_else(|| format!("{name} needs a value")),
            }
        };
        fn number<T: std::str::FromStr>(name: &str, s: &str) -> Result<T, String> {
            s.parse().map_err(|_| format!("{name}: \"{s}\" is not a valid number"))
        }
        match &name[..] {
            "--help" | "-h" => return Ok(Parsed::Tell(USAGE.into())),
            "--version" | "-V" => return Ok(Parsed::Tell(format!("tb {}\n", env!("CARGO_PKG_VERSION")))),
            "--screenshot" => a.screenshot = Some(value_of()?.into()),
            "--full" => a.full = true,
            "--eval" => a.eval.push(value_of()?),
            "--headless" => a.headless = true,
            "--wait" => a.wait = Duration::from_millis(number(&name, &value_of()?)?),
            "--timeout" => a.timeout = Duration::from_secs(number(&name, &value_of()?)?),
            "--time" => a.time = true,
            "--size" => {
                let v = value_of()?;
                let (w, h) = v.split_once('x').ok_or_else(|| format!("--size: \"{v}\" should be like 800x600"))?;
                a.size = (number(&name, w)?, number(&name, h)?);
                if !(1..=16384).contains(&a.size.0) || !(1..=16384).contains(&a.size.1) {
                    return Err(format!("--size: {v} is not possible"));
                }
            }
            "--scale" => {
                let s: f32 = number(&name, &value_of()?)?;
                if !(0.1..=16.0).contains(&s) {
                    return Err(format!("--scale: {s} is not possible"));
                }
                a.scale = Some(s);
            }
            "--dark" => a.dark = true,
            "--reduced-motion" => a.reduced_motion = true,
            "--touch" => a.touch = true,
            "--lang" => a.lang = Some(value_of()?),
            "--timezone" => a.timezone = Some(value_of()?),
            "--font" => {
                let v = value_of()?;
                let (family, file) = v.split_once('=').ok_or_else(|| format!("--font: \"{v}\" should be NAME=FILE"))?;
                a.fonts.push((family.into(), file.into()));
            }
            "--storage" => a.storage = Some(value_of()?.into()),
            "--memory" => a.memory = Some(number::<usize>(&name, &value_of()?)?.saturating_mul(1 << 20)),
            "--transparent" => a.transparent = true,
            "--fullscreen" => a.fullscreen = true,
            "--downloads" => a.downloads = Some(value_of()?.into()),
            n if n.starts_with('-') && n != "-" => return Err(format!("{n} is not known; see tb --help")),
            _ => {
                used = true;
                pages.push(value.as_ref().map_or_else(|| name.clone(), |v| format!("{name}={v}")));
            }
        }
        if value.is_some() && !used {
            return Err(format!("{name} does not have a value"));
        }
    }
    match &pages[..] {
        [page] if !page.is_empty() => a.page = page.clone(),
        [] | [_] => return Err("There is no page to show; see tb --help".into()),
        _ => return Err("There can only be one page; see tb --help".into()),
    }
    Ok(Parsed::Run(Box::new(a)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(line: &str) -> Result<Args, String> {
        match parse(line.split(' ').map(OsString::from))? {
            Parsed::Run(a) => Ok(*a),
            Parsed::Tell(t) => Err(t),
        }
    }

    #[test]
    fn arguments() {
        let a = run("--size 20x30 --scale=2 --font X=a=b.ttf --eval 1+1 --eval=a=1 http://x/?a=b").unwrap();
        assert_eq!((a.size, a.scale, &a.page[..]), ((20, 30), Some(2.0), "http://x/?a=b"));
        assert_eq!(
            (&a.eval[..], &a.fonts[..]),
            (&["1+1".into(), "a=1".into()][..], &[("X".into(), "a=b.ttf".into())][..])
        );
        for wrong in ["", "a b", "--dark=1 a", "--what a", "a --size", "--size 3 a", "--size 0x3 a", "--scale nan a"] {
            assert!(run(wrong).is_err(), "{wrong}");
        }
        assert!(run("--help").is_err_and(|t| t == USAGE));
        assert_eq!(run("-").unwrap().page, "-");
    }
}
