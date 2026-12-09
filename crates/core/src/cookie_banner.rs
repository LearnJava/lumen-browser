//! PRISM-8: what the browser does with a cookie-consent banner on page load.
//!
//! The shim lives in `lumen-js` (`cookie_banner.rs`); the shell keeps the
//! user's choice in `settings.db` under `cookie_banner_mode` and hands the
//! mode down the page-load pipeline. This enum is the shared vocabulary —
//! it lives in `core` because both `lumen-js` and `lumen-shell` need it and
//! neither owns the other.

/// How a cookie-consent banner is handled after the page loads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[repr(u8)]
pub enum CookieBannerMode {
    /// Leave the banner alone — the site's own behaviour is what the user sees.
    Off,
    /// Click the banner's reject/decline button when one matches. Owner's
    /// decision 2026-12-09: this is the default.
    #[default]
    Reject,
    /// Click the banner's accept button.
    Accept,
}

impl CookieBannerMode {
    /// Stored-value form (the `cookie_banner_mode` settings key).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Reject => "reject",
            Self::Accept => "accept",
        }
    }

    /// Parses a stored settings value; anything unknown reads as the default
    /// ([`Self::Reject`]) so a hand-edited `settings.db` cannot silently
    /// switch the policy off.
    pub fn from_settings(value: &str) -> Self {
        match value {
            "off" => Self::Off,
            "accept" => Self::Accept,
            _ => Self::Reject,
        }
    }

    /// Next mode for Ctrl+Shift+K and the settings row: reject → accept → off → reject.
    pub const fn cycle(self) -> Self {
        match self {
            Self::Reject => Self::Accept,
            Self::Accept => Self::Off,
            Self::Off => Self::Reject,
        }
    }

    /// Russian label for the settings row and the shortcuts panel.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Off => "Ничего не делать",
            Self::Reject => "Отклонять",
            Self::Accept => "Принимать",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_reject_and_roundtrips_through_settings() {
        assert_eq!(CookieBannerMode::default(), CookieBannerMode::Reject);
        for mode in [CookieBannerMode::Off, CookieBannerMode::Reject, CookieBannerMode::Accept] {
            assert_eq!(CookieBannerMode::from_settings(mode.as_str()), mode);
        }
        assert_eq!(CookieBannerMode::from_settings("garbage"), CookieBannerMode::Reject);
    }

    #[test]
    fn cycle_visits_every_mode_and_returns() {
        let start = CookieBannerMode::default();
        let mut seen = vec![start];
        let mut mode = start;
        for _ in 0..3 {
            mode = mode.cycle();
            seen.push(mode);
        }
        assert_eq!(seen, vec![CookieBannerMode::Reject, CookieBannerMode::Accept, CookieBannerMode::Off, CookieBannerMode::Reject]);
    }
}
