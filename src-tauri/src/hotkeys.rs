use crate::db::AppSettings;
use parking_lot::Mutex;
use std::str::FromStr;
use std::sync::Arc;
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

pub struct HotkeyState {
    pub clipboard: Mutex<String>,
    pub snip: Mutex<String>,
    pub record: Mutex<String>,
    pub dock: Mutex<String>,
    pub snip_delay_enabled: Mutex<bool>,
    pub snip_delay_ms: Mutex<u32>,
    /// Instant-replay save hotkey; None while replay is disabled.
    pub replay: Mutex<Option<String>>,
    pub palette: Mutex<String>,
}

fn replay_hotkey_of(settings: &AppSettings) -> Option<String> {
    settings
        .replay_enabled
        .then(|| settings.replay_hotkey.clone())
}

impl HotkeyState {
    pub fn from_settings(settings: &AppSettings) -> Self {
        Self {
            clipboard: Mutex::new(settings.hotkey_clipboard.clone()),
            snip: Mutex::new(settings.hotkey_snip.clone()),
            record: Mutex::new(settings.hotkey_record.clone()),
            dock: Mutex::new(settings.hotkey_dock.clone()),
            snip_delay_enabled: Mutex::new(settings.snip_delay_enabled),
            snip_delay_ms: Mutex::new(settings.snip_delay_ms),
            replay: Mutex::new(replay_hotkey_of(settings)),
            palette: Mutex::new(settings.hotkey_palette.clone()),
        }
    }
}

pub fn parse_hotkey(s: &str) -> Result<Shortcut, String> {
    let normalized = normalize_accelerator(s);
    Shortcut::from_str(&normalized).map_err(|e| format!("invalid hotkey '{s}': {e}"))
}

/// Normalize UI / stored accelerators into a form the plugin accepts.
pub fn normalize_accelerator(s: &str) -> String {
    s.split('+')
        .map(|part| {
            let p = part.trim();
            match p.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "controlleft" | "controlright" => "Control".to_string(),
                "cmd" | "command" | "meta" | "super" | "cmdorctrl" | "commandorcontrol" => {
                    "CommandOrControl".to_string()
                }
                "alt" | "option" | "altleft" | "altright" => "Alt".to_string(),
                "shift" | "shiftleft" | "shiftright" => "Shift".to_string(),
                other => {
                    if other.len() == 1 {
                        other.to_ascii_uppercase()
                    } else if other.starts_with('f')
                        && other.len() > 1
                        && other[1..].chars().all(|c| c.is_ascii_digit())
                    {
                        let mut chars = other.chars();
                        let first = chars.next().unwrap().to_ascii_uppercase();
                        format!("{first}{}", chars.as_str())
                    } else {
                        let mut c = other.chars();
                        match c.next() {
                            Some(f) => format!("{}{}", f.to_ascii_uppercase(), c.as_str()),
                            None => String::new(),
                        }
                    }
                }
            }
        })
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("+")
}

// allowing custom obscure hotkeys so web apps don't intercept our printscreen presses
pub fn is_intercepted_snip_hotkey(s: &str) -> bool {
    let n = normalize_accelerator(s).to_ascii_lowercase();
    n.contains("printscreen")
        || n.contains("print screen")
        || n.contains("snapshot")
        || n.contains("prtsc")
        || n == "f13"
}

/// An accelerator split into modifier flags and its non-modifier key(s).
#[derive(Debug, Default, PartialEq, Eq)]
struct AcceleratorParts {
    ctrl: bool,
    alt: bool,
    shift: bool,
    win: bool,
    keys: Vec<String>,
}

fn split_accelerator(s: &str) -> AcceleratorParts {
    let mut parts = AcceleratorParts::default();
    for part in normalize_accelerator(s).split('+') {
        match part {
            // normalize_accelerator maps Cmd/Super/Meta to CommandOrControl, which the plugin
            // resolves to Control on Windows/Linux, so treat it as Control everywhere.
            "Control" | "CommandOrControl" => parts.ctrl = true,
            "Alt" => parts.alt = true,
            "Shift" => parts.shift = true,
            "Win" | "Windows" => parts.win = true,
            "" => {}
            "Esc" => parts.keys.push("Escape".into()),
            "Return" => parts.keys.push("Enter".into()),
            "Del" => parts.keys.push("Delete".into()),
            other => parts.keys.push(other.to_string()),
        }
    }
    parts
}

/// Case-insensitive, modifier-order-independent form used for every comparison
/// (e.g. "shift+Alt+z" and "Alt+Shift+Z" both become "Alt+Shift+Z").
pub fn canonical_accelerator(s: &str) -> String {
    let p = split_accelerator(s);
    let mut out: Vec<String> = Vec::new();
    if p.ctrl {
        out.push("Control".into());
    }
    if p.alt {
        out.push("Alt".into());
    }
    if p.shift {
        out.push("Shift".into());
    }
    if p.win {
        out.push("Win".into());
    }
    out.extend(p.keys);
    out.join("+")
}

fn display_accelerator(canonical: &str) -> String {
    canonical.replace("Control", "Ctrl")
}

/// Combos that would break the OS or every editor if grabbed globally (canonical form).
const RESERVED_HOTKEYS: &[&str] = &[
    "Control+C",
    "Control+V",
    "Control+X",
    "Control+Z",
    "Control+Y",
    "Control+A",
    "Control+S",
    "Alt+F4",
    "Alt+Tab",
    "Control+Alt+Delete",
    "Alt+Space",
];

/// True for a normalized "F1".."F24" key name.
fn is_function_key(key: &str) -> bool {
    key.strip_prefix('F')
        .and_then(|n| n.parse::<u8>().ok())
        .is_some_and(|n| (1..=24).contains(&n))
}

/// Validates any global hotkey: needs Ctrl/Alt/Win plus one real key, no Print Screen,
/// and not one of the OS/editor-critical combos.
pub fn validate_hotkey(s: &str) -> Result<(), String> {
    let parts = split_accelerator(s);
    if parts.keys.is_empty() {
        return Err("needs a key besides the modifiers, e.g. Ctrl+Shift+V".into());
    }
    if parts.keys.len() > 1 {
        return Err("can only have one non-modifier key".into());
    }
    if is_intercepted_snip_hotkey(s) {
        return Err(
            "Print Screen is often detected by apps like Snapchat. Use an obscure combo such as Ctrl+Alt+Q or Shift+F12.".into(),
        );
    }
    // Shift+F1..F24 is allowed on its own (stealth presets like Shift+F12); every other key
    // needs Ctrl, Alt or Win, and a function key with no modifier at all is still rejected.
    let shift_function_key = parts.shift && is_function_key(&parts.keys[0]);
    if !(parts.ctrl || parts.alt || parts.win || shift_function_key) {
        return Err(
            "must include Ctrl, Alt or Win (Shift alone only works with F1-F24)".into(),
        );
    }
    let canonical = canonical_accelerator(s);
    if RESERVED_HOTKEYS.contains(&canonical.as_str()) {
        return Err(format!(
            "{} is reserved by Windows or your editor and can't be a global hotkey",
            display_accelerator(&canonical)
        ));
    }
    Ok(())
}

/// One global hotkey: the action's user-facing name plus its raw accelerator string.
type Binding = (&'static str, String);

const LABEL_CLIPBOARD: &str = "Toggle UI";
const LABEL_SNIP: &str = "Screenshot snipper";
const LABEL_RECORD: &str = "Screen recorder";
const LABEL_DOCK: &str = "Clipboard popup";
const LABEL_PALETTE: &str = "Clipboard popup (second key)";
const LABEL_REPLAY: &str = "Instant replay";

/// Every hotkey that should be live; replay only when enabled (`replay` is None otherwise).
fn build_bindings(
    clipboard: &str,
    snip: &str,
    record: &str,
    dock: &str,
    palette: &str,
    replay: Option<&str>,
) -> Vec<Binding> {
    let mut v: Vec<Binding> = vec![
        (LABEL_CLIPBOARD, clipboard.to_string()),
        (LABEL_SNIP, snip.to_string()),
        (LABEL_RECORD, record.to_string()),
        (LABEL_DOCK, dock.to_string()),
        (LABEL_PALETTE, palette.to_string()),
    ];
    if let Some(r) = replay {
        v.push((LABEL_REPLAY, r.to_string()));
    }
    v
}

fn settings_bindings(settings: &AppSettings) -> Vec<Binding> {
    let mut bindings = build_bindings(
        &settings.hotkey_clipboard,
        &settings.hotkey_snip,
        &settings.hotkey_record,
        &settings.hotkey_dock,
        &settings.hotkey_palette,
        replay_hotkey_of(settings).as_deref(),
    );
    // these do nothing on other systems, so leave the keys to other apps
    if !cfg!(windows) {
        bindings.retain(|(label, _)| *label != LABEL_RECORD && *label != LABEL_REPLAY);
    }
    bindings
}

/// The first two bindings that resolve to the same key, as "A and B both use Alt+R".
fn check_unique(bindings: &[Binding]) -> Result<(), String> {
    for (i, (label_a, a)) in bindings.iter().enumerate() {
        let canon_a = canonical_accelerator(a);
        for (label_b, b) in bindings.iter().skip(i + 1) {
            if canon_a == canonical_accelerator(b) {
                return Err(format!(
                    "{label_a} and {label_b} both use {}",
                    display_accelerator(&canon_a)
                ));
            }
        }
    }
    Ok(())
}

/// Validates every active binding (format, rules, parseability) and uniqueness. Pure: no app needed.
fn validate_bindings(bindings: &[Binding]) -> Result<(), String> {
    for (label, accel) in bindings {
        validate_hotkey(accel).map_err(|e| format!("{label} hotkey: {e}"))?;
        parse_hotkey(accel).map_err(|e| format!("{label} hotkey: {e}"))?;
    }
    check_unique(bindings)
}

type Planned = (&'static str, String, Shortcut);

/// Best-effort plan: keep every binding that is valid and not a duplicate of an earlier one,
/// and describe each one that is dropped. Pure: no app needed.
fn plan_best_effort(bindings: &[Binding]) -> (Vec<Planned>, Vec<String>) {
    let mut planned: Vec<Planned> = Vec::new();
    let mut failures: Vec<String> = Vec::new();
    for (label, accel) in bindings {
        if let Err(e) = validate_hotkey(accel) {
            failures.push(format!("{label} hotkey skipped: {e}"));
            continue;
        }
        let shortcut = match parse_hotkey(accel) {
            Ok(s) => s,
            Err(e) => {
                failures.push(format!("{label} hotkey skipped: {e}"));
                continue;
            }
        };
        let canon = canonical_accelerator(accel);
        if let Some((earlier, _, _)) = planned
            .iter()
            .find(|(_, a, _)| canonical_accelerator(a) == canon)
        {
            failures.push(format!(
                "{earlier} and {label} both use {} - {label} was not registered",
                display_accelerator(&canon)
            ));
            continue;
        }
        planned.push((*label, accel.clone(), shortcut));
    }
    (planned, failures)
}

/// `_e` names the key in code, so it is only logged.
fn registration_error(label: &str, accel: &str, _e: impl std::fmt::Display) -> String {
    let key = display_accelerator(&canonical_accelerator(accel));
    format!("{key} ({label}) may be in use by another app")
}

/// Registers each planned shortcut, continuing past failures; returns one message per failure.
fn register_planned(app: &AppHandle, planned: &[Planned]) -> Vec<String> {
    let mut failures = Vec::new();
    for (label, accel, shortcut) in planned {
        if let Err(e) = app.global_shortcut().register(*shortcut) {
            eprintln!("{label} hotkey skipped: {e}");
            failures.push(registration_error(label, accel, e));
        }
    }
    failures
}

/// Startup path: registers whatever it can and reports (rather than aborts on) the rest, so one
/// bad or taken key never leaves the user with no hotkeys at all.
pub fn register_hotkeys(app: &AppHandle, settings: &AppSettings) -> Result<(), String> {
    let (planned, mut failures) = plan_best_effort(&settings_bindings(settings));
    failures.extend(register_planned(app, &planned));
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("; "))
    }
}

pub fn unregister_all(app: &AppHandle) -> Result<(), String> {
    app.global_shortcut()
        .unregister_all()
        .map_err(|e| e.to_string())
}

/// Turn on the hotkeys in `settings`. Invalid or duplicate keys are refused before anything
/// changes. A key another app holds only affects its own action: that action keeps its previous
/// key (written back to `settings`) or stays without one, and the returned messages say so.
pub fn apply_hotkeys(app: &AppHandle, settings: &mut AppSettings) -> Result<Vec<String>, String> {
    let new_bindings = settings_bindings(settings);
    validate_bindings(&new_bindings)?;

    let state = app.try_state::<Arc<HotkeyState>>();
    let previous: Vec<Binding> = state
        .as_ref()
        .map(|state| {
            build_bindings(
                &state.clipboard.lock(),
                &state.snip.lock(),
                &state.record.lock(),
                &state.dock.lock(),
                &state.palette.lock(),
                state.replay.lock().as_deref(),
            )
        })
        .unwrap_or_default();

    let _ = unregister_all(app);
    let settled = settle(&new_bindings, &previous, &mut |key| {
        app.global_shortcut()
            .register(parse_hotkey(key)?)
            .map_err(|e| e.to_string())
    });
    for (label, key) in settled.reverted {
        *match label {
            LABEL_CLIPBOARD => &mut settings.hotkey_clipboard,
            LABEL_SNIP => &mut settings.hotkey_snip,
            LABEL_RECORD => &mut settings.hotkey_record,
            LABEL_DOCK => &mut settings.hotkey_dock,
            LABEL_PALETTE => &mut settings.hotkey_palette,
            _ => &mut settings.replay_hotkey,
        } = key;
    }

    if let Some(state) = state {
        *state.clipboard.lock() = settings.hotkey_clipboard.clone();
        *state.snip.lock() = settings.hotkey_snip.clone();
        *state.record.lock() = settings.hotkey_record.clone();
        *state.dock.lock() = settings.hotkey_dock.clone();
        *state.palette.lock() = settings.hotkey_palette.clone();
        *state.snip_delay_enabled.lock() = settings.snip_delay_enabled;
        *state.snip_delay_ms.lock() = settings.snip_delay_ms;
        *state.replay.lock() = replay_hotkey_of(settings);
    }
    Ok(settled.warnings)
}

pub fn install_plugin(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    app.plugin(
        tauri_plugin_global_shortcut::Builder::new()
            .with_handler(move |app, shortcut, event| {
                if event.state() != ShortcutState::Pressed {
                    return;
                }

                let (clip_str, snip_str, record_str, dock_str, snip_delay_enabled, snip_delay_ms) =
                    if let Some(state) = app.try_state::<Arc<HotkeyState>>() {
                        (
                            state.clipboard.lock().clone(),
                            state.snip.lock().clone(),
                            state.record.lock().clone(),
                            state.dock.lock().clone(),
                            *state.snip_delay_enabled.lock(),
                            *state.snip_delay_ms.lock(),
                        )
                    } else {
                        let defaults = AppSettings::default();
                        (
                            defaults.hotkey_clipboard,
                            defaults.hotkey_snip,
                            defaults.hotkey_record,
                            defaults.hotkey_dock,
                            defaults.snip_delay_enabled,
                            defaults.snip_delay_ms,
                        )
                    };

                // A bad stored key only disables its own action, never the others.
                let clip = parse_hotkey(&clip_str).ok();
                let snip = parse_hotkey(&snip_str).ok();
                let record = parse_hotkey(&record_str).ok();
                let dock = parse_hotkey(&dock_str).ok();
                let replay = app
                    .try_state::<Arc<HotkeyState>>()
                    .and_then(|state| state.replay.lock().clone())
                    .and_then(|r| parse_hotkey(&r).ok());
                let palette = app
                    .try_state::<Arc<HotkeyState>>()
                    .and_then(|state| parse_hotkey(&state.palette.lock()).ok());

                if replay.as_ref().is_some_and(|r| *shortcut == *r) {
                    crate::commands::save_replay_in_background(app.clone());
                } else if clip.as_ref().is_some_and(|c| *shortcut == *c) {
                    let _ = crate::commands::toggle_main_window(app.clone());
                    crate::library_window::tell(app, "focus-search", serde_json::Value::Null);
                } else if snip.as_ref().is_some_and(|s| *shortcut == *s) {
                    if snip_delay_enabled && snip_delay_ms > 0 {
                        let _ = crate::commands::delayed_snip(app.clone(), snip_delay_ms);
                    } else {
                        crate::commands::begin_snip_in_background(app, None);
                    }
                } else if record.as_ref().is_some_and(|r| *shortcut == *r) {
                    crate::commands::begin_snip_in_background(app, Some("record".into()));
                } else if dock.as_ref().is_some_and(|d| *shortcut == *d) {
                    // Same floating Win+V-style clipboard panel as Alt+C
                    let _ = crate::command_palette::toggle_command_palette(app);
                } else if palette.as_ref().is_some_and(|p| *shortcut == *p) {
                    let _ = crate::command_palette::toggle_command_palette(app);
                }
            })
            .build(),
    )?;
    Ok(())
}

/// Install the shortcut plugin immediately, then register bindings on a background path.
pub fn bootstrap_nonblocking(app: &AppHandle, settings: &AppSettings) -> Result<(), String> {
    install_plugin(app).map_err(|e| e.to_string())?;
    let handle = app.clone();
    let settings = settings.clone();
    std::thread::spawn(move || {
        if let Err(e) = register_hotkeys(&handle, &settings) {
            eprintln!("hotkey registration skipped: {e}");
            crate::library_window::tell(&handle, "hotkey-conflict", serde_json::json!({ "message": e }));
        }
    });
    Ok(())
}

/// What became of the new hotkeys once each was tried.
#[derive(Debug, Default)]
struct Settled {
    /// Actions that kept their previous key, because the new one is taken.
    reverted: Vec<(&'static str, String)>,
    warnings: Vec<String>,
}

/// Turn on every key that can be, so one taken key never blocks the others.
fn settle(
    new: &[Binding],
    previous: &[Binding],
    register: &mut dyn FnMut(&str) -> Result<(), String>,
) -> Settled {
    let mut settled = Settled::default();
    let taken: Vec<&Binding> = new
        .iter()
        .filter(|(_, key)| register(key).is_err())
        .collect();
    for (label, key) in taken {
        let shown = display_accelerator(&canonical_accelerator(key));
        let old = previous
            .iter()
            .find(|(l, k)| l == label && canonical_accelerator(k) != canonical_accelerator(key))
            .filter(|(_, k)| register(k).is_ok());
        settled.warnings.push(match old {
            Some((_, old)) => {
                settled.reverted.push((*label, old.clone()));
                format!(
                    "{shown} is already used by another app, so {label} keeps {}",
                    display_accelerator(&canonical_accelerator(old))
                )
            }
            None => format!(
                "{label} is on, but its shortcut {shown} is already used by another app. Pick another one"
            ),
        });
    }
    settled
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_key_is_told_in_plain_words() {
        let error = "HotKey already registered: HotKey { mods: Modifiers(CONTROL | SHIFT), key: KeyV, id: 1 }";
        let told = registration_error("Toggle UI", "CommandOrControl+Shift+V", error);
        assert_eq!(told, "Ctrl+Shift+V (Toggle UI) may be in use by another app");
    }

    /// Registers like Windows does: a key another app holds is refused.
    fn settle_with_taken(new: &[Binding], old: &[Binding], taken: &str) -> (Settled, Vec<String>) {
        let mut live = Vec::new();
        let settled = settle(new, old, &mut |key| {
            if key == taken {
                return Err("already registered".into());
            }
            live.push(key.to_string());
            Ok(())
        });
        (settled, live)
    }

    #[test]
    fn a_taken_replay_key_does_not_block_the_other_keys() {
        let old = [b(LABEL_SNIP, "Alt+Z")];
        let new = [b(LABEL_REPLAY, "Alt+F10"), b(LABEL_SNIP, "Alt+Q")];
        let (settled, live) = settle_with_taken(&new, &old, "Alt+F10");
        assert_eq!(live, ["Alt+Q"]);
        assert!(settled.reverted.is_empty(), "{settled:?}");
        assert_eq!(settled.warnings.len(), 1);
        assert!(settled.warnings[0].contains("Instant replay") && settled.warnings[0].contains("Alt+F10"));
    }

    #[test]
    fn an_action_keeps_its_old_key_when_the_new_one_is_taken() {
        let old = [b(LABEL_SNIP, "Alt+Z"), b(LABEL_RECORD, "Alt+R")];
        let new = [b(LABEL_SNIP, "Alt+Q"), b(LABEL_RECORD, "Alt+R")];
        let (settled, live) = settle_with_taken(&new, &old, "Alt+Q");
        assert_eq!(live, ["Alt+R", "Alt+Z"]);
        assert_eq!(settled.reverted, [(LABEL_SNIP, "Alt+Z".to_string())]);
        assert!(settled.warnings[0].contains("Alt+Z"), "{settled:?}");
    }

    #[test]
    fn the_popup_key_can_be_changed() {
        let mut s = AppSettings::default();
        assert_eq!(s.hotkey_palette, "Alt+C");
        s.hotkey_palette = "Alt+X".into();
        assert!(settings_bindings(&s).contains(&b(LABEL_PALETTE, "Alt+X")));
        s.hotkey_palette = "Shift+X".into();
        assert!(validate_bindings(&settings_bindings(&s)).is_err());
    }

    fn b(label: &'static str, accel: &str) -> Binding {
        (label, accel.to_string())
    }

    #[test]
    fn validator_accepts_normal_combos() {
        for ok in ["Ctrl+Shift+V", "Alt+Z", "Control+Alt+F10", "Alt+Shift+V", "Win+V"] {
            assert!(validate_hotkey(ok).is_ok(), "{ok} should be accepted");
        }
    }

    #[test]
    fn validator_rejects_missing_modifier_or_key() {
        for bad in ["A", "Shift+A", "Ctrl+Shift", "Ctrl", "F5", "Shift+F25", ""] {
            assert!(validate_hotkey(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn validator_allows_shift_with_function_keys() {
        for ok in ["Shift+F12", "shift+f1", "Shift+F24"] {
            assert!(validate_hotkey(ok).is_ok(), "{ok} should be accepted");
        }
        assert!(validate_hotkey("Shift+A").is_err());
        assert!(validate_hotkey("F5").is_err());
    }

    #[test]
    fn validator_rejects_reserved_combos_in_any_case_or_order() {
        for bad in [
            "Ctrl+C",
            "ctrl+v",
            "Control+X",
            "ctrl+z",
            "Ctrl+Y",
            "Ctrl+A",
            "Ctrl+S",
            "alt+f4",
            "Alt+Tab",
            "Alt+Control+Delete",
            "alt+space",
        ] {
            assert!(validate_hotkey(bad).is_err(), "{bad} should be rejected");
        }
        // Near misses stay allowed.
        assert!(validate_hotkey("Ctrl+Shift+S").is_ok());
        assert!(validate_hotkey("Ctrl+Alt+C").is_ok());
    }

    #[test]
    fn validator_keeps_print_screen_rule() {
        let e = validate_hotkey("Ctrl+PrintScreen").unwrap_err();
        assert!(e.contains("Print Screen"), "{e}");
    }

    #[test]
    fn canonical_ignores_case_and_modifier_order() {
        assert_eq!(
            canonical_accelerator("shift+Alt+z"),
            canonical_accelerator("ALT+SHIFT+Z")
        );
        assert_eq!(
            canonical_accelerator("Ctrl+Alt+Q"),
            canonical_accelerator("CommandOrControl+alt+q")
        );
    }

    #[test]
    fn uniqueness_names_both_actions_across_case_and_order() {
        let e = check_unique(&[
            b("Screen recorder", "Alt+Shift+Z"),
            b("Toggle UI", "Control+Shift+V"),
            b("Instant replay", "shift+ALT+z"),
        ])
        .unwrap_err();
        assert_eq!(e, "Screen recorder and Instant replay both use Alt+Shift+Z");
        assert!(check_unique(&[b("A", "Alt+Z"), b("B", "Alt+X")]).is_ok());
    }

    #[test]
    fn bindings_include_replay_only_when_enabled() {
        let mut s = AppSettings::default();
        s.replay_enabled = false;
        let labels: Vec<_> = settings_bindings(&s).iter().map(|b| b.0).collect();
        assert!(!labels.contains(&LABEL_REPLAY));
        assert!(labels.contains(&LABEL_DOCK) && labels.contains(&LABEL_PALETTE));

        s.replay_enabled = true;
        let labels: Vec<_> = settings_bindings(&s).iter().map(|b| b.0).collect();
        assert_eq!(labels.contains(&LABEL_REPLAY), cfg!(windows));
        assert_eq!(labels.contains(&LABEL_RECORD), cfg!(windows));
    }

    #[test]
    fn default_settings_validate() {
        let mut s = AppSettings::default();
        s.replay_enabled = true;
        assert_eq!(validate_bindings(&settings_bindings(&s)), Ok(()));
    }

    #[test]
    fn validation_catches_dock_replay_and_palette_conflicts() {
        let mut s = AppSettings::default();
        s.replay_enabled = true;
        s.replay_hotkey = s.hotkey_record.clone();
        if cfg!(windows) {
            let e = validate_bindings(&settings_bindings(&s)).unwrap_err();
            assert!(e.contains("Screen recorder") && e.contains("Instant replay"), "{e}");
        }

        // Same clash is ignored while replay is disabled.
        s.replay_enabled = false;
        assert!(validate_bindings(&settings_bindings(&s)).is_ok());

        let mut s = AppSettings::default();
        s.hotkey_dock = s.hotkey_snip.to_lowercase();
        let e = validate_bindings(&settings_bindings(&s)).unwrap_err();
        assert!(e.contains("Screenshot snipper") && e.contains("Clipboard popup"), "{e}");

        let mut s = AppSettings::default();
        s.hotkey_clipboard = "alt+c".into();
        let e = validate_bindings(&settings_bindings(&s)).unwrap_err();
        assert!(e.contains("Toggle UI") && e.contains("second key"), "{e}");
    }

    #[test]
    fn validation_error_names_the_action() {
        let mut s = AppSettings::default();
        s.hotkey_dock = "Shift+D".into();
        let e = validate_bindings(&settings_bindings(&s)).unwrap_err();
        assert!(e.starts_with("Clipboard popup hotkey:"), "{e}");
    }

    #[test]
    fn best_effort_plan_skips_bad_and_duplicate_keys_but_keeps_the_rest() {
        let (planned, failures) = plan_best_effort(&[
            b("Toggle UI", "Control+Shift+V"),
            b("Screenshot snipper", "Alt+Z"),
            b("Screen recorder", "alt+z"),
            b("Clipboard popup", "Shift+D"),
            b("Command palette", "Alt+C"),
        ]);
        let kept: Vec<_> = planned.iter().map(|p| p.0).collect();
        assert_eq!(kept, ["Toggle UI", "Screenshot snipper", "Command palette"]);
        assert_eq!(failures.len(), 2, "{failures:?}");
        assert!(failures[0].contains("Screenshot snipper and Screen recorder"));
        assert!(failures[1].contains("Clipboard popup"));
    }
}
