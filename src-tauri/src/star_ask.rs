//! The "Star on GitHub" line on Home after an in-app update. No reward of any kind: GitHub's
//! Acceptable Use Policy (section 4) forbids incentivized engagement such as stars for perks.
//!
//! Rule: at every start of a release build the running version is compared with
//! `Settings::last_run_version`. A different version means updated; a missing one counts as
//! updated only on an existing installation (onboarding done), so the first update that ships
//! this still asks, and a fresh install never does. An update marks its version pending: Home
//! shows the line until "Star on GitHub" (never again) or "Not now" (until the next update).
//! At most two updates ever ask. Debug builds never run the rule: they share settings.json with
//! the installed app and would use up its asks.

use crate::model::{Settings, StarAskState};

pub const MAX_ASKS: u32 = 2;

/// The ask after this start. `last_run` is the version stored before, `running` this one,
/// `existing` whether the installation was set up already (onboarding completed).
pub fn on_startup(state: &StarAskState, last_run: Option<&str>, running: &str, existing: bool) -> StarAskState {
    let updated = match last_run.map(str::trim).filter(|v| !v.is_empty()) {
        Some(before) => before != running,
        None => existing,
    };
    if !updated {
        return state.clone();
    }
    if state.ended || state.asked >= MAX_ASKS {
        // Never again; an old line that was never answered must not name an older version.
        return StarAskState { pending: None, ..state.clone() };
    }
    StarAskState { pending: Some(running.to_string()), asked: state.asked + 1, ended: false }
}

/// A click on the line: "Star on GitHub" ends it for good, "Not now" until the next update.
pub fn on_answer(state: &StarAskState, starred: bool) -> StarAskState {
    StarAskState { pending: None, ended: state.ended || starred, ..state.clone() }
}

/// Applies the rule to freshly loaded settings and stores the result (release builds only).
pub fn apply_startup(settings: Settings) -> Settings {
    if cfg!(debug_assertions) {
        return settings;
    }
    let running = env!("CARGO_PKG_VERSION");
    let star_ask = on_startup(&settings.star_ask, settings.last_run_version.as_deref(), running, settings.onboarded);
    if star_ask == settings.star_ask && settings.last_run_version.as_deref() == Some(running) {
        return settings;
    }
    if star_ask.pending.as_deref() == Some(running) && settings.star_ask.pending.as_deref() != Some(running) {
        log::info!("star line: updated to {running}, asking ({} of {MAX_ASKS})", star_ask.asked);
    }
    let next = Settings { star_ask, last_run_version: Some(running.to_string()), ..settings };
    if let Err(e) = crate::settings::save(&next) {
        log::warn!("star line: could not save: {e}");
    }
    next
}

/// "Star on GitHub" (`starred`) or "Not now" on the Home line.
#[tauri::command]
pub fn star_ask_answer(starred: bool) -> Result<(), String> {
    let mut settings = crate::settings::current();
    settings.star_ask = on_answer(&settings.star_ask, starred);
    crate::settings::save(&settings)?;
    if let Some(app) = crate::pipeline::app_handle() {
        use tauri::Emitter;
        let _ = app.emit(crate::model::EV_SETTINGS_CHANGED, &settings);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(pending: Option<&str>, asked: u32, ended: bool) -> StarAskState {
        StarAskState { pending: pending.map(String::from), asked, ended }
    }

    #[test]
    fn a_fresh_install_never_asks() {
        // No stored version and no finished onboarding: a new installation.
        assert_eq!(on_startup(&st(None, 0, false), None, "0.1.20", false), st(None, 0, false));
        // Its next start in the same version asks nothing either.
        assert_eq!(on_startup(&st(None, 0, false), Some("0.1.20"), "0.1.20", true), st(None, 0, false));
    }

    #[test]
    fn an_existing_install_without_a_stored_version_counts_as_updated() {
        // The first update that ships this feature: settings from 0.1.19, onboarding done.
        assert_eq!(on_startup(&st(None, 0, false), None, "0.1.20", true), st(Some("0.1.20"), 1, false));
        assert_eq!(on_startup(&st(None, 0, false), Some("  "), "0.1.20", true), st(Some("0.1.20"), 1, false), "blank = missing");
    }

    #[test]
    fn the_same_version_again_changes_nothing_and_a_pending_line_stays() {
        let pending = st(Some("0.1.20"), 1, false);
        assert_eq!(on_startup(&pending, Some("0.1.20"), "0.1.20", true), pending, "restart keeps it pending, not counted twice");
        assert_eq!(on_startup(&st(None, 1, false), Some("0.1.20"), "0.1.20", true), st(None, 1, false));
    }

    #[test]
    fn an_update_asks() {
        assert_eq!(on_startup(&st(None, 0, false), Some("0.1.19"), "0.1.20", true), st(Some("0.1.20"), 1, false));
    }

    #[test]
    fn not_now_waits_for_the_next_update() {
        let after_not_now = on_answer(&st(Some("0.1.20"), 1, false), false);
        assert_eq!(after_not_now, st(None, 1, false));
        assert_eq!(on_startup(&after_not_now, Some("0.1.20"), "0.1.20", true), after_not_now, "same version: quiet");
        assert_eq!(on_startup(&after_not_now, Some("0.1.20"), "0.1.21", true), st(Some("0.1.21"), 2, false), "next update asks");
    }

    #[test]
    fn at_most_two_updates_ever_ask() {
        let second = on_answer(&st(Some("0.1.21"), 2, false), false);
        assert_eq!(on_startup(&second, Some("0.1.21"), "0.1.22", true), st(None, 2, false));
        // Two updates without any answer: the old line goes, nothing new comes.
        assert_eq!(on_startup(&st(Some("0.1.21"), 2, false), Some("0.1.21"), "0.1.22", true), st(None, 2, false));
        // An unanswered first ask is replaced by the next update's (that is the second ask).
        assert_eq!(on_startup(&st(Some("0.1.20"), 1, false), Some("0.1.20"), "0.1.21", true), st(Some("0.1.21"), 2, false));
    }

    #[test]
    fn star_on_github_ends_it_forever() {
        let starred = on_answer(&st(Some("0.1.20"), 1, false), true);
        assert_eq!(starred, st(None, 1, true));
        for next in ["0.1.21", "0.2.0", "1.0.0"] {
            assert_eq!(on_startup(&starred, Some("0.1.20"), next, true), st(None, 1, true), "{next}");
        }
        // "Not now" after it never reopens anything.
        assert!(on_answer(&starred, false).ended);
    }
}
