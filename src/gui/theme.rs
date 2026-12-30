//! Colours, fonts and widget style: dark, with AULA's orange as the accent.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Stroke,
    TextStyle, epaint::text::VariationCoords,
};
use fontique::{
    Attributes, Collection, CollectionOptions, FontStyle, FontWeight, FontWidth, GenericFamily,
    QueryFamily, SourceCache, SourceCacheOptions,
};

pub const BACKGROUND: Color32 = Color32::from_rgb(0x14, 0x15, 0x1b);
pub const CARD: Color32 = Color32::from_rgb(0x1d, 0x1f, 0x28);
pub const FIELD: Color32 = Color32::from_rgb(0x27, 0x2a, 0x36);
pub const FIELD_HOVER: Color32 = Color32::from_rgb(0x32, 0x36, 0x46);
pub const FIELD_PRESSED: Color32 = Color32::from_rgb(0x3a, 0x3e, 0x50);
pub const BORDER: Color32 = Color32::from_rgb(0x30, 0x33, 0x3f);
pub const DASHES: Color32 = Color32::from_rgb(0x3a, 0x3d, 0x4c);
pub const TEXT: Color32 = Color32::from_rgb(0xec, 0xee, 0xf4);
pub const MUTED: Color32 = Color32::from_rgb(0x94, 0x97, 0xa8);
pub const FAINT: Color32 = Color32::from_rgb(0x6b, 0x6e, 0x80);
pub const ACCENT: Color32 = Color32::from_rgb(0xff, 0x7a, 0x33);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(0xff, 0x93, 0x54);
pub const ACCENT_PRESSED: Color32 = Color32::from_rgb(0xe8, 0x66, 0x2a);
pub const ACCENT_DISABLED: Color32 = Color32::from_rgb(0x7a, 0x4a, 0x2f);
pub const ACCENT_DISABLED_TEXT: Color32 = Color32::from_rgb(0xc9, 0xa9, 0x93);
pub const OK: Color32 = Color32::from_rgb(0x3e, 0xcf, 0x8e);
pub const WARN: Color32 = Color32::from_rgb(0xf5, 0xb0, 0x41);
pub const ERROR: Color32 = Color32::from_rgb(0xff, 0x5f, 0x5f);
pub const BEZEL: Color32 = Color32::from_rgb(0x0b, 0x0c, 0x10);

pub const BODY: f32 = 13.5;
pub const SMALL: f32 = 12.0;

const BOLD: &str = "bold";

pub fn regular(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(BOLD.into()))
}

pub fn apply(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|style| {
        for (text_style, size) in [
            (TextStyle::Body, BODY),
            (TextStyle::Button, BODY),
            (TextStyle::Small, SMALL),
        ] {
            style.text_styles.insert(text_style, regular(size));
        }
        let visuals = &mut style.visuals;
        visuals.panel_fill = BACKGROUND;
        visuals.window_fill = CARD;
        visuals.window_stroke = Stroke::new(1.0, BORDER);
        visuals.text_edit_bg_color = Some(FIELD);
        visuals.selection.bg_fill = ACCENT.gamma_multiply(0.6);
        visuals.selection.stroke = Stroke::new(1.0, ACCENT);
        let widgets = &mut visuals.widgets;
        for (state, fill, text) in [
            (&mut widgets.noninteractive, CARD, TEXT),
            (&mut widgets.inactive, FIELD, TEXT),
            (&mut widgets.hovered, FIELD_HOVER, TEXT),
            (&mut widgets.active, FIELD_PRESSED, TEXT),
            (&mut widgets.open, FIELD_HOVER, TEXT),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::new(1.0, BORDER);
            state.fg_stroke = Stroke::new(1.0, text);
            state.corner_radius = CornerRadius::ZERO;
            state.expansion = 0.0;
        }
    });
}

/// The desktop's own interface font, regular and bold, before egui's built-in ones.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let built_in = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mut system = Collection::new(CollectionOptions {
        shared: false,
        system_fonts: true,
    });
    let mut cache = SourceCache::new(SourceCacheOptions::default());
    for (name, family, weight) in [
        ("regular", FontFamily::Proportional, FontWeight::NORMAL),
        (BOLD, FontFamily::Name(BOLD.into()), FontWeight::BOLD),
    ] {
        let mut order = built_in.clone();
        if let Some(font) = system_font(&mut system, &mut cache, weight) {
            fonts.font_data.insert(name.to_owned(), Arc::new(font));
            order.insert(0, name.to_owned());
        }
        fonts.families.insert(family, order);
    }
    fonts
}

fn system_font(
    system: &mut Collection,
    cache: &mut SourceCache,
    weight: FontWeight,
) -> Option<FontData> {
    let mut query = system.query(cache);
    query.set_families(
        [GenericFamily::SystemUi, GenericFamily::SansSerif].map(QueryFamily::Generic),
    );
    query.set_attributes(Attributes::new(
        FontWidth::NORMAL,
        FontStyle::Normal,
        weight,
    ));
    let font = query.first_available_font()?;
    // A variable font holds all weights in one file and has to be told which one to use.
    let mut coords = VariationCoords::default();
    for (tag, value) in font.synthesis.variation_settings() {
        coords.push(tag.into_bytes(), *value);
    }
    let (blob, _) = font.blob.into_raw_parts();
    let tweak = FontTweak {
        coords,
        ..Default::default()
    };
    Some(FontData::from_blob(blob, font.index).tweak(tweak))
}
