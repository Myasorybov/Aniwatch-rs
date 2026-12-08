use gpui::{Hsla, rgb};

/// Active UI theme mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ThemeMode {
    Dark = 0,
    Light = 1,
}

impl ThemeMode {
    #[must_use]
    pub const fn toggle(self) -> Self {
        match self {
            Self::Dark => Self::Light,
            Self::Light => Self::Dark,
        }
    }
}

/// Precomputed `Copy` color palette for zero-allocation `render()` calls.
#[derive(Clone, Copy, Debug)]
#[allow(dead_code)]
pub struct Theme {
    pub mode: ThemeMode,
    pub bg_app: Hsla,
    pub bg_sidebar: Hsla,
    pub bg_surface: Hsla,
    pub bg_surface_hover: Hsla,
    pub bg_elevated: Hsla,
    pub border: Hsla,
    pub text_primary: Hsla,
    pub text_secondary: Hsla,
    pub text_muted: Hsla,
    pub accent: Hsla,
    pub accent_muted: Hsla,
    pub status_online: Hsla,
    pub status_warn: Hsla,
    pub status_offline: Hsla,
    pub badge_bg: Hsla,
    pub placeholder: Hsla,
}

impl Theme {
    #[must_use]
    pub fn dark() -> Self {
        Self {
            mode: ThemeMode::Dark,
            bg_app: rgb(0x0F1117).into(),
            bg_sidebar: rgb(0x141720).into(),
            bg_surface: rgb(0x181C27).into(),
            bg_surface_hover: rgb(0x202534).into(),
            bg_elevated: rgb(0x222838).into(),
            border: rgb(0x2A3042).into(),
            text_primary: rgb(0xF1F5F9).into(),
            text_secondary: rgb(0x94A3B8).into(),
            text_muted: rgb(0x64748B).into(),
            accent: rgb(0x6366F1).into(),
            accent_muted: rgb(0x2E325C).into(),
            status_online: rgb(0x22C55E).into(),
            status_warn: rgb(0xF59E0B).into(),
            status_offline: rgb(0xEF4444).into(),
            badge_bg: rgb(0x1E293B).into(),
            placeholder: rgb(0x1E2230).into(),
        }
    }

    #[must_use]
    pub fn light() -> Self {
        Self {
            mode: ThemeMode::Light,
            bg_app: rgb(0xF8FAFC).into(),
            bg_sidebar: rgb(0xF1F5F9).into(),
            bg_surface: rgb(0xFFFFFF).into(),
            bg_surface_hover: rgb(0xF1F5F9).into(),
            bg_elevated: rgb(0xE2E8F0).into(),
            border: rgb(0xCBD5E1).into(),
            text_primary: rgb(0x0F172A).into(),
            text_secondary: rgb(0x475569).into(),
            text_muted: rgb(0x64748B).into(),
            accent: rgb(0x4F46E5).into(),
            accent_muted: rgb(0xE0E7FF).into(),
            status_online: rgb(0x16A34A).into(),
            status_warn: rgb(0xD97706).into(),
            status_offline: rgb(0xDC2626).into(),
            badge_bg: rgb(0xE2E8F0).into(),
            placeholder: rgb(0xE2E8F0).into(),
        }
    }

    #[must_use]
    pub fn for_mode(mode: ThemeMode) -> Self {
        match mode {
            ThemeMode::Dark => Self::dark(),
            ThemeMode::Light => Self::light(),
        }
    }
}

const _: () = assert!(std::mem::size_of::<Theme>() <= 320);
