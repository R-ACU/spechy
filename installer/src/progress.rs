//! Honest progress for a silent NSIS run, which reports nothing itself. What we can see:
//! our own unpacking, Spechy closing (update), spechy.exe growing in the target folder,
//! uninstall.exe and the shortcuts being written, and the exit. Between those signals a slow
//! time curve keeps the number moving; it never passes the next real milestone, and only the
//! exit takes it to 100.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Stage {
    Checking,
    Closing,
    WebView2,
    Unpacking,
    Copying,
    Replacing,
    Registering,
    Shortcuts,
    Finishing,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Checking => "Checking",
            Stage::Closing => "Closing Spechy",
            Stage::WebView2 => "Installing WebView2",
            Stage::Unpacking => "Unpacking files",
            Stage::Copying => "Copying Spechy",
            Stage::Replacing => "Replacing Spechy",
            Stage::Registering => "Registering uninstaller",
            Stage::Shortcuts => "Creating shortcuts",
            Stage::Finishing => "Finishing",
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Signals {
    pub update: bool,
    /// Our own unpacking of the inner setup, 0..1.
    pub extract: f32,
    /// Seconds spent waiting for Spechy to close (update), None once that is over.
    pub closing: Option<f32>,
    /// Seconds since the inner setup started, None before.
    pub nsis: Option<f32>,
    /// Current size of spechy.exe once the inner setup has started rewriting it.
    pub exe_written: Option<u64>,
    pub expected_exe: u64,
    pub uninstaller: bool,
    pub shortcuts: bool,
    pub webview_missing: bool,
    /// The inner setup exited with 0 and our own steps are done.
    pub finished: bool,
}

/// Target progress 0..1 and the stage to show.
pub fn estimate(s: &Signals) -> (f32, Stage) {
    if s.finished {
        return (1.0, Stage::Finishing);
    }
    let start = if s.update { 0.12 } else { 0.06 };
    if let Some(c) = s.closing {
        return (0.12 * (c / 1.5).min(1.0), Stage::Closing);
    }
    let Some(t) = s.nsis else {
        return if s.update { (0.12, Stage::Closing) } else { (start * s.extract.clamp(0.0, 1.0), Stage::Checking) };
    };
    let waiting_for_webview = s.webview_missing && !s.update && s.exe_written.is_none();
    let tau = if waiting_for_webview { 25.0 } else { 2.0 };
    let tc = 1.0 - (-t / tau).exp();
    let mut p = start + (0.34 - start) * tc;
    let mut stage = if waiting_for_webview { Stage::WebView2 } else { Stage::Unpacking };
    if let Some(bytes) = s.exe_written {
        let f = if s.expected_exe > 0 { (bytes as f32 / s.expected_exe as f32).min(1.0) } else { 0.5 };
        let (lo, span) = if s.update { (0.40, 0.45) } else { (0.30, 0.48) };
        p = p.max(lo + span * f);
        stage = if s.update { Stage::Replacing } else { Stage::Copying };
    }
    if s.uninstaller {
        p = p.max(if s.update { 0.86 } else { 0.80 });
        stage = if s.update { Stage::Finishing } else { Stage::Registering };
    }
    if s.shortcuts && !s.update {
        p = p.max(0.88);
        stage = Stage::Shortcuts;
    }
    (p.min(0.94), stage)
}

/// The number on screen: eases toward the target, never goes back, and cannot sweep faster
/// than a calm rate, so a two-second install still reads as progress and not as a jump.
#[derive(Clone, Copy, Debug, Default)]
pub struct Display {
    pub value: f32,
}

impl Display {
    pub fn step(&mut self, target: f32, dt: f32) {
        let gap = target - self.value;
        if gap <= 0.0 {
            return;
        }
        if gap < 0.002 {
            self.value = target;
            return;
        }
        let rate = if target >= 1.0 { 1.3 } else { 0.8 };
        let eased = gap * (1.0 - (-dt * 5.0).exp());
        self.value += eased.max(0.05 * dt).min(rate * dt).min(gap);
    }

    pub fn complete(&self) -> bool {
        self.value >= 0.9999
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install() -> Signals {
        Signals { expected_exe: 8_500_000, ..Default::default() }
    }

    #[test]
    fn unpacking_our_payload_is_the_first_six_percent() {
        let mut s = install();
        s.extract = 0.5;
        assert_eq!(estimate(&s), (0.03, Stage::Checking));
    }

    #[test]
    fn time_alone_never_reaches_the_copy_milestone() {
        let mut s = install();
        s.nsis = Some(600.0);
        let (p, stage) = estimate(&s);
        assert!(p <= 0.34 + 1e-6, "{p}");
        assert_eq!(stage, Stage::Unpacking);
    }

    #[test]
    fn the_growing_exe_drives_the_copy_stage() {
        let mut s = install();
        s.nsis = Some(0.4);
        s.exe_written = Some(4_250_000);
        let (p, stage) = estimate(&s);
        assert!((p - 0.54).abs() < 1e-4, "{p}");
        assert_eq!(stage, Stage::Copying);
        s.uninstaller = true;
        assert_eq!(estimate(&s).1, Stage::Registering);
        s.shortcuts = true;
        assert_eq!(estimate(&s), (0.88, Stage::Shortcuts));
    }

    #[test]
    fn only_the_exit_reaches_one_hundred() {
        let mut s = install();
        s.nsis = Some(9.0);
        s.exe_written = Some(99_000_000);
        s.uninstaller = true;
        s.shortcuts = true;
        assert!(estimate(&s).0 < 1.0);
        s.finished = true;
        assert_eq!(estimate(&s), (1.0, Stage::Finishing));
    }

    #[test]
    fn missing_webview2_is_named_while_nsis_fetches_it() {
        let mut s = install();
        s.webview_missing = true;
        s.nsis = Some(3.0);
        assert_eq!(estimate(&s).1, Stage::WebView2);
        s.exe_written = Some(1);
        assert_eq!(estimate(&s).1, Stage::Copying);
    }

    #[test]
    fn update_closes_spechy_then_replaces_it() {
        let mut s = Signals { update: true, expected_exe: 100, ..Default::default() };
        s.closing = Some(0.75);
        assert_eq!(estimate(&s), (0.06, Stage::Closing));
        s.closing = None;
        s.nsis = Some(0.1);
        assert_eq!(estimate(&s).1, Stage::Unpacking);
        s.exe_written = Some(100);
        assert_eq!(estimate(&s), (0.85, Stage::Replacing));
        s.uninstaller = true;
        assert_eq!(estimate(&s).1, Stage::Finishing);
    }

    #[test]
    fn display_is_monotonic_calm_and_lands_on_one() {
        let mut d = Display::default();
        d.step(0.9, 0.016);
        assert!(d.value <= 0.8 * 0.016 + 1e-6, "{}", d.value);
        let mut last = d.value;
        for _ in 0..100 {
            d.step(0.5, 0.016);
            assert!(d.value >= last);
            last = d.value;
        }
        for _ in 0..200 {
            d.step(1.0, 0.016);
        }
        assert!(d.complete());
        assert_eq!(d.value, 1.0);
    }
}
