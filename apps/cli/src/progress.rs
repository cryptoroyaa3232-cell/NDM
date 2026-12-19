use std::io::Write;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Single-line progress meter on stderr, throttled so it never slows downloads.
pub struct Meter {
    last: Mutex<Instant>,
    quiet: bool,
}

impl Meter {
    pub fn new() -> Self {
        let quiet = !std::io::IsTerminal::is_terminal(&std::io::stderr());
        Self { last: Mutex::new(Instant::now() - Duration::from_secs(1)), quiet }
    }

    pub fn show(&self, label: &str, done: u64, total: Option<u64>) {
        if self.quiet {
            return;
        }
        let Ok(mut last) = self.last.lock() else { return };
        if last.elapsed() < Duration::from_millis(150) {
            return;
        }
        *last = Instant::now();
        let line = match total {
            Some(t) if t > 0 => {
                format!("{label} {:>5.1}%  {} / {}", done as f64 * 100.0 / t as f64, human(done), human(t))
            }
            _ => format!("{label} {}", human(done)),
        };
        eprint!("\r{line:<70}");
        let _ = std::io::stderr().flush();
    }

    /// Replaces the current line with a short status (terminals only).
    pub fn note(&self, text: &str) {
        if !self.quiet {
            eprint!("\r{text:<70}");
        }
    }

    pub fn finish(&self) {
        if !self.quiet {
            eprintln!();
        }
    }
}

pub fn human(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{bytes} B") } else { format!("{v:.1} {}", UNITS[i]) }
}

#[cfg(test)]
mod tests {
    use super::human;

    #[test]
    fn formats_sizes() {
        assert_eq!(human(0), "0 B");
        assert_eq!(human(1536), "1.5 KiB");
        assert_eq!(human(5 * 1024 * 1024), "5.0 MiB");
    }
}
