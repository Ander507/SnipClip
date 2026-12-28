//! Which clipboard contents SnipClip must not keep.
//!
//! Apps mark sensitive copies with well-known clipboard formats, and Windows' own history and
//! Ditto honour them. Password managers that set none of them are covered by name.

/// Present at all = keep this out of clipboard tools.
pub const EXCLUDE_FORMATS: &[&str] = &[
    "ExcludeClipboardContentFromMonitorProcessing",
    "Clipboard Viewer Ignore",
];
/// A DWORD; 0 = keep this out of the clipboard history.
pub const HISTORY_FORMAT: &str = "CanIncludeInClipboardHistory";

const PASSWORD_MANAGERS: &[&str] = &[
    "1password.exe",
    "bitwarden.exe",
    "dashlane.exe",
    "enpass.exe",
    "keepass.exe",
    "keepassxc.exe",
    "keeperpasswordmanager.exe",
    "lastpass.exe",
    "nordpass.exe",
    "protonpass.exe",
    "roboform.exe",
];

const SECRET_WORDS: &[&str] = &[
    "adgangskode", "api key", "apikey", "contraseña", "kodeord", "lösenord", "mot de passe",
    "passcode", "passord", "passphrase", "password", "passwort", "private key", "secret", "token",
];

/// `has` tells whether a format is present, `history` reads the DWORD of [`HISTORY_FORMAT`].
pub fn marked_private(has: impl Fn(&str) -> bool, history: impl FnOnce() -> Option<u32>) -> bool {
    if EXCLUDE_FORMATS.iter().any(|f| has(f)) {
        return true;
    }
    // A flag we cannot read still means the app had something to say about history: keep it out.
    has(HISTORY_FORMAT) && history().unwrap_or(0) == 0
}

pub fn is_password_manager(process: &str) -> bool {
    crate::clipboard::process_is_ignored(
        process,
        &PASSWORD_MANAGERS.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
    )
}

/// Text that could be a password, key, code, number or address. Used before text is sent to an
/// online service, so it errs on the side of refusing.
pub fn looks_sensitive(text: &str) -> bool {
    let lower = text.to_lowercase();
    if SECRET_WORDS.iter().any(|w| lower.contains(w)) {
        return true;
    }
    if text.chars().filter(char::is_ascii_digit).count() >= 5 {
        return true;
    }
    let words: Vec<&str> = text
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| c.is_ascii_punctuation()))
        .filter(|w| !w.is_empty())
        .collect();
    // A lone "word" with symbols or random capitals is far more likely a key than language.
    let alone = words.len() == 1;
    words.iter().any(|w| {
        let digit = w.chars().any(|c| c.is_ascii_digit());
        let letter = w.chars().any(|c| c.is_ascii_alphabetic());
        w.contains('@')
            || (digit && letter && w.len() >= 6)
            || (w.contains('_') && w.len() >= 8)
            || (alone
                && w.is_ascii()
                && (w.chars().any(|c| !c.is_ascii_alphabetic()) || mixed_case(w)))
    })
}

/// Capitals after the first letter in a word that is not all capitals.
fn mixed_case(word: &str) -> bool {
    word.chars().skip(1).any(|c| c.is_uppercase()) && word.chars().any(|c| c.is_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_marked_do_not_record_are_private() {
        for format in EXCLUDE_FORMATS {
            assert!(marked_private(|f| f == *format, || None), "{format}");
        }
    }

    #[test]
    fn history_flag_is_private_only_when_zero() {
        assert!(marked_private(|f| f == HISTORY_FORMAT, || Some(0)));
        assert!(!marked_private(|f| f == HISTORY_FORMAT, || Some(1)));
        assert!(!marked_private(|_| false, || None));
    }

    #[test]
    fn an_unreadable_history_flag_is_private() {
        assert!(marked_private(|f| f == HISTORY_FORMAT, || None));
    }

    #[test]
    fn password_managers_are_recognised_by_process() {
        for app in ["1Password.exe", "bitwarden.exe", "KeePassXC.exe", "keepass.exe"] {
            assert!(is_password_manager(app), "{app}");
        }
        for app in ["chrome.exe", "Code.exe", "notepad.exe"] {
            assert!(!is_password_manager(app), "{app}");
        }
    }

    #[test]
    fn secrets_are_never_offered_for_translation() {
        for secret in [
            "hunter2hunter2",
            "Tr0ub4dor&3",
            "correct-horse-battery-staple",
            "xKdPqRzWmN",
            "my password is swordfish",
            "min adgangskode er sommer",
            "Your code is 493021",
            "4111 1111 1111 1111",
            "write to someone@example.com please",
            "ghp_abcdefghijklmnop",
            "-----BEGIN OPENSSH PRIVATE KEY-----",
        ] {
            assert!(looks_sensitive(secret), "{secret}");
        }
    }

    #[test]
    fn ordinary_sentences_may_be_translated() {
        for text in [
            "Hvordan har du det i dag?",
            "Guten Morgen",
            "Hello",
            "The meeting starts at 10 and ends at 11.",
            "Je n'ai pas compris, peux-tu répéter ?",
            "こんにちは、元気ですか",
        ] {
            assert!(!looks_sensitive(text), "{text}");
        }
    }
}
