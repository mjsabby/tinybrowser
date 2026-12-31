//! Values of the properties of animations and transitions.

use super::*;

/// How fast something changes over its time.
#[derive(Clone, Debug, PartialEq)]
pub enum Easing {
    Linear,
    Bezier([f32; 4]),
    /// The number of steps, whether there is one at the start and at the end.
    Steps(u32, bool, bool),
    /// Points between which it is linear.
    Points(Rc<[(f32, f32)]>),
}

impl Easing {
    pub const EASE: Easing = Easing::Bezier([0.25, 0.1, 0.25, 1.0]);
    const NAMES: &[(&str, Easing)] = &[
        ("linear", Easing::Linear),
        ("ease", Easing::EASE),
        ("ease-in", Easing::Bezier([0.42, 0.0, 1.0, 1.0])),
        ("ease-out", Easing::Bezier([0.0, 0.0, 0.58, 1.0])),
        ("ease-in-out", Easing::Bezier([0.42, 0.0, 0.58, 1.0])),
    ];

    /// The progress at a part `t` of the time. `before` is for the time before the start.
    pub fn at(&self, t: f32, before: bool) -> f32 {
        match self {
            Easing::Linear => t,
            Easing::Bezier(c) => bezier(*c, t),
            Easing::Steps(n, start, end) => {
                let scaled = t * *n as f32;
                let mut step = scaled.floor();
                if *start {
                    step += 1.0;
                }
                if before && scaled.fract() == 0.0 {
                    step -= 1.0;
                }
                let jumps = (*n + u32::from(*start) + u32::from(*end) - 1) as f32;
                if t >= 0.0 {
                    step = step.max(0.0);
                }
                if t <= 1.0 {
                    step = step.min(jumps);
                }
                step / jumps
            }
            Easing::Points(l) => {
                let i = l.partition_point(|p| p.0 <= t).clamp(1, l.len() - 1);
                let ((x0, y0), (x1, y1)) = (l[i - 1], l[i]);
                if x1 == x0 { y1 } else { y0 + (y1 - y0) * (t - x0) / (x1 - x0) }
            }
        }
    }

    fn steps(f: &mut Parser) -> Option<Easing> {
        let n = length::integer(f).filter(|n| *n > 0)? as u32;
        let (mut start, mut end) = (false, true);
        if f.comma() {
            (start, end) = match &*f.ident()?.to_ascii_lowercase() {
                "start" | "jump-start" => (true, false),
                "end" | "jump-end" => (false, true),
                "jump-both" => (true, true),
                "jump-none" if n > 1 => (false, false),
                _ => return None,
            };
        }
        Some(Easing::Steps(n, start, end))
    }

    fn points(f: &mut Parser) -> Option<Easing> {
        let mut points: Vec<(Option<f32>, f32)> = Vec::new();
        f.list(|p| {
            let before = length::percentage(p);
            let y = length::number(p)?;
            let x = before.or_else(|| length::percentage(p));
            points.push((x, y));
            // A second place makes a flat part.
            if x.is_some()
                && let Some(x) = length::percentage(p)
            {
                points.push((Some(x), y));
            }
            Some(())
        })?;
        let n = points.len();
        if n < 2 {
            return None;
        }
        // Missing places are spread evenly, and none goes back.
        points[0].0.get_or_insert(0.0);
        points[n - 1].0.get_or_insert(100.0);
        let mut max = f32::MIN;
        for x in points.iter_mut().filter_map(|p| p.0.as_mut()) {
            max = x.max(max);
            *x = max;
        }
        let mut out: Vec<(f32, f32)> = Vec::new();
        for i in 0..n {
            let x = points[i].0.unwrap_or_else(|| {
                let next = (i..n).find(|j| points[*j].0.is_some()).unwrap_or(n - 1);
                let (a, b) = (out[i - 1].0 * 100.0, points[next].0.unwrap_or(100.0));
                a + (b - a) / (next + 1 - i) as f32
            });
            out.push((x / 100.0, points[i].1));
        }
        Some(Easing::Points(out.into()))
    }
}

fn bezier([x1, y1, x2, y2]: [f32; 4], t: f32) -> f32 {
    let curve = |a: f32, b: f32, s: f32| {
        let u = 1.0 - s;
        3.0 * u * u * s * a + 3.0 * u * s * s * b + s * s * s
    };
    // Outside it goes on in the direction it has at the end.
    if t <= 0.0 {
        let slope = if x1 > 0.0 {
            y1 / x1
        } else if y1 == 0.0 && x2 > 0.0 {
            y2 / x2
        } else {
            0.0
        };
        return t * slope;
    }
    if t >= 1.0 {
        let slope = if x2 < 1.0 {
            (1.0 - y2) / (1.0 - x2)
        } else if y2 == 1.0 && x1 < 1.0 {
            (1.0 - y1) / (1.0 - x1)
        } else {
            0.0
        };
        return 1.0 + (t - 1.0) * slope;
    }
    // The place on the curve is found by halving.
    let (mut lo, mut hi) = (0.0f32, 1.0f32);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.0;
        if curve(x1, x2, mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    curve(y1, y2, (lo + hi) / 2.0)
}

impl InList for Easing {}
impl Css for Easing {
    fn parse(p: &mut Parser) -> Option<Self> {
        if let Some(n) = Easing::NAMES.iter().find(|n| p.word(n.0)) {
            return Some(n.1.clone());
        }
        if p.word("step-start") {
            return Some(Easing::Steps(1, true, false));
        }
        if p.word("step-end") {
            return Some(Easing::Steps(1, false, true));
        }
        let (name, mut f) = p.any_function()?;
        let f = &mut f;
        let easing = match &*name.to_ascii_lowercase() {
            "cubic-bezier" => {
                let v: [f32; 4] = f.list(length::number)?.try_into().ok()?;
                let inside = |x: f32| (0.0..=1.0).contains(&x);
                if !inside(v[0]) || !inside(v[2]) {
                    return None;
                }
                Easing::Bezier(v)
            }
            "steps" => Easing::steps(f)?,
            "linear" => Easing::points(f)?,
            _ => return None,
        };
        f.done(easing)
    }
    fn write(&self, out: &mut String) {
        if let Some(n) = Easing::NAMES.iter().find(|n| n.1 == *self) {
            return out.push_str(n.0);
        }
        out.push_str(&match self {
            Easing::Linear => String::new(),
            Easing::Bezier(v) => format!("cubic-bezier({})", v.each_ref().map(to_text).join(", ")),
            Easing::Steps(n, start, end) => {
                let kind = match (start, end) {
                    (true, false) => ", start",
                    (false, true) => "",
                    (true, true) => ", jump-both",
                    (false, false) => ", jump-none",
                };
                format!("steps({n}{kind})")
            }
            Easing::Points(l) => {
                let v: Vec<String> =
                    l.iter().map(|(x, y)| format!("{} {}%", to_text(y), to_text(&(x * 100.0)))).collect();
                format!("linear({})", v.join(", "))
            }
        });
    }
}

/// A number of seconds. `auto` is 0 where it is allowed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Seconds(pub f32);

impl InList for Seconds {}
impl Seconds {
    pub fn parse_duration(p: &mut Parser) -> Option<List<Seconds>> {
        let one = |p: &mut Parser| {
            if p.word("auto") { Some(Seconds(0.0)) } else { Seconds::parse(p).filter(|s| s.0 >= 0.0) }
        };
        p.list(one).map(Into::into)
    }
}
impl Css for Seconds {
    fn parse(p: &mut Parser) -> Option<Self> {
        length::time(p).map(Seconds)
    }
    fn write(&self, out: &mut String) {
        write_number(self.0, out);
        out.push('s');
    }
}

/// How often an animation runs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Iterations(pub f32);

impl InList for Iterations {}
impl Css for Iterations {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("infinite") { Some(Iterations(f32::INFINITY)) } else { length::positive_number(p).map(Iterations) }
    }
    fn write(&self, out: &mut String) {
        if self.0.is_infinite() { out.push_str("infinite") } else { write_number(self.0, out) }
    }
}

/// The name of an animation, empty for `none`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AnimationName(pub Rc<str>);

impl InList for AnimationName {}
impl Css for AnimationName {
    fn parse(p: &mut Parser) -> Option<Self> {
        if p.word("none") {
            return Some(AnimationName("".into()));
        }
        p.string_token().or_else(|| p.ident()).map(|s| AnimationName(s.into()))
    }
    fn write(&self, out: &mut String) {
        if self.0.is_empty() { out.push_str("none") } else { write_ident(&self.0, out) }
    }
}

/// What a transition applies to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransitionTarget {
    All,
    /// A property by its name, whether known or not.
    Name(Rc<str>),
}

impl InList for TransitionTarget {
    const CAN_BE_NONE: bool = true;
}
impl Css for TransitionTarget {
    fn parse(p: &mut Parser) -> Option<Self> {
        let w = p.ident()?;
        let custom = w.starts_with("--");
        let name = if custom { w.to_string() } else { w.to_ascii_lowercase() };
        match &*name {
            "all" => Some(TransitionTarget::All),
            "none" => None,
            _ => Some(TransitionTarget::Name(name.into())),
        }
    }
    fn write(&self, out: &mut String) {
        match self {
            TransitionTarget::All => out.push_str("all"),
            TransitionTarget::Name(n) => write_ident(n, out),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::same;
    use super::*;

    #[test]
    fn easing() {
        let e = |s| Easing::parse(&mut Parser::new(s)).unwrap();
        assert!((e("ease").at(0.5, false) - 0.8024).abs() < 1e-3);
        assert_eq!((e("ease-in").at(0.0, false), e("ease-in").at(1.0, false)), (0.0, 1.0));
        assert_eq!(e("steps(4)").at(0.3, false), 0.25);
        assert_eq!(e("steps(4, start)").at(0.3, false), 0.5);
        assert_eq!(e("steps(3, jump-none)").at(0.5, false), 0.5);
        assert_eq!(e("steps(2, jump-both)").at(0.5, false), 2.0 / 3.0);
        assert_eq!(e("linear(0, 0.5 20%, 1)").at(0.1, false), 0.25);
        assert!((e("linear(0, 1, 0)").at(0.75, false) - 0.5).abs() < 1e-6);
        same::<Easing>(&[
            ("cubic-bezier(0.25, 0.1, 0.25, 1)", "ease"),
            ("step-start", "steps(1, start)"),
            ("linear(0, 1)", "linear(0 0%, 1 100%)"),
            ("cubic-bezier(2, 0, 0, 0)", "invalid"),
        ]);
    }
}
