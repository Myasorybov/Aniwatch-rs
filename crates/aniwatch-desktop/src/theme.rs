use aniwatch_types::ThemeSkin;
use gpui::{Hsla, rgb, rgba};

/// Precomputed `Copy` color palette matching Animori's `dark`, `light`, and `amoled` skins.
#[derive(Clone, Copy, Debug)]
#[allow(dead_code)]
pub struct Theme {
    pub skin: ThemeSkin,
    pub bg: Hsla,
    pub bg_2: Hsla,
    pub panel: Hsla,
    pub panel_2: Hsla,
    pub hover: Hsla,
    pub line: Hsla,
    pub line_soft: Hsla,
    pub text: Hsla,
    pub dim: Hsla,
    pub faint: Hsla,
    pub accent: Hsla,
    pub on_accent: Hsla,
    pub accent_soft: Hsla,
    pub accent_2: Hsla,
    pub sakura: Hsla,
    pub on_sakura: Hsla,
    pub good: Hsla,
    pub warn: Hsla,
    pub bad: Hsla,
    pub veil: Hsla,
    pub glass: Hsla,
    pub scrim: Hsla,
}

impl Theme {
    #[must_use]
    pub fn dark() -> Self {
        Self {
            skin: ThemeSkin::Dark,
            bg: rgb(0x070A10).into(),
            bg_2: rgb(0x0A0F18).into(),
            panel: rgb(0x10161F).into(),
            panel_2: rgb(0x141C27).into(),
            hover: rgb(0x1A2432).into(),
            line: rgb(0x1E2836).into(),
            line_soft: rgba(0xFFFFFF12).into(),
            text: rgb(0xE9EEF8).into(),
            dim: rgb(0x96A5BD).into(),
            faint: rgb(0x7486A1).into(),
            accent: rgb(0x58A6FF).into(),
            on_accent: rgb(0x07111F).into(),
            accent_soft: rgba(0x58A6FF24).into(),
            accent_2: rgb(0xA486FF).into(),
            sakura: rgb(0xF5B3C8).into(),
            on_sakura: rgb(0x0B1017).into(),
            good: rgb(0x3DDC97).into(),
            warn: rgb(0xFFC75A).into(),
            bad: rgb(0xFF7A7A).into(),
            veil: rgba(0x06090FC7).into(),
            glass: rgba(0x131A259E).into(),
            scrim: rgb(0x0A0C11).into(),
        }
    }

    #[must_use]
    pub fn light() -> Self {
        Self {
            skin: ThemeSkin::Light,
            bg: rgb(0xF2F5FB).into(),
            bg_2: rgb(0xE9EEF7).into(),
            panel: rgb(0xFFFFFF).into(),
            panel_2: rgb(0xF4F7FC).into(),
            hover: rgb(0xE6ECF7).into(),
            line: rgb(0xD8E0EE).into(),
            line_soft: rgba(0x1018281A).into(),
            text: rgb(0x101828).into(),
            dim: rgb(0x55637C).into(),
            faint: rgb(0x606B7C).into(),
            accent: rgb(0x2A60E5).into(),
            on_accent: rgb(0xFFFFFF).into(),
            accent_soft: rgba(0x2A60E51F).into(),
            accent_2: rgb(0x6D51E0).into(),
            sakura: rgb(0xF2A6BF).into(),
            on_sakura: rgb(0x0B1017).into(),
            good: rgb(0x0D784E).into(),
            warn: rgb(0x916018).into(),
            bad: rgb(0xBB3E3E).into(),
            veil: rgba(0x0C121EB8).into(),
            glass: rgba(0xFFFFFFB3).into(),
            scrim: rgb(0x0A0C11).into(),
        }
    }

    #[must_use]
    pub fn amoled() -> Self {
        Self {
            skin: ThemeSkin::Amoled,
            bg: rgb(0x000000).into(),
            bg_2: rgb(0x000000).into(),
            panel: rgb(0x000000).into(),
            panel_2: rgb(0x0B0E13).into(),
            hover: rgba(0xFFFFFF12).into(),
            line: rgba(0xFFFFFF29).into(),
            line_soft: rgba(0xFFFFFF14).into(),
            text: rgb(0xF1F5FC).into(),
            dim: rgb(0x94A3B8).into(),
            faint: rgb(0x64748B).into(),
            accent: rgb(0x58A6FF).into(),
            on_accent: rgb(0x07111F).into(),
            accent_soft: rgba(0x58A6FF24).into(),
            accent_2: rgb(0xA486FF).into(),
            sakura: rgb(0xF5B3C8).into(),
            on_sakura: rgb(0x0B1017).into(),
            good: rgb(0x3DDC97).into(),
            warn: rgb(0xFFC75A).into(),
            bad: rgb(0xFF7A7A).into(),
            veil: rgba(0x000000E6).into(),
            glass: rgba(0xFFFFFF09).into(),
            scrim: rgb(0x000000).into(),
        }
    }

    #[must_use]
    pub fn for_skin(skin: ThemeSkin) -> Self {
        match skin {
            ThemeSkin::Dark => Self::dark(),
            ThemeSkin::Light => Self::light(),
            ThemeSkin::Amoled => Self::amoled(),
        }
    }
}

const _: () = assert!(std::mem::size_of::<Theme>() <= 384);
