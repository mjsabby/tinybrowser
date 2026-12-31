//! Tells a window when it is time for the next picture.

use crate::sys;
use std::sync::mpsc::{Sender, channel};
use std::time::{Duration, Instant};

pub enum Tick {
    /// When the screen shows the next picture.
    Frame,
    After(Duration),
}

/// A thread that waits, because timers of the system are not precise enough. What is set last
/// counts.
pub struct Clock(Sender<Tick>);

impl Clock {
    /// `tell` is called on another thread each time.
    pub fn new(tell: impl Fn() + Send + 'static) -> Clock {
        let (to, from) = channel();
        std::thread::spawn(move || {
            const FRAME: Duration = Duration::from_micros(16_600);
            const STEP: Duration = Duration::from_millis(2);
            let mut last = Instant::now();
            while let Ok(mut t) = from.recv() {
                let mut start = Instant::now();
                if let Tick::Frame = t {
                    // SAFETY: There is nothing to take care of.
                    let ok = unsafe { sys::DwmFlush() } == 0;
                    if !ok || start.elapsed() < Duration::from_micros(500) {
                        // Without a screen or on other systems, it does not wait.
                        std::thread::sleep(FRAME.saturating_sub(last.elapsed()));
                    }
                    last = Instant::now();
                }
                while let Tick::After(d) = t {
                    let left = d.saturating_sub(start.elapsed());
                    if left.is_zero() {
                        break;
                    }
                    std::thread::sleep(left.min(STEP));
                    if let Ok(newer) = from.try_recv() {
                        (t, start) = (newer, Instant::now());
                    }
                }
                tell();
            }
        });
        Clock(to)
    }

    pub fn set(&self, t: Tick) {
        drop(self.0.send(t));
    }
}
