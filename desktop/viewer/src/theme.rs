//! The v2 design system (`docs/design/v2/THEMES.md`): three themes, each one
//! is *data* (role tokens, type scale, shape, a few layout switches) plus the
//! signature renderers in `sig.rs` (device avatar, link, pairing hero).
//! Screens only use the roles and helpers here; they never test which theme
//! is active.

use std::sync::{Arc, LazyLock};

use eframe::egui::{
    self, text::LayoutJob, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, FontTweak, Galley,
    Margin, RichText, Shadow, Stroke, TextFormat, TextStyle,
};

use crate::config::ThemePref;

// ====================================================================== ids

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThemeId {
    PrecisionLight,
    NightStudio,
    WarmTactile,
}

impl ThemeId {
    /// `Automatic` follows the OS: light → Precision Light, dark → Night Studio.
    pub fn resolve(pref: ThemePref, system_dark: bool) -> Self {
        match pref {
            ThemePref::Automatic if system_dark => ThemeId::NightStudio,
            ThemePref::Automatic => ThemeId::PrecisionLight,
            ThemePref::PrecisionLight => ThemeId::PrecisionLight,
            ThemePref::NightStudio => ThemeId::NightStudio,
            ThemePref::WarmTactile => ThemeId::WarmTactile,
        }
    }

    pub fn theme(self) -> &'static Theme {
        match self {
            ThemeId::PrecisionLight => &PRECISION_LIGHT,
            ThemeId::NightStudio => &NIGHT_STUDIO,
            ThemeId::WarmTactile => &WARM_TACTILE,
        }
    }
}

/// Which signature renderer set a theme uses (dispatched only in `sig.rs`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Signature {
    /// Precision Light: dimension-line link, line-art avatars.
    Line,
    /// Night Studio: live channel, tinted tiles, fingerprint keyline.
    Channel,
    /// Warm Tactile: bridge between colour blocks.
    Bridge,
}

// ===================================================================== fonts

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fam {
    InstrumentSans,
    Geist,
    GeistMono,
    Figtree,
    Rubik,
    JetBrainsMono,
}

impl Fam {
    fn name(self) -> &'static str {
        match self {
            Fam::InstrumentSans => "Instrument Sans",
            Fam::Geist => "Geist",
            Fam::GeistMono => "Geist Mono",
            Fam::Figtree => "Figtree",
            Fam::Rubik => "Rubik",
            Fam::JetBrainsMono => "JetBrains Mono",
        }
    }
    fn bytes(self) -> &'static [u8] {
        match self {
            Fam::InstrumentSans => include_bytes!("../assets/fonts/InstrumentSans-Variable.ttf"),
            Fam::Geist => include_bytes!("../assets/fonts/Geist-Variable.ttf"),
            Fam::GeistMono => include_bytes!("../assets/fonts/GeistMono-Variable.ttf"),
            Fam::Figtree => include_bytes!("../assets/fonts/Figtree-Variable.ttf"),
            Fam::Rubik => include_bytes!("../assets/fonts/Rubik-Variable.ttf"),
            Fam::JetBrainsMono => include_bytes!("../assets/fonts/JetBrainsMono-Variable.ttf"),
        }
    }
    /// Weights instanced from each variable font (only the ones the themes use).
    fn weights(self) -> &'static [u16] {
        match self {
            Fam::InstrumentSans | Fam::Figtree => &[400, 500, 600, 700],
            Fam::Geist => &[400, 500, 600],
            Fam::GeistMono => &[400, 500],
            Fam::Rubik => &[500, 600],
            Fam::JetBrainsMono => &[400, 500, 600],
        }
    }
    const ALL: [Fam; 6] = [Fam::InstrumentSans, Fam::Geist, Fam::GeistMono, Fam::Figtree, Fam::Rubik, Fam::JetBrainsMono];
}

static FAMILIES: LazyLock<Vec<(Fam, u16, FontFamily)>> = LazyLock::new(|| {
    Fam::ALL
        .iter()
        .flat_map(|&f| f.weights().iter().map(move |&w| (f, w, FontFamily::Name(format!("{} {w}", f.name()).into()))))
        .collect()
});

/// The bundled face closest to `weight` in `fam`.
pub fn family(fam: Fam, weight: u16) -> FontFamily {
    FAMILIES
        .iter()
        .filter(|(f, _, _)| *f == fam)
        .min_by_key(|(_, w, _)| w.abs_diff(weight))
        .map(|(_, _, fam)| fam.clone())
        .unwrap_or(FontFamily::Proportional)
}

/// Bundle every theme's fonts (SIL OFL 1.1, licences in `assets/fonts/`).
/// Each family is one variable TTF instanced per weight with `FontTweak`;
/// egui's default fonts stay behind each as a fallback for symbols.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let fallback = fonts.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    for (fam, weight, family) in FAMILIES.iter() {
        let key = format!("{} {weight}", fam.name());
        let tweak = FontTweak { coords: egui::epaint::text::VariationCoords::new([(b"wght", *weight as f32)]), ..Default::default() };
        fonts.font_data.insert(key.clone(), Arc::new(FontData::from_static(fam.bytes()).tweak(tweak)));
        let mut chain = vec![key];
        chain.extend(fallback.iter().cloned());
        fonts.families.insert(family.clone(), chain);
    }
    // Plain egui text (tooltips, menus) uses Instrument Sans / JetBrains Mono.
    let mut prop = vec!["Instrument Sans 400".to_string()];
    prop.extend(fallback.iter().cloned());
    fonts.families.insert(FontFamily::Proportional, prop);
    let mono_fallback = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let mut mono = vec!["JetBrains Mono 400".to_string()];
    mono.extend(mono_fallback);
    fonts.families.insert(FontFamily::Monospace, mono);
    ctx.set_fonts(fonts);
}

/// One text style: family, size, weight, tracking (em) and case.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Face {
    pub fam: Fam,
    pub size: f32,
    pub weight: u16,
    /// Letter spacing in em.
    pub track: f32,
    pub upper: bool,
}

const fn face(fam: Fam, size: f32, weight: u16, track: f32) -> Face {
    Face { fam, size, weight, track, upper: false }
}
const fn upper(fam: Fam, size: f32, weight: u16, track: f32) -> Face {
    Face { fam, size, weight, track, upper: true }
}

impl Face {
    pub fn font(&self) -> FontId {
        FontId::new(self.size, family(self.fam, self.weight))
    }
    pub fn sized(mut self, size: f32) -> Self {
        self.size = size;
        self
    }
    pub fn weight(mut self, w: u16) -> Self {
        self.weight = w;
        self
    }
    fn text(&self, s: &str) -> String {
        if self.upper {
            s.to_uppercase()
        } else {
            s.to_string()
        }
    }
    pub fn rich(&self, s: &str, color: Color32) -> RichText {
        RichText::new(self.text(s)).font(self.font()).color(color).extra_letter_spacing(self.track * self.size)
    }
    pub fn format(&self, color: Color32) -> TextFormat {
        TextFormat { font_id: self.font(), color, extra_letter_spacing: self.track * self.size, ..Default::default() }
    }
    /// Lay out for painting. `wrap` = max width (None = one line).
    pub fn galley(&self, ctx: &egui::Context, s: &str, color: Color32, wrap: Option<f32>) -> Arc<Galley> {
        let mut job = LayoutJob::single_section(self.text(s), self.format(color));
        if let Some(w) = wrap {
            job.wrap.max_width = w;
        }
        ctx.fonts_mut(|f| f.layout_job(job))
    }
    /// Wrapped at `wrap`, each line centred.
    pub fn galley_centered(&self, ctx: &egui::Context, s: &str, color: Color32, wrap: f32) -> Arc<Galley> {
        let mut job = LayoutJob::single_section(self.text(s), self.format(color));
        job.wrap.max_width = wrap;
        job.halign = egui::Align::Center;
        ctx.fonts_mut(|f| f.layout_job(job))
    }

    /// Single line, truncated with "…" at `max_w`.
    pub fn galley_trunc(&self, ctx: &egui::Context, s: &str, color: Color32, max_w: f32) -> Arc<Galley> {
        let mut job = LayoutJob::single_section(self.text(s), self.format(color));
        job.wrap.max_width = max_w.max(8.0);
        job.wrap.max_rows = 1;
        job.wrap.break_anywhere = true;
        ctx.fonts_mut(|f| f.layout_job(job))
    }
}

/// The type scale of one theme.
#[derive(Debug, Clone, Copy)]
pub struct TypeScale {
    /// Pairing headline.
    pub display: Face,
    /// This-PC name.
    pub title: Face,
    /// Panel titles ("Files", "Settings" sections).
    pub heading: Face,
    /// Device card names.
    pub item: Face,
    /// List titles (file names, device rows).
    pub row: Face,
    pub body: Face,
    /// Button and control labels.
    pub ui: Face,
    pub caption: Face,
    pub small: Face,
    /// Section label (`01 — This PC`, `NEARBY`).
    pub label: Face,
    /// Typed code (`28-604913`), for when typed pairing codes land.
    #[allow(dead_code)]
    pub code: Face,
    /// Fingerprint groups on the pairing screen.
    pub fp: Face,
    /// Fingerprint, readouts, timestamps.
    pub mono: Face,
    pub mono_small: Face,
    pub wordmark: Face,
}

// ==================================================================== slots

/// Warm Tactile's per-slot glyphs (THEMES §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Glyph {
    HalfSun,
    Circle,
    Diamond,
    Triangle,
    Square,
    Hexagon,
}

/// One device identity colour, as this theme draws it.
#[derive(Debug, Clone, Copy)]
pub struct Slot {
    pub name: &'static str,
    /// Stroke / glyph / swatch colour (A hue, B tint, C block).
    pub hue: Color32,
    /// Tile fill (A tint, B unused, C offline tint).
    pub tint: Color32,
    /// C block lip.
    pub lip: Color32,
    /// The hue on dark grounds (stage ring, tags on the stage).
    pub on_dark: Color32,
    /// Text on `tint`.
    pub ink: Color32,
    pub glyph: Glyph,
}

const fn slot(name: &'static str, hue: u32, tint: u32, lip: u32, on_dark: u32, ink: u32, glyph: Glyph) -> Slot {
    Slot { name, hue: hex(hue), tint: hex(tint), lip: hex(lip), on_dark: hex(on_dark), ink: hex(ink), glyph }
}

// ==================================================================== shape

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavStyle {
    /// Text tabs with a 2 px accent underline (A).
    Underline,
    /// Raised pill behind the current tab (B).
    Pill,
    /// Segmented track with a lipped paper segment (C).
    Segmented,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QrFrame {
    /// 2 px accent crop marks around a bare code (A).
    CropMarks,
    /// White tile, 16 px quiet zone (B).
    Tile,
    /// White lipped tile inside a dashed "empty seat" (C).
    Seat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StageFrame {
    /// 2 px ring in the device's on-dark hue, plus a name tag above (A).
    Ring,
    /// 4 px raised bezel with a 1 px border in the device tint at 35% (B).
    Bezel,
    /// 10 px bezel in the device block colour with a lip (C).
    Block,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropStyle {
    /// Accent wash, dashed outline, white card (A).
    Card,
    /// Dark scrim, dashed signal outline, icon tile (B).
    Scrim,
    /// Flood in the target device's colour, white dashed border (C).
    Flood,
}

#[derive(Debug, Clone, Copy)]
pub struct Shape {
    pub card_r: u8,
    pub row_r: u8,
    pub button_r: u8,
    pub button_h: f32,
    pub button_h_large: f32,
    /// Solid lip under buttons (0 = none).
    pub lip: f32,
    /// Solid lip under cards (0 = none).
    pub card_lip: f32,
    /// Secondary button border width.
    pub border_w: f32,
}

// ==================================================================== theme

pub struct Theme {
    pub name: &'static str,
    pub blurb: &'static str,
    pub dark: bool,
    pub sig: Signature,

    // ---- role tokens (THEMES §3)
    pub bg: Color32,
    pub surface: Color32,
    pub raised: Color32,
    /// Top-most fills (pressed toggles, buttons on raised).
    pub overlay: Color32,
    pub sunk: Color32,
    pub rule: Color32,
    pub rule_strong: Color32,
    pub control_line: Color32,
    pub ink: Color32,
    pub ink2: Color32,
    pub ink3: Color32,
    pub accent: Color32,
    pub accent_tint: Color32,
    pub accent_ink: Color32,
    /// Text links ("Open downloads folder", "Show").
    pub link: Color32,
    pub primary_fill: Color32,
    pub primary_text: Color32,
    pub primary_lip: Color32,
    pub secondary_fill: Color32,
    pub toggled_fill: Color32,
    pub toggled_border: Color32,
    pub toggled_text: Color32,
    pub online_dot: Color32,
    pub online_text: Color32,
    pub online_bg: Color32,
    pub stop_fill: Color32,
    pub stop_on_fill: Color32,
    pub stop_text: Color32,
    pub stop_lip: Color32,
    pub caution_bg: Color32,
    pub caution_text: Color32,
    pub stage: Color32,
    /// Phone nav bar on the stage.
    pub stage_bar: Color32,
    pub stage_bar_border: Color32,
    pub stage_icon: Color32,
    /// Text drawn straight on the stage.
    pub stage_ink: Color32,
    pub drop_outline: Color32,
    /// Ghost glow for live elements (B only; transparent elsewhere).
    pub glow: Color32,
    pub slots: [Slot; 6],

    // ---- type and shape (THEMES §4)
    pub ty: TypeScale,
    pub shape: Shape,

    // ---- layout switches (same order and content in every theme)
    pub nav: NavStyle,
    /// Header background (None = transparent on `bg`).
    pub header_fill: Option<Color32>,
    pub header_h: f32,
    /// Number section labels (`02 — Nearby`).
    pub numbered_sections: bool,
    /// Wrap each Home section in a card.
    pub section_cards: bool,
    pub qr: QrFrame,
    /// This-PC card starts with a band in this device's colour.
    pub identity_band: bool,
    /// Online devices are drawn as full colour blocks.
    pub device_blocks: bool,
    pub home_pad: Margin,
    pub home_gap: f32,
    pub section_gap: f32,
    pub pairing_centered: bool,
    /// Pairing screen max content width (artboard `main` max-width).
    pub pairing_max_w: f32,
    /// How long the phone's arrival takes on the pairing screen.
    pub appear_secs: f32,
    /// Session: the stage sits in a rounded inset; the Files panel is a card.
    pub stage_inset: bool,
    pub stage_frame: StageFrame,
    pub drop: DropStyle,
    /// Session header link width; `0` = fill the free space.
    pub session_link_w: f32,
    /// The live readout (RTT, fps) is drawn inside the link, not under the title.
    pub readout_in_link: bool,
}

pub const fn hex(v: u32) -> Color32 {
    Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// `c` at `a` (0..1) opacity.
pub fn alpha(c: Color32, a: f32) -> Color32 {
    let [r, g, b, _] = c.to_srgba_unmultiplied();
    Color32::from_rgba_unmultiplied(r, g, b, (a.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// Mix in sRGB space, like the artboards' `mix()`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    a.lerp_to_gamma(b, t.clamp(0.0, 1.0))
}

pub static PRECISION_LIGHT: Theme = {
    use Fam::{InstrumentSans as S, JetBrainsMono as M};
    Theme {
        name: "Precision Light",
        blurb: "Light and exact, one cobalt accent",
        dark: false,
        sig: Signature::Line,
        bg: hex(0xFAFAFB),
        surface: hex(0xFFFFFF),
        raised: hex(0xFFFFFF),
        overlay: hex(0xF0F1F5),
        sunk: hex(0xF0F1F5),
        rule: hex(0xE3E5EA),
        rule_strong: hex(0xC9CDD6),
        control_line: hex(0x8A90A4),
        ink: hex(0x0D1020),
        ink2: hex(0x4A5068),
        ink3: hex(0x646A80),
        accent: hex(0x2B44EB),
        accent_tint: hex(0xEEF0FE),
        accent_ink: hex(0x1F31B8),
        link: hex(0x2B44EB),
        primary_fill: hex(0x2B44EB),
        primary_text: hex(0xFFFFFF),
        primary_lip: Color32::TRANSPARENT,
        secondary_fill: hex(0xFFFFFF),
        toggled_fill: hex(0xEEF0FE),
        toggled_border: hex(0x2B44EB),
        toggled_text: hex(0x1F31B8),
        online_dot: hex(0x13A05F),
        online_text: hex(0x14724A),
        online_bg: hex(0xE8F4EE),
        stop_fill: hex(0xC9302A),
        stop_on_fill: hex(0xFFFFFF),
        stop_text: hex(0xC9302A),
        stop_lip: Color32::TRANSPARENT,
        caution_bg: hex(0xFFF4DB),
        caution_text: hex(0x5F4400),
        stage: hex(0x0E1120),
        stage_bar: hex(0x1A1E2E),
        stage_bar_border: Color32::TRANSPARENT,
        stage_icon: hex(0xE3E5EA),
        stage_ink: hex(0xE3E5EA),
        drop_outline: hex(0x8A9AFF),
        glow: Color32::TRANSPARENT,
        slots: [
            slot("Tangerine", 0xC2410C, 0xFFF1E8, 0xC2410C, 0xFB8A4C, 0xC2410C, Glyph::HalfSun),
            slot("Plum", 0x8E3BB0, 0xF6ECFA, 0x8E3BB0, 0xCF8BEB, 0x8E3BB0, Glyph::Circle),
            slot("Harbor", 0x0B6FA8, 0xE7F3FA, 0x0B6FA8, 0x5CB6E8, 0x0B6FA8, Glyph::Diamond),
            slot("Moss", 0x3F7D20, 0xEEF6E8, 0x3F7D20, 0x8BC96A, 0x3F7D20, Glyph::Triangle),
            slot("Rose", 0xC02660, 0xFCEAF1, 0xC02660, 0xF07AA6, 0xC02660, Glyph::Square),
            slot("Ochre", 0x8A5A00, 0xFBF3E2, 0x8A5A00, 0xE0B04A, 0x8A5A00, Glyph::Hexagon),
        ],
        ty: TypeScale {
            display: face(S, 40.0, 600, -0.03),
            title: face(S, 28.0, 600, -0.02),
            heading: face(S, 18.0, 600, -0.01),
            item: face(S, 17.0, 600, -0.01),
            row: face(S, 14.0, 600, 0.0),
            body: face(S, 15.0, 400, 0.0),
            ui: face(S, 14.0, 600, 0.0),
            caption: face(S, 13.0, 400, 0.0),
            small: face(S, 12.0, 400, 0.0),
            label: upper(M, 11.0, 500, 0.08),
            code: face(M, 22.0, 500, 0.04),
            fp: face(M, 24.0, 500, 0.06),
            mono: face(M, 13.0, 400, 0.02),
            mono_small: face(M, 12.0, 400, 0.0),
            wordmark: face(S, 20.0, 600, -0.03),
        },
        shape: Shape {
            card_r: 16,
            row_r: 14,
            button_r: 10,
            button_h: 36.0,
            button_h_large: 40.0,
            lip: 0.0,
            card_lip: 0.0,
            border_w: 1.0,
        },
        nav: NavStyle::Underline,
        header_fill: Some(hex(0xFFFFFF)),
        header_h: 64.0,
        numbered_sections: true,
        section_cards: false,
        qr: QrFrame::CropMarks,
        identity_band: false,
        device_blocks: false,
        home_pad: Margin { left: 40, right: 40, top: 36, bottom: 48 },
        home_gap: 44.0,
        section_gap: 36.0,
        pairing_centered: false,
        pairing_max_w: 960.0,
        appear_secs: 0.2,
        stage_inset: false,
        stage_frame: StageFrame::Ring,
        drop: DropStyle::Card,
        session_link_w: 112.0,
        readout_in_link: false,
    }
};

pub static NIGHT_STUDIO: Theme = {
    use Fam::{Geist as S, GeistMono as M};
    Theme {
        name: "Night Studio",
        blurb: "Graphite, quiet; mint means live",
        dark: true,
        sig: Signature::Channel,
        bg: hex(0x0B0D12),
        surface: hex(0x14171E),
        raised: hex(0x1C2029),
        overlay: hex(0x252A35),
        sunk: hex(0x0F1217),
        rule: hex(0x272C37),
        rule_strong: hex(0x383E4B),
        control_line: hex(0x6E7686),
        ink: hex(0xECEEF3),
        ink2: hex(0xA6AEBD),
        ink3: hex(0x8A92A2),
        accent: hex(0x5CE1C6),
        accent_tint: hex(0x11302B),
        accent_ink: hex(0x5CE1C6),
        link: hex(0xECEEF3),
        primary_fill: hex(0xECEEF3),
        primary_text: hex(0x0B0D12),
        primary_lip: Color32::TRANSPARENT,
        secondary_fill: hex(0x1C2029),
        toggled_fill: hex(0x252A35),
        toggled_border: hex(0x6E7686),
        toggled_text: hex(0xECEEF3),
        online_dot: hex(0x5CE1C6),
        online_text: hex(0x5CE1C6),
        online_bg: hex(0x11302B),
        stop_fill: hex(0xC9333B),
        stop_on_fill: hex(0xFFFFFF),
        stop_text: hex(0xFF6B6B),
        stop_lip: Color32::TRANSPARENT,
        caution_bg: hex(0x2A2213),
        caution_text: hex(0xF2D08A),
        stage: hex(0x07090C),
        stage_bar: hex(0x1C2029),
        stage_bar_border: hex(0x272C37),
        stage_icon: hex(0xECEEF3),
        stage_ink: hex(0xECEEF3),
        drop_outline: hex(0x5CE1C6),
        glow: Color32::from_rgba_unmultiplied_const(0x5C, 0xE1, 0xC6, 115),
        // Coral and Lime are the additions; both are > 8:1 on #14171E.
        slots: [
            slot("Sky", 0x7CB4FF, 0x7CB4FF, 0x7CB4FF, 0x7CB4FF, 0x7CB4FF, Glyph::HalfSun),
            slot("Iris", 0xB39DFF, 0xB39DFF, 0xB39DFF, 0xB39DFF, 0xB39DFF, Glyph::Circle),
            slot("Sand", 0xE3C37E, 0xE3C37E, 0xE3C37E, 0xE3C37E, 0xE3C37E, Glyph::Diamond),
            slot("Rose", 0xF49CC2, 0xF49CC2, 0xF49CC2, 0xF49CC2, 0xF49CC2, Glyph::Triangle),
            slot("Coral", 0xFF9E7A, 0xFF9E7A, 0xFF9E7A, 0xFF9E7A, 0xFF9E7A, Glyph::Square),
            slot("Lime", 0xB8D86B, 0xB8D86B, 0xB8D86B, 0xB8D86B, 0xB8D86B, Glyph::Hexagon),
        ],
        ty: TypeScale {
            display: face(S, 30.0, 600, -0.027),
            title: face(S, 22.0, 600, -0.018),
            heading: face(S, 17.0, 600, 0.0),
            item: face(S, 15.0, 600, 0.0),
            row: face(S, 14.0, 600, 0.0),
            body: face(S, 15.0, 400, 0.0),
            ui: face(S, 14.0, 600, 0.0),
            caption: face(S, 13.0, 400, 0.0),
            small: face(S, 12.0, 400, 0.0),
            label: upper(S, 12.0, 600, 0.067),
            code: face(M, 22.0, 500, 0.068),
            fp: face(M, 22.0, 500, 0.09),
            mono: face(M, 13.0, 400, 0.0),
            mono_small: face(M, 12.0, 400, 0.0),
            wordmark: face(S, 17.0, 600, -0.018),
        },
        shape: Shape {
            card_r: 18,
            row_r: 14,
            button_r: 10,
            button_h: 36.0,
            button_h_large: 40.0,
            lip: 0.0,
            card_lip: 0.0,
            border_w: 1.0,
        },
        nav: NavStyle::Pill,
        header_fill: Some(hex(0x14171E)),
        header_h: 56.0,
        numbered_sections: false,
        section_cards: true,
        qr: QrFrame::Tile,
        identity_band: false,
        device_blocks: false,
        home_pad: Margin { left: 24, right: 24, top: 28, bottom: 40 },
        home_gap: 24.0,
        section_gap: 20.0,
        pairing_centered: true,
        pairing_max_w: 980.0,
        appear_secs: 0.4,
        stage_inset: false,
        stage_frame: StageFrame::Bezel,
        drop: DropStyle::Scrim,
        session_link_w: 0.0,
        readout_in_link: true,
    }
};

pub static WARM_TACTILE: Theme = {
    use Fam::{Figtree as S, JetBrainsMono as M, Rubik as D};
    Theme {
        name: "Warm Tactile",
        blurb: "Paper and colour blocks that press",
        dark: false,
        sig: Signature::Bridge,
        bg: hex(0xF3EEE6),
        surface: hex(0xFFFCF7),
        raised: hex(0xFFFCF7),
        overlay: hex(0xEBE4D8),
        sunk: hex(0xEBE4D8),
        rule: hex(0xE2D9CB),
        rule_strong: hex(0xCFC4B3),
        control_line: hex(0x8F8374),
        ink: hex(0x221E1A),
        ink2: hex(0x6A6157),
        ink3: hex(0x6A6157),
        accent: hex(0x3442C6),
        accent_tint: hex(0xE6E8FA),
        accent_ink: hex(0x1F2A8A),
        link: hex(0x3442C6),
        primary_fill: hex(0x3442C6),
        primary_text: hex(0xFFFFFF),
        primary_lip: hex(0x232E95),
        secondary_fill: hex(0xFFFCF7),
        toggled_fill: hex(0xE6E8FA),
        toggled_border: hex(0x3442C6),
        toggled_text: hex(0x1F2A8A),
        online_dot: hex(0x2E7D4F),
        online_text: hex(0x1E5E39),
        online_bg: hex(0xE3F1E7),
        stop_fill: hex(0xB3261E),
        stop_on_fill: hex(0xFFFFFF),
        stop_text: hex(0xB3261E),
        stop_lip: hex(0x7E1A15),
        caution_bg: hex(0xFBEFD3),
        caution_text: hex(0x6B4A00),
        stage: hex(0x2A2521),
        stage_bar: hex(0xFFFCF7),
        stage_bar_border: Color32::TRANSPARENT,
        stage_icon: hex(0x221E1A),
        stage_ink: hex(0xF3EDE4),
        drop_outline: hex(0xFFFFFF),
        glow: Color32::TRANSPARENT,
        slots: [
            slot("Persimmon", 0xAD4217, 0xFBE3D6, 0x7F3010, 0xE58A5F, 0x8A3212, Glyph::HalfSun),
            slot("Sea", 0x0B6B5F, 0xD5EEE8, 0x084F46, 0x3FB3A2, 0x08544B, Glyph::Circle),
            slot("Plum", 0x7A3F8F, 0xEEDFF2, 0x5A2D6A, 0xC48AD9, 0x5E2E70, Glyph::Diamond),
            slot("Ochre", 0x8A5A00, 0xF7E7C4, 0x664200, 0xD9A441, 0x6B4500, Glyph::Triangle),
            slot("Moss", 0x4D6A1C, 0xE4EDD2, 0x384E14, 0x9BBF5E, 0x3A5115, Glyph::Square),
            slot("Berry", 0xA3305C, 0xF8DDE6, 0x792343, 0xE57FA5, 0x7E2447, Glyph::Hexagon),
        ],
        ty: TypeScale {
            display: face(D, 40.0, 600, -0.02),
            title: face(D, 26.0, 600, -0.015),
            heading: face(D, 19.0, 600, 0.0),
            item: face(D, 20.0, 600, 0.0),
            row: face(S, 14.0, 700, 0.0),
            body: face(S, 15.0, 400, 0.0),
            ui: face(S, 14.0, 700, 0.0),
            caption: face(S, 13.0, 500, 0.0),
            small: face(S, 12.0, 500, 0.0),
            label: upper(S, 12.0, 700, 0.067),
            code: face(M, 20.0, 600, 0.05),
            fp: face(M, 18.0, 600, 0.03),
            mono: face(M, 13.0, 500, 0.0),
            mono_small: face(M, 12.0, 500, 0.0),
            wordmark: face(D, 22.0, 600, -0.014),
        },
        shape: Shape {
            card_r: 24,
            row_r: 20,
            button_r: 14,
            button_h: 40.0,
            button_h_large: 46.0,
            lip: 3.0,
            card_lip: 4.0,
            border_w: 1.5,
        },
        nav: NavStyle::Segmented,
        header_fill: None,
        header_h: 72.0,
        numbered_sections: false,
        section_cards: true,
        qr: QrFrame::Seat,
        identity_band: true,
        device_blocks: true,
        home_pad: Margin { left: 28, right: 28, top: 8, bottom: 40 },
        home_gap: 24.0,
        section_gap: 28.0,
        pairing_centered: true,
        pairing_max_w: 1040.0,
        appear_secs: 0.42,
        stage_inset: true,
        stage_frame: StageFrame::Block,
        drop: DropStyle::Flood,
        session_link_w: 44.0,
        readout_in_link: false,
    }
};

impl Theme {
    pub fn slot(&self, color: u8) -> &Slot {
        &self.slots[(color % 6) as usize]
    }

    pub fn card_shadow(&self) -> Shadow {
        if self.shape.card_lip > 0.0 {
            Shadow { offset: [0, self.shape.card_lip as i8], blur: 0, spread: 0, color: self.rule }
        } else {
            Shadow::NONE
        }
    }

    /// Floating things (toasts, menus, drag cards).
    pub fn float_shadow(&self) -> Shadow {
        let c = if self.dark { Color32::from_black_alpha(140) } else { Color32::from_rgba_unmultiplied(13, 16, 32, 46) };
        Shadow { offset: [0, 10], blur: 30, spread: 0, color: c }
    }

    pub fn card_frame(&self) -> egui::Frame {
        egui::Frame::new()
            .fill(self.surface)
            .stroke(Stroke::new(1.0, self.rule))
            .corner_radius(CornerRadius::same(self.shape.card_r))
            .shadow(self.card_shadow())
    }

    /// Install this theme into egui's style for its light/dark slot and select it.
    pub fn apply(&'static self, ctx: &egui::Context) {
        let slot = if self.dark { egui::Theme::Dark } else { egui::Theme::Light };
        ctx.style_mut_of(slot, |style| self.apply_style(style));
        ctx.set_theme(match slot {
            egui::Theme::Dark => egui::ThemePreference::Dark,
            egui::Theme::Light => egui::ThemePreference::Light,
        });
    }

    fn apply_style(&self, style: &mut egui::Style) {
        let ty = &self.ty;
        style.text_styles = [
            (TextStyle::Small, ty.small.font()),
            (TextStyle::Body, ty.caption.font().clone()),
            (TextStyle::Button, ty.ui.font()),
            (TextStyle::Heading, ty.heading.font()),
            (TextStyle::Monospace, ty.mono.font()),
        ]
        .into();
        let sp = &mut style.spacing;
        sp.item_spacing = egui::vec2(8.0, 8.0);
        sp.button_padding = egui::vec2(12.0, 7.0);
        sp.interact_size.y = self.shape.button_h;
        sp.window_margin = Margin::same(14);
        sp.menu_margin = Margin::same(6);
        style.animation_time = 0.15;

        let v = &mut style.visuals;
        *v = if self.dark { egui::Visuals::dark() } else { egui::Visuals::light() };
        v.override_text_color = Some(self.ink);
        v.weak_text_color = Some(self.ink2);
        v.hyperlink_color = self.accent_ink;
        v.faint_bg_color = self.sunk;
        v.extreme_bg_color = self.surface;
        v.text_edit_bg_color = Some(self.surface);
        v.code_bg_color = self.sunk;
        v.warn_fg_color = self.caution_text;
        v.error_fg_color = self.stop_text;
        v.panel_fill = self.bg;
        v.window_fill = self.raised;
        v.window_stroke = Stroke::new(1.0, self.rule);
        v.window_corner_radius = CornerRadius::same(self.shape.row_r);
        v.window_shadow = self.float_shadow();
        v.popup_shadow = self.float_shadow();
        v.menu_corner_radius = CornerRadius::same(self.shape.button_r);
        v.selection.bg_fill = self.accent_tint;
        v.selection.stroke = Stroke::new(1.0, self.accent_ink);
        v.text_cursor.stroke = Stroke::new(2.0, self.accent_ink);

        let cr = CornerRadius::same(self.shape.button_r);
        let w = &mut v.widgets;
        for (state, fill, stroke, fg) in [
            (&mut w.noninteractive, self.surface, self.rule, self.ink),
            (&mut w.inactive, self.secondary_fill, self.rule_strong, self.ink),
            (&mut w.hovered, self.sunk, self.control_line, self.ink),
            (&mut w.active, self.toggled_fill, self.toggled_border, self.toggled_text),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = Stroke::new(1.0, stroke);
            state.fg_stroke = Stroke::new(1.0, fg);
            state.corner_radius = cr;
            state.expansion = 0.0;
        }
        w.open = w.active;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn luminance(c: Color32) -> f64 {
        let f = |v: u8| {
            let v = v as f64 / 255.0;
            if v <= 0.03928 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
    }

    fn contrast(a: Color32, b: Color32) -> f64 {
        let (x, y) = (luminance(a), luminance(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    #[test]
    fn automatic_follows_the_os() {
        assert_eq!(ThemeId::resolve(ThemePref::Automatic, false), ThemeId::PrecisionLight);
        assert_eq!(ThemeId::resolve(ThemePref::Automatic, true), ThemeId::NightStudio);
        assert_eq!(ThemeId::resolve(ThemePref::WarmTactile, true), ThemeId::WarmTactile);
    }

    #[test]
    fn night_studio_tints_pass_3_to_1() {
        // THEMES §2: verify B's Coral and Lime (and the rest) against #14171E.
        for s in &NIGHT_STUDIO.slots {
            assert!(contrast(s.hue, NIGHT_STUDIO.surface) >= 3.0, "{} too dark", s.name);
        }
    }

    #[test]
    fn text_roles_are_readable() {
        for t in [&PRECISION_LIGHT, &NIGHT_STUDIO, &WARM_TACTILE] {
            assert!(contrast(t.ink, t.surface) >= 12.0, "{}", t.name);
            assert!(contrast(t.ink2, t.surface) >= 4.5, "{}", t.name);
            assert!(contrast(t.ink3, t.surface) >= 4.5, "{}", t.name);
            assert!(contrast(t.primary_text, t.primary_fill) >= 4.5, "{}", t.name);
            assert!(contrast(t.stop_on_fill, t.stop_fill) >= 4.5, "{}", t.name);
        }
    }

    #[test]
    fn every_weight_resolves_to_a_bundled_face() {
        assert_eq!(family(Fam::Rubik, 400), FontFamily::Name("Rubik 500".into()));
        assert_eq!(family(Fam::Geist, 700), FontFamily::Name("Geist 600".into()));
        assert_eq!(FAMILIES.len(), 18);
    }
}
