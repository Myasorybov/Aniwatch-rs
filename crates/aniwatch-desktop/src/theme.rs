use aniwatch_types::ThemeSkin;
use rust_glass::Painter;
use rust_glass::prelude::*;

/// Apple DESIGN.md spacing scale (8px base unit).
pub const SPACE_XXS: f32 = 4.0;
pub const SPACE_XS: f32 = 8.0;
pub const SPACE_SM: f32 = 12.0;
pub const SPACE_MD: f32 = 16.0;
pub const SPACE_LG: f32 = 24.0;
pub const SPACE_XL: f32 = 32.0;

/// Apple DESIGN.md border radii.
pub const RADIUS_XS: f32 = 5.0;
pub const RADIUS_SM: f32 = 8.0;
pub const RADIUS_MD: f32 = 11.0;
pub const RADIUS_CARD_ART: f32 = 14.0;
pub const RADIUS_LG: f32 = 18.0;

/// Precomputed `Copy` color palette following Apple `DESIGN.md` + `ThemeSkin`.
#[derive(Clone, Copy, Debug)]
pub struct ApplePalette {
    pub is_dark: bool,
    pub accent: Color,
    pub accent_focus: Color,
    pub link: Color,
    pub canvas: Color,
    pub canvas_alt: Color,
    pub tile_1: Color,
    pub tile_2: Color,
    pub tile_3: Color,
    pub surface_card: Color,
    pub surface_pearl: Color,
    pub ink: Color,
    pub ink_secondary: Color,
    pub ink_muted: Color,
    pub hairline: Color,
    pub divider_soft: Color,
    pub on_accent: Color,
    pub gold: Color,
    pub green: Color,
    pub orange: Color,
    pub red: Color,
    pub void_black: Color,
    pub shadow_product: Color,
}

impl ApplePalette {
    pub fn segmented<'a>(self, selected: &'a mut usize, labels: &'a [&'a str]) -> Segmented<'a> {
        Segmented::new(selected, labels)
            .track_color(self.tile_2)
            .thumb_color(if self.is_dark { self.accent } else { self.canvas })
    }

    #[must_use]
    pub const fn for_skin(skin: ThemeSkin) -> Self {
        let gold = Color::hex(0xF5B73B);
        let green = Color::hex(0x34C759);
        let orange = Color::hex(0xFF9500);
        let red = Color::hex(0xFF3B30);
        let void_black = Color::hex(0x000000);
        let shadow_product = Color::black(0.22);

        match skin {
            ThemeSkin::Light => Self {
                is_dark: false,
                accent: Color::hex(0x354BC2),
                accent_focus: Color::hex(0x4057D6),
                link: Color::hex(0x354BC2),
                canvas: Color::hex(0xFFFFFF),
                canvas_alt: Color::hex(0xF2F4FA),
                tile_1: Color::hex(0xFFFFFF),
                tile_2: Color::hex(0xF2F4FA),
                tile_3: Color::hex(0xF7F8FC),
                surface_card: Color::hex(0xFFFFFF),
                surface_pearl: Color::hex(0xF7F8FC),
                ink: Color::hex(0x191C2A),
                ink_secondary: Color::hex(0x373C50),
                ink_muted: Color::hex(0x606578),
                hairline: Color::hex(0xDCE0ED),
                divider_soft: Color::hex(0xE9EBF4),
                on_accent: Color::hex(0xFFFFFF),
                gold,
                green,
                orange,
                red,
                void_black,
                shadow_product,
            },
            ThemeSkin::Dark => Self {
                canvas: Color::hex(0x10121A),
                canvas_alt: Color::hex(0x151824),
                tile_1: Color::hex(0x191D29),
                tile_2: Color::hex(0x222736),
                tile_3: Color::hex(0x141721),
                surface_card: Color::hex(0x1B1F2C),
                surface_pearl: Color::hex(0x252A3A),
                ..Self::for_skin(ThemeSkin::Amoled)
            },
            ThemeSkin::Amoled => Self {
                is_dark: true,
                accent: Color::hex(0x4057D6),
                accent_focus: Color::hex(0x96AEFF),
                link: Color::hex(0x96AEFF),
                canvas: Color::hex(0x000000),
                canvas_alt: Color::hex(0x0A0A0C),
                tile_1: Color::hex(0x0D0D0F),
                tile_2: Color::hex(0x141416),
                tile_3: Color::hex(0x08080A),
                surface_card: Color::hex(0x111113),
                surface_pearl: Color::hex(0x1A1A1D),
                ink: Color::hex(0xFFFFFF),
                ink_secondary: Color::hex(0xD6DAE9),
                ink_muted: Color::hex(0xA4A9BC),
                hairline: Color::white(0.11),
                divider_soft: Color::white(0.06),
                on_accent: Color::hex(0xFFFFFF),
                gold,
                green,
                orange,
                red,
                void_black,
                shadow_product,
            },
        }
    }
}

/// Apple typography hierarchy (weights 400 and 600; 500 deliberately omitted per DESIGN.md).
pub struct AppleType;

impl AppleType {
    #[must_use]
    pub fn hero_display() -> TextStyle {
        TextStyle::new(42.0).weight(Weight::Semibold)
    }

    #[must_use]
    pub fn display_lg() -> TextStyle {
        TextStyle::new(34.0).weight(Weight::Semibold)
    }

    #[must_use]
    pub fn display_md() -> TextStyle {
        TextStyle::new(26.0).weight(Weight::Semibold)
    }

    #[must_use]
    pub fn tagline() -> TextStyle {
        TextStyle::new(21.0).weight(Weight::Semibold)
    }

    #[must_use]
    pub fn body_strong() -> TextStyle {
        TextStyle::new(17.0).weight(Weight::Semibold)
    }

    #[must_use]
    pub fn body() -> TextStyle {
        TextStyle::new(17.0).weight(Weight::Regular)
    }

    #[must_use]
    pub fn caption_strong() -> TextStyle {
        TextStyle::new(14.0).weight(Weight::Semibold)
    }

    #[must_use]
    pub fn caption() -> TextStyle {
        TextStyle::new(14.0).weight(Weight::Regular)
    }

    #[must_use]
    pub fn fine_print() -> TextStyle {
        TextStyle::new(12.0).weight(Weight::Regular)
    }
}

/// Applies Apple `DESIGN.md` + Liquid Glass parameters to `rust-glass` `Context::theme`.
pub fn apply_skin(skin: ThemeSkin, glass_tint: f32, reduce_transparency: bool, ctx: &mut Context) {
    let pal = ApplePalette::for_skin(skin);
    ctx.theme.dark = pal.is_dark;
    ctx.theme.accent = pal.accent;
    ctx.theme.glass_tint = glass_tint.clamp(0.0, 1.0);
    ctx.theme.reduce_transparency = reduce_transparency;
    ctx.theme.adaptive = true;
    ctx.theme.body_size = 15.0;
    ctx.theme.caption_size = 12.0;
    ctx.theme.title_size = 28.0;
    ctx.theme.control_height = 36.0;
    ctx.theme.spacing = 10.0;
}

/// Draws the single Apple product drop-shadow under photographic imagery (posters/banners).
pub fn draw_product_shadow(painter: &mut Painter<'_>, rect: Rect, corner: f32, pal: ApplePalette) {
    painter.shadow(
        rect.translate(vec2(0.0, 5.0)),
        corner,
        24.0,
        pal.shadow_product,
    );
}

/// Draws a clean Apple store utility card surface (`RADIUS_LG = 18px` + `1px` hairline border).
pub fn draw_utility_card_bg(painter: &mut Painter<'_>, rect: Rect, pal: ApplePalette) {
    painter.fill(rect, RADIUS_LG, pal.surface_card);
    painter.stroke(rect, RADIUS_LG, 1.0, pal.hairline);
}

/// Computes aspect-fill (cover) UV coordinates for an image inside `dst`.
#[must_use]
pub fn cover_uv(img_w: u32, img_h: u32, dst: Rect) -> Rect {
    if img_w == 0 || img_h == 0 || dst.width() <= 0.0 || dst.height() <= 0.0 {
        return rect(0.0, 0.0, 1.0, 1.0);
    }
    let img_aspect = img_w as f32 / img_h as f32;
    let dst_aspect = dst.width() / dst.height();
    let (u, v) = if dst_aspect > img_aspect {
        (1.0, (img_aspect / dst_aspect).clamp(0.05, 1.0))
    } else {
        ((dst_aspect / img_aspect).clamp(0.05, 1.0), 1.0)
    };
    Rect::from_center_size(vec2(0.5, 0.5), vec2(u, v))
}

/// Computes aspect-fit (contain) rectangle for video playback inside `bounds`.
#[must_use]
pub fn contain_rect(img_w: u32, img_h: u32, bounds: Rect) -> Rect {
    if img_w == 0 || img_h == 0 || bounds.width() <= 0.0 || bounds.height() <= 0.0 {
        return bounds;
    }
    let scale = (bounds.width() / img_w as f32).min(bounds.height() / img_h as f32);
    let w = img_w as f32 * scale;
    let h = img_h as f32 * scale;
    Rect::from_center_size(bounds.center(), vec2(w, h))
}

/// Truncates a UTF-8 string cleanly at a char boundary with an ellipsis.
#[must_use]
pub fn truncate_text(s: &str, max_chars: usize) -> std::borrow::Cow<'_, str> {
    if max_chars == 0 {
        return std::borrow::Cow::Borrowed("");
    }
    if s.len() <= max_chars {
        return std::borrow::Cow::Borrowed(s);
    }
    let Some((cut_idx, _)) = s.char_indices().nth(max_chars) else {
        return std::borrow::Cow::Borrowed(s);
    };
    let ellipsis_idx = s[..cut_idx]
        .char_indices()
        .nth(max_chars.saturating_sub(1))
        .map_or(0, |(idx, _)| idx);
    let mut out = String::with_capacity(ellipsis_idx + '…'.len_utf8());
    out.push_str(&s[..ellipsis_idx]);
    out.push('…');
    std::borrow::Cow::Owned(out)
}
