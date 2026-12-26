//! Active GTK theme palette extraction and system accent integration.
//!
//! HyprFiles does not define or hardcode a colour palette. Layout CSS uses
//! generated palette aliases backed by GTK semantic colour names, so real
//! third-party GTK themes restyle the UI natively whenever the active theme,
//! colour scheme or icon theme changes. GTK's built-in Default/Adwaita CSS
//! uses literal colours and ignores the libadwaita-style semantic roles
//! (`window_bg_color`, `view_bg_color`, `headerbar_bg_color`, ...). When the
//! desktop supplies those roles (for example through a generated
//! `dank-colors.css` fragment or GTK user CSS) while that stock theme is
//! active, this module bridges the exact system colours to HyprFiles' widgets
//! through generated semantic aliases — never through a hardcoded palette. It
//! also keeps the resolved theme colours for diagnostics and the generated
//! application icon, and integrates desktop accent colours exposed through
//! GTK's `gtk-accent-color` and the XDG Desktop Portal Settings interface.
//! When no accent is exposed by the desktop, the active theme's own accent is
//! kept and no colour is invented.

use gtk::gdk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

/// XDG Desktop Portal Settings namespace for appearance preferences.
pub const PORTAL_APPEARANCE_NAMESPACE: &str = "org.freedesktop.appearance";
/// Portal key exposing the desktop accent colour as `(ddd)` RGB.
pub const PORTAL_ACCENT_KEY: &str = "accent-color";
/// Portal key exposing the colour-scheme preference (`0` none, `1` dark, `2` light).
pub const PORTAL_COLOR_SCHEME_KEY: &str = "color-scheme";

/// One opaque RGB colour from the active theme palette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaletteColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl PaletteColor {
    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self { r, g, b }
    }

    fn channel(value: f64) -> u8 {
        (value.clamp(0.0, 1.0) * 255.0).round() as u8
    }

    fn from_rgba(color: &gdk::RGBA) -> Self {
        let channel = |value: f32| (value.clamp(0.0, 1.0) * 255.0).round() as u8;
        Self {
            r: channel(color.red()),
            g: channel(color.green()),
            b: channel(color.blue()),
        }
    }

    /// CSS `#rrggbb` representation of this exact colour.
    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
    }

    /// Blend toward `other` by `amount` (0.0 = self, 1.0 = other).
    pub fn mix(self, other: Self, amount: f32) -> Self {
        let t = amount.clamp(0.0, 1.0);
        let channel = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t).round() as u8;
        Self {
            r: channel(self.r, other.r),
            g: channel(self.g, other.g),
            b: channel(self.b, other.b),
        }
    }

    /// Relative luminance (WCAG) used for dark detection and contrast choice.
    pub fn luminance(self) -> f32 {
        let channel = |value: u8| {
            let c = f32::from(value) / 255.0;
            if c <= 0.039_28 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * channel(self.r) + 0.7152 * channel(self.g) + 0.0722 * channel(self.b)
    }
}

/// WCAG contrast ratio between two opaque colours.
pub fn contrast_ratio(a: PaletteColor, b: PaletteColor) -> f32 {
    let la = a.luminance();
    let lb = b.luminance();
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Where the accent colour in [`ThemePalette`] came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AccentSource {
    /// The active GTK theme's own selected/accent colour.
    Theme,
    /// GTK's `gtk-accent-color` property (populated by GTK from the desktop).
    GtkSettings,
    /// The XDG Desktop Portal Settings `org.freedesktop.appearance accent-color`.
    Portal,
}

impl AccentSource {
    pub fn label(self) -> &'static str {
        match self {
            Self::Theme => "theme",
            Self::GtkSettings => "gtk-settings",
            Self::Portal => "xdg-portal",
        }
    }
}

/// Exact colours resolved from the active GTK theme. Every field is optional:
/// themes are not required to define every named colour, and HyprFiles never
/// substitutes an invented colour for a missing one.
#[derive(Clone, Debug, PartialEq)]
pub struct ThemePalette {
    pub theme_name: String,
    pub icon_theme_name: String,
    pub prefer_dark: bool,
    pub color_scheme: String,
    pub is_dark: bool,

    pub fg: Option<PaletteColor>,
    pub bg: Option<PaletteColor>,
    pub base: Option<PaletteColor>,
    pub text: Option<PaletteColor>,
    pub selected_bg: Option<PaletteColor>,
    pub selected_fg: Option<PaletteColor>,
    /// Effective accent background: a desktop-exposed accent if available,
    /// otherwise the theme's `accent_bg_color` or `theme_selected_bg_color`.
    pub accent_bg: Option<PaletteColor>,
    pub accent_fg: Option<PaletteColor>,
    pub accent_source: AccentSource,

    pub insensitive_bg: Option<PaletteColor>,
    pub insensitive_fg: Option<PaletteColor>,
    pub insensitive_base: Option<PaletteColor>,
    pub unfocused_fg: Option<PaletteColor>,
    pub unfocused_bg: Option<PaletteColor>,
    pub unfocused_base: Option<PaletteColor>,
    pub unfocused_selected_bg: Option<PaletteColor>,
    pub unfocused_selected_fg: Option<PaletteColor>,
    pub borders: Option<PaletteColor>,
    pub unfocused_borders: Option<PaletteColor>,

    pub warning: Option<PaletteColor>,
    pub error: Option<PaletteColor>,
    pub success: Option<PaletteColor>,
    pub content_view_bg: Option<PaletteColor>,
    pub text_view_bg: Option<PaletteColor>,

    /// Optional semantic colours defined by some themes (libadwaita-derived)
    /// or by the desktop's generated GTK colour fragment.
    pub window_bg: Option<PaletteColor>,
    pub window_fg: Option<PaletteColor>,
    pub view_bg: Option<PaletteColor>,
    pub view_fg: Option<PaletteColor>,
    pub headerbar_bg: Option<PaletteColor>,
    pub headerbar_fg: Option<PaletteColor>,
    pub sidebar_bg: Option<PaletteColor>,
    pub sidebar_fg: Option<PaletteColor>,
    pub secondary_sidebar_bg: Option<PaletteColor>,
    pub secondary_sidebar_fg: Option<PaletteColor>,
    pub card_bg: Option<PaletteColor>,
    pub card_fg: Option<PaletteColor>,
    pub popover_bg: Option<PaletteColor>,
    pub popover_fg: Option<PaletteColor>,
    pub dialog_bg: Option<PaletteColor>,
    pub dialog_fg: Option<PaletteColor>,
    pub destructive_bg: Option<PaletteColor>,
    pub destructive_fg: Option<PaletteColor>,
    pub error_bg: Option<PaletteColor>,
    pub error_fg: Option<PaletteColor>,
    /// True when the active theme is stock Adwaita/Default (whose built-in
    /// CSS ignores the libadwaita-style semantic roles) while the desktop
    /// provides those semantic roles. In that case HyprFiles bridges the
    /// system palette to its GTK4 widgets using the exact extracted colours.
    pub semantic_override: bool,
}

/// Format an optional palette colour for structured logs.
pub fn opt_hex(color: Option<PaletteColor>) -> String {
    color
        .map(PaletteColor::hex)
        .unwrap_or_else(|| "unset".to_string())
}

/// GTK's `gtk-accent-color` property defaults to opaque black when the desktop
/// exposes no accent colour. Portal-provided accents (including genuinely dark
/// ones) are read directly through the portal first, so ignoring the opaque
/// black sentinel here never discards a real desktop accent.
fn gtk_settings_accent(settings: &gtk::Settings) -> Option<PaletteColor> {
    let color = settings.gtk_accent_color()?;
    if color.alpha() > 0.0 && (color.red() != 0.0 || color.green() != 0.0 || color.blue() != 0.0) {
        Some(PaletteColor::from_rgba(&color))
    } else {
        None
    }
}

/// Choose the theme-palette foreground with the highest contrast against the
/// system accent background. Only colours already present in the active theme
/// are considered; nothing is invented.
fn best_contrast_foreground(
    background: PaletteColor,
    candidates: &[Option<PaletteColor>],
) -> Option<PaletteColor> {
    candidates.iter().flatten().copied().max_by(|a, b| {
        contrast_ratio(background, *a)
            .partial_cmp(&contrast_ratio(background, *b))
            .unwrap_or(std::cmp::Ordering::Equal)
    })
}

/// Extract the resolved palette of the active GTK theme.
///
/// `lookup_color` is deprecated since GTK 4.10, but remains the only public
/// API that resolves the active theme's named colours. It is used deliberately
/// and only on a realized probe widget.
#[allow(deprecated)]
pub fn extract_palette(
    probe: &impl IsA<gtk::Widget>,
    portal_accent: Option<PaletteColor>,
    portal_connected: bool,
) -> ThemePalette {
    let probe: &gtk::Widget = probe.upcast_ref();
    let context = probe.style_context();
    let lookup = |name: &str| {
        context
            .lookup_color(name)
            .map(|color| PaletteColor::from_rgba(&color))
    };

    let display = probe.display();
    let settings = gtk::Settings::for_display(&display);
    let theme_name = settings
        .gtk_theme_name()
        .map(|name| name.to_string())
        .unwrap_or_default();
    let icon_theme_name = settings
        .gtk_icon_theme_name()
        .map(|name| name.to_string())
        .unwrap_or_default();
    let prefer_dark = settings.is_gtk_application_prefer_dark_theme();
    let scheme = settings.gtk_interface_color_scheme();
    let color_scheme = match scheme {
        gtk::InterfaceColorScheme::Unsupported => "unsupported",
        gtk::InterfaceColorScheme::Default => "default",
        gtk::InterfaceColorScheme::Dark => "dark",
        gtk::InterfaceColorScheme::Light => "light",
        _ => "unknown",
    }
    .to_string();

    let native_fg = lookup("theme_fg_color");
    let native_bg = lookup("theme_bg_color");
    let native_base = lookup("theme_base_color");
    let native_text = lookup("theme_text_color");
    let native_selected_bg = lookup("theme_selected_bg_color");
    let native_selected_fg = lookup("theme_selected_fg_color");
    let theme_accent_bg = lookup("accent_bg_color").or(native_selected_bg);
    let theme_accent_fg = lookup("accent_fg_color").or(native_selected_fg);

    let window_bg = lookup("window_bg_color");
    let window_fg = lookup("window_fg_color");
    let view_bg = lookup("view_bg_color");
    let view_fg = lookup("view_fg_color");
    let headerbar_bg = lookup("headerbar_bg_color");
    let headerbar_fg = lookup("headerbar_fg_color");
    let sidebar_bg = lookup("sidebar_bg_color");
    let sidebar_fg = lookup("sidebar_fg_color");
    let secondary_sidebar_bg = lookup("secondary_sidebar_bg_color");
    let secondary_sidebar_fg = lookup("secondary_sidebar_fg_color");
    let card_bg = lookup("card_bg_color");
    let card_fg = lookup("card_fg_color");
    let popover_bg = lookup("popover_bg_color");
    let popover_fg = lookup("popover_fg_color");
    let dialog_bg = lookup("dialog_bg_color");
    let dialog_fg = lookup("dialog_fg_color");

    let semantic_present = window_bg.is_some()
        || window_fg.is_some()
        || view_bg.is_some()
        || view_fg.is_some()
        || headerbar_bg.is_some()
        || sidebar_bg.is_some()
        || card_bg.is_some()
        || popover_bg.is_some()
        || dialog_bg.is_some();
    let semantic_differs = window_bg.is_some_and(|color| Some(color) != native_bg)
        || window_fg.is_some_and(|color| Some(color) != native_fg)
        || view_bg.is_some_and(|color| Some(color) != native_base)
        || view_fg.is_some_and(|color| Some(color) != native_text)
        || lookup("accent_bg_color").is_some_and(|color| Some(color) != native_selected_bg);
    // The built-in GTK Default/Adwaita CSS uses literal colours instead of
    // the semantic libadwaita-style roles. When the desktop supplies those
    // roles (for example DankMaterialShell's generated dank-colors.css) they
    // describe the real system palette, so HyprFiles applies them through the
    // semantic bridge instead of staying on stock Adwaita colours. Real third-
    // party GTK themes keep their own native styling.
    let semantic_override = is_stock_gtk_theme(&theme_name)
        && semantic_present
        && (semantic_differs || lookup("accent_bg_color").is_some());

    let (bg, fg, base, text) = if semantic_override {
        (
            window_bg.or(native_bg),
            window_fg.or(native_fg),
            view_bg.or(native_base),
            view_fg.or(native_text),
        )
    } else {
        (native_bg, native_fg, native_base, native_text)
    };

    let (accent_bg, accent_source) = if portal_connected {
        match portal_accent {
            Some(color) => (Some(color), AccentSource::Portal),
            None => (theme_accent_bg, AccentSource::Theme),
        }
    } else if let Some(color) = gtk_settings_accent(&settings) {
        (Some(color), AccentSource::GtkSettings)
    } else {
        (theme_accent_bg, AccentSource::Theme)
    };
    let accent_fg = match accent_source {
        AccentSource::Theme => theme_accent_fg,
        _ => accent_bg
            .and_then(|accent| {
                best_contrast_foreground(
                    accent,
                    &[
                        native_selected_fg,
                        fg,
                        text,
                        lookup("theme_unfocused_fg_color"),
                        bg,
                        base,
                    ],
                )
            })
            .or(theme_accent_fg),
    };
    let (selected_bg, selected_fg) = if semantic_override {
        (
            accent_bg.or(native_selected_bg),
            accent_fg.or(native_selected_fg),
        )
    } else {
        (native_selected_bg, native_selected_fg)
    };

    let is_dark = prefer_dark
        || matches!(scheme, gtk::InterfaceColorScheme::Dark)
        || bg.is_some_and(|color| color.luminance() < 0.35);

    ThemePalette {
        theme_name,
        icon_theme_name,
        prefer_dark,
        color_scheme,
        is_dark,
        fg,
        bg,
        base,
        text,
        selected_bg,
        selected_fg,
        accent_bg,
        accent_fg,
        accent_source,
        insensitive_bg: lookup("insensitive_bg_color"),
        insensitive_fg: lookup("insensitive_fg_color"),
        insensitive_base: lookup("insensitive_base_color"),
        unfocused_fg: lookup("theme_unfocused_fg_color"),
        unfocused_bg: lookup("theme_unfocused_bg_color"),
        unfocused_base: lookup("theme_unfocused_base_color"),
        unfocused_selected_bg: lookup("theme_unfocused_selected_bg_color"),
        unfocused_selected_fg: lookup("theme_unfocused_selected_fg_color"),
        borders: lookup("borders"),
        unfocused_borders: lookup("unfocused_borders"),
        warning: lookup("warning_color"),
        error: lookup("error_color"),
        success: lookup("success_color"),
        content_view_bg: lookup("content_view_bg"),
        text_view_bg: lookup("text_view_bg"),
        window_bg,
        window_fg,
        view_bg,
        view_fg,
        headerbar_bg,
        headerbar_fg,
        sidebar_bg,
        sidebar_fg,
        secondary_sidebar_bg,
        secondary_sidebar_fg,
        card_bg,
        card_fg,
        popover_bg,
        popover_fg,
        dialog_bg,
        dialog_fg,
        destructive_bg: lookup("destructive_bg_color"),
        destructive_fg: lookup("destructive_fg_color"),
        error_bg: lookup("error_bg_color"),
        error_fg: lookup("error_fg_color"),
        semantic_override,
    }
}

/// Whether the active GTK theme is the stock built-in one whose CSS uses
/// literal colours rather than the semantic libadwaita roles.
pub fn is_stock_gtk_theme(theme_name: &str) -> bool {
    matches!(
        theme_name.to_ascii_lowercase().as_str(),
        "" | "adwaita" | "adwaita-dark" | "default" | "default-dark"
    )
}

/// CSS loaded only when the desktop exposes an accent colour through GTK or
/// the XDG portal. It overrides GTK's selected/accent colour roles with that
/// exact colour and an accessible foreground taken from the active theme
/// palette; all other theme colours are untouched. When no accent is exposed
/// this returns an empty string, leaving the active GTK theme unmodified.
pub fn accent_css(palette: &ThemePalette, accent: PaletteColor) -> String {
    let mut css = String::new();
    let accent_hex = accent.hex();
    let _ = writeln!(css, "@define-color accent_color {accent_hex};");
    let _ = writeln!(css, "@define-color accent_bg_color {accent_hex};");
    let _ = writeln!(css, "@define-color theme_selected_bg_color {accent_hex};");
    let _ = writeln!(
        css,
        "@define-color theme_unfocused_selected_bg_color {accent_hex};"
    );
    if let Some(fg) = palette.accent_fg {
        let fg_hex = fg.hex();
        let _ = writeln!(css, "@define-color accent_fg_color {fg_hex};");
        let _ = writeln!(css, "@define-color theme_selected_fg_color {fg_hex};");
        let _ = writeln!(
            css,
            "@define-color theme_unfocused_selected_fg_color {fg_hex};"
        );
    }
    css
}

/// Directory holding GTK4 user configuration and desktop-generated CSS
/// fragments (for example DankMaterialShell's `dank-colors.css`).
pub fn gtk_config_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })?;
    Some(base.join("gtk-4.0"))
}

/// Path to a desktop-generated GTK colour fragment that only defines the
/// libadwaita-style semantic roles. DMS writes `dank-colors.css` here and,
/// when its GTK integration is applied, imports it from `gtk.css`.
pub fn semantic_palette_fragment_path() -> Option<PathBuf> {
    let path = gtk_config_dir()?.join("dank-colors.css");
    path.is_file().then_some(path)
}

/// Load (or clear) the desktop semantic colour fragment for the stock GTK
/// theme. It is deliberately ignored for real third-party GTK themes, which
/// must remain in control of their own native styling.
pub fn sync_semantic_palette_fragment(provider: &gtk::CssProvider, stock_theme: bool) -> bool {
    if stock_theme
        && let Some(path) = semantic_palette_fragment_path()
        && let Ok(css) = std::fs::read_to_string(&path)
    {
        provider.load_from_string(&css);
        return true;
    }
    provider.load_from_string("");
    false
}

/// Colour-role bridge for GTK's built-in Default theme. Once the desktop's
/// semantic palette is active, every rule below references only the exact
/// colours extracted from that palette (via the `@hpf_*` aliases generated by
/// [`ThemePalette::palette_css`]); no colour literal is defined here.
const SEMANTIC_LAYER_CSS: &str = r#"
/* Root windows and dialogs */
window.background,
window.csd,
window.dialog {
    color: @hpf_window_fg;
    background-color: @hpf_window_bg;
}
window.background:backdrop {
    color: @hpf_window_fg;
    background-color: @hpf_window_bg;
}
/* Content views */
.view,
gridview.hyprfiles-view,
columnview.hyprfiles-list,
listview,
list {
    color: @hpf_view_fg;
    background-color: @hpf_view_bg;
    border-color: @hpf_border;
}
.hyprfiles-pane,
.hyprfiles-pane > stack,
.hyprfiles-pane-scroll {
    color: @hpf_view_fg;
    background-color: @hpf_view_bg;
}
textview > text {
    color: @hpf_view_fg;
    background-color: @hpf_view_bg;
}
textview > border {
    background-color: @hpf_view_bg;
}
/* Header bar */
headerbar,
headerbar:backdrop,
.titlebar:not(headerbar) {
    color: @hpf_headerbar_fg;
    background-color: @hpf_headerbar_bg;
    background-image: none;
    border-color: @hpf_border;
    box-shadow: none;
}
headerbar label,
headerbar .title,
headerbar .subtitle {
    color: @hpf_headerbar_fg;
}
windowcontrols button > image {
    background-color: transparent;
}
windowcontrols button:hover > image {
    background-color: alpha(@hpf_headerbar_fg, 0.12);
}
windowcontrols button:active > image,
windowcontrols button:checked > image {
    background-color: alpha(@hpf_headerbar_fg, 0.22);
}
/* Push buttons */
button {
    color: @hpf_window_fg;
    background-color: alpha(@hpf_window_fg, 0.08);
    background-image: none;
    border-color: alpha(@hpf_window_fg, 0.14);
    box-shadow: none;
}
button:hover {
    color: @hpf_window_fg;
    background-color: alpha(@hpf_window_fg, 0.14);
    background-image: none;
    border-color: alpha(@hpf_window_fg, 0.20);
    box-shadow: none;
}
button:active,
button:checked,
button:checked:hover {
    color: @hpf_window_fg;
    background-color: alpha(@hpf_window_fg, 0.20);
    background-image: none;
    border-color: alpha(@hpf_window_fg, 0.24);
    box-shadow: none;
}
button:disabled {
    color: alpha(@hpf_window_fg, 0.45);
    background-color: transparent;
    background-image: none;
    border-color: alpha(@hpf_window_fg, 0.08);
    box-shadow: none;
}
button.flat,
button.sidebar-button {
    color: inherit;
    background-color: transparent;
    background-image: none;
    border-color: transparent;
    box-shadow: none;
}
button.flat:hover,
button.sidebar-button:hover {
    color: inherit;
    background-color: alpha(@hpf_window_fg, 0.10);
    background-image: none;
    border-color: transparent;
    box-shadow: none;
}
button.flat:active,
button.flat:checked,
button.sidebar-button:active,
button.sidebar-button:checked {
    color: inherit;
    background-color: alpha(@hpf_window_fg, 0.16);
    background-image: none;
    border-color: transparent;
    box-shadow: none;
}
button.suggested-action {
    color: @hpf_accent_fg;
    background-color: @hpf_accent_bg;
    background-image: none;
    border-color: @hpf_accent_bg;
    box-shadow: none;
}
button.suggested-action:hover {
    color: @hpf_accent_fg;
    background-color: alpha(@hpf_accent_bg, 0.90);
    background-image: none;
    border-color: alpha(@hpf_accent_bg, 0.90);
    box-shadow: none;
}
button.suggested-action:active {
    color: @hpf_accent_fg;
    background-color: alpha(@hpf_accent_bg, 0.80);
    background-image: none;
    border-color: @hpf_accent_bg;
    box-shadow: none;
}
button.destructive-action {
    color: @hpf_destructive_fg;
    background-color: @hpf_destructive_bg;
    background-image: none;
    border-color: @hpf_destructive_bg;
    box-shadow: none;
}
button.destructive-action:hover {
    color: @hpf_destructive_fg;
    background-color: alpha(@hpf_destructive_bg, 0.90);
    background-image: none;
    border-color: alpha(@hpf_destructive_bg, 0.90);
    box-shadow: none;
}
button.destructive-action:active {
    color: @hpf_destructive_fg;
    background-color: alpha(@hpf_destructive_bg, 0.80);
    background-image: none;
    border-color: @hpf_destructive_bg;
    box-shadow: none;
}
button.suggested-action label,
button.destructive-action label {
    color: inherit;
}
/* Entries and text fields */
entry,
spinbutton:not(.vertical),
spinbutton.vertical > text,
dropdown > button,
combobox > box > button {
    color: @hpf_view_fg;
    background-color: @hpf_view_bg;
    background-image: none;
    border-color: @hpf_border;
    box-shadow: none;
}
entry:focus-within,
spinbutton:focus-within:not(.vertical),
spinbutton.vertical > text:focus-within {
    border-color: @hpf_accent_bg;
    box-shadow: 0 0 0 1px alpha(@hpf_accent_bg, 0.65);
}
entry:disabled,
spinbutton:disabled:not(.vertical) {
    color: alpha(@hpf_view_fg, 0.45);
    background-color: alpha(@hpf_view_bg, 0.65);
    border-color: @hpf_border;
}
entry > text > placeholder,
spinbutton > text > placeholder {
    color: alpha(@hpf_view_fg, 0.58);
}
entry > text > selection:focus-within,
spinbutton > text > selection:focus-within,
textview > text > selection:focus-within {
    color: @hpf_accent_fg;
    background-color: @hpf_accent_bg;
}
/* Sidebar and tabs */
.hyprfiles-sidebar,
.hyprfiles-sidebar > viewport {
    color: @hpf_sidebar_fg;
    background-color: @hpf_sidebar_bg;
}
button.hyprfiles-sidebar-row {
    color: @hpf_sidebar_fg;
    background-color: transparent;
    background-image: none;
    border-color: transparent;
    box-shadow: none;
}
button.hyprfiles-sidebar-row:hover {
    color: @hpf_sidebar_fg;
    background-color: alpha(@hpf_sidebar_fg, 0.09);
    background-image: none;
    border-color: transparent;
    box-shadow: none;
}
button.hyprfiles-sidebar-row image,
button.hyprfiles-sidebar-row label {
    color: @hpf_sidebar_fg;
}
button.hyprfiles-sidebar-row.active-place,
button.hyprfiles-sidebar-row.active-place:hover,
button.hyprfiles-sidebar-row.active-place:active {
    color: @hpf_accent_fg;
    background-color: @hpf_accent_bg;
    background-image: none;
    border-color: transparent;
    box-shadow: none;
}
button.hyprfiles-sidebar-row.active-place image,
button.hyprfiles-sidebar-row.active-place label {
    color: @hpf_accent_fg;
}
button.hyprfiles-tab {
    color: @hpf_window_fg;
    background-color: transparent;
    background-image: none;
    border-color: transparent;
    box-shadow: none;
}
button.hyprfiles-tab:hover {
    color: @hpf_window_fg;
    background-color: alpha(@hpf_window_fg, 0.10);
    background-image: none;
    border-color: transparent;
    box-shadow: none;
}
button.hyprfiles-tab-active,
button.hyprfiles-tab-active:hover,
button.hyprfiles-tab-active:active {
    color: @hpf_accent_fg;
    background-color: @hpf_accent_bg;
    background-image: none;
    border-color: transparent;
    box-shadow: none;
}
button.hyprfiles-tab-active label {
    color: @hpf_accent_fg;
}
.hyprfiles-tabbar,
.hyprfiles-statusbar,
.hyprfiles-transfers,
.hyprfiles-searchbar,
.hyprfiles-inspector,
.hyprfiles-transfers-list {
    color: @hpf_window_fg;
    background-color: @hpf_window_bg;
}
.hyprfiles-tabbar,
.hyprfiles-statusbar,
.hyprfiles-transfers,
.hyprfiles-list-header {
    border-color: @hpf_border;
}
/* Popovers, menus and tooltips */
popover.background > arrow,
popover.background > contents,
popover.menu > arrow,
popover.menu.background > contents {
    color: @hpf_popover_fg;
    background-color: @hpf_popover_bg;
    background-image: none;
    border-color: @hpf_border;
}
popover.background > contents > list,
popover.background > contents > .view {
    color: @hpf_popover_fg;
    background-color: transparent;
}
popover.background separator,
popover.menu.background separator {
    background-color: alpha(@hpf_popover_fg, 0.16);
}
popover.menu modelbutton {
    color: @hpf_popover_fg;
}
popover.menu modelbutton:hover,
modelbutton.flat:hover {
    color: @hpf_popover_fg;
    background-color: alpha(@hpf_popover_fg, 0.10);
}
popover.menu modelbutton:selected,
modelbutton.flat:selected {
    color: @hpf_popover_fg;
    background-color: alpha(@hpf_popover_fg, 0.16);
}
tooltip.background {
    color: @hpf_popover_fg;
    background-color: @hpf_popover_bg;
    border-color: @hpf_border;
}
/* Selection across stock widgets */
.view:selected,
.view:selected:focus,
gridview > child:selected,
gridview > child:selected:focus,
columnview.view:selected,
columnview.view:selected:focus,
row:selected,
row:selected:focus,
listview > row:selected,
iconview:selected,
label:selected {
    color: @hpf_accent_fg;
    background-color: @hpf_accent_bg;
}
listview > row.activatable:hover,
row.activatable:hover {
    background-color: alpha(@hpf_accent_bg, 0.15);
}
/* Separators and scrolling */
separator {
    background-color: alpha(@hpf_window_fg, 0.15);
}
paned > separator {
    background-color: transparent;
    background-image: image(@hpf_border);
}
paned > separator.wide {
    background-color: @hpf_window_bg;
    background-image: image(@hpf_border), image(@hpf_border);
}
paned > separator:selected {
    background-image: image(@hpf_accent_bg);
}
scrollbar {
    background-color: transparent;
    border-color: transparent;
}
scrollbar > range > trough > slider {
    background-color: alpha(@hpf_window_fg, 0.32);
}
scrollbar > range > trough > slider:hover {
    background-color: alpha(@hpf_window_fg, 0.50);
}
scrollbar > range > trough > slider:hover:active {
    background-color: @hpf_accent_bg;
}
/* Checks, radios, switches and progress */
check,
radio {
    color: @hpf_accent_fg;
    background-color: @hpf_view_bg;
    background-image: none;
    border-color: @hpf_border;
    box-shadow: none;
}
check:hover,
radio:hover {
    border-color: @hpf_accent_bg;
}
check:checked,
radio:checked,
check:checked:hover,
radio:checked:hover {
    color: @hpf_accent_fg;
    background-color: @hpf_accent_bg;
    background-image: none;
    border-color: @hpf_accent_bg;
}
check:disabled,
radio:disabled {
    color: alpha(@hpf_window_fg, 0.45);
}
switch {
    color: @hpf_window_fg;
    background-color: alpha(@hpf_window_fg, 0.15);
    border-color: @hpf_border;
}
switch:checked {
    color: @hpf_accent_fg;
    background-color: @hpf_accent_bg;
    border-color: @hpf_accent_bg;
}
switch > slider {
    color: @hpf_window_fg;
    background-color: @hpf_window_fg;
    background-image: none;
    border-color: @hpf_border;
}
switch:checked > slider {
    color: @hpf_accent_fg;
    border-color: @hpf_accent_bg;
}
progressbar > trough {
    background-color: alpha(@hpf_window_fg, 0.15);
    border-color: @hpf_border;
}
progressbar > trough > progress {
    background-color: @hpf_accent_bg;
    border-color: @hpf_accent_bg;
}
spinner {
    color: @hpf_accent_bg;
}
label.error,
.hyprfiles-error-text {
    color: @hpf_destructive_bg;
}
label:disabled {
    color: alpha(@hpf_window_fg, 0.45);
}
button:focus:focus-visible,
entry:focus:focus-visible,
row:focus:focus-visible,
checkbutton:focus:focus-visible,
switch:focus:focus-visible {
    outline-color: alpha(@hpf_accent_bg, 0.80);
}
"#;

impl ThemePalette {
    /// Build the dynamic CSS provider contents: aliases for the exact palette
    /// colours plus, when the stock GTK theme cannot consume the desktop's
    /// semantic roles itself, the semantic role bridge.
    pub fn palette_css(&self) -> String {
        let mut css = String::new();
        let pick = |semantic: Option<PaletteColor>, fallback: Option<PaletteColor>| {
            if self.semantic_override {
                semantic.or(fallback)
            } else {
                fallback
            }
        };
        let window_bg = pick(self.window_bg, self.bg);
        let window_fg = pick(self.window_fg, self.fg);
        let view_bg = pick(self.view_bg, self.base.or(self.bg));
        let view_fg = pick(self.view_fg, self.text.or(self.fg));
        let headerbar_bg = pick(self.headerbar_bg.or(self.window_bg), self.bg);
        let headerbar_fg = pick(self.headerbar_fg.or(self.window_fg), self.fg);
        let sidebar_bg = pick(
            self.sidebar_bg
                .or(self.secondary_sidebar_bg)
                .or(self.window_bg),
            self.bg,
        );
        let sidebar_fg = pick(
            self.sidebar_fg
                .or(self.secondary_sidebar_fg)
                .or(self.window_fg),
            self.fg,
        );
        let card_bg = pick(
            self.card_bg
                .or(self.popover_bg)
                .or(self.view_bg)
                .or(self.window_bg),
            self.base.or(self.bg),
        );
        let card_fg = pick(
            self.card_fg
                .or(self.popover_fg)
                .or(self.view_fg)
                .or(self.window_fg),
            self.text.or(self.fg),
        );
        let popover_bg = pick(
            self.popover_bg
                .or(self.card_bg)
                .or(self.view_bg)
                .or(self.window_bg),
            self.base.or(self.bg),
        );
        let popover_fg = pick(
            self.popover_fg
                .or(self.card_fg)
                .or(self.view_fg)
                .or(self.window_fg),
            self.text.or(self.fg),
        );
        let dialog_bg = pick(self.dialog_bg.or(self.window_bg), self.bg);
        let dialog_fg = pick(self.dialog_fg.or(self.window_fg), self.fg);
        let accent_bg = self.accent_bg.or(self.selected_bg);
        let accent_fg = self.accent_fg.or(self.selected_fg);
        let destructive_bg = self
            .destructive_bg
            .or(self.error_bg)
            .or(self.error)
            .or(accent_bg);
        let destructive_fg = self
            .destructive_fg
            .or(self.error_fg)
            .or(accent_fg)
            .or(self.fg);
        let warning = self.warning.or(accent_bg);
        let success = self.success.or(accent_bg);
        let border = if self.semantic_override {
            window_fg
                .zip(window_bg)
                .map(|(fg, bg)| fg.mix(bg, 0.20))
                .or(self.borders)
        } else {
            self.borders
                .or_else(|| self.fg.zip(self.bg).map(|(fg, bg)| fg.mix(bg, 0.20)))
        };

        let mut define = |name: &str, color: Option<PaletteColor>| {
            let value = color
                .map(PaletteColor::hex)
                .unwrap_or_else(|| "transparent".to_string());
            let _ = writeln!(css, "@define-color {name} {value};");
        };
        define("hpf_window_bg", window_bg);
        define("hpf_window_fg", window_fg);
        define("hpf_view_bg", view_bg);
        define("hpf_view_fg", view_fg);
        define("hpf_headerbar_bg", headerbar_bg);
        define("hpf_headerbar_fg", headerbar_fg);
        define("hpf_sidebar_bg", sidebar_bg);
        define("hpf_sidebar_fg", sidebar_fg);
        define("hpf_card_bg", card_bg);
        define("hpf_card_fg", card_fg);
        define("hpf_popover_bg", popover_bg);
        define("hpf_popover_fg", popover_fg);
        define("hpf_dialog_bg", dialog_bg);
        define("hpf_dialog_fg", dialog_fg);
        define("hpf_accent_bg", accent_bg);
        define("hpf_accent_fg", accent_fg);
        define("hpf_destructive_bg", destructive_bg);
        define("hpf_destructive_fg", destructive_fg);
        define("hpf_warning", warning);
        define("hpf_success", success);
        define("hpf_border", border);
        if self.semantic_override {
            css.push_str(SEMANTIC_LAYER_CSS);
        }
        css
    }

    /// Application icon SVG recoloured from the extracted theme palette. The
    /// background and ink use the effective accent colour, the folder paper
    /// uses the accent foreground, and the gradient mixes two extracted theme
    /// colours. Returns `None` when the theme lacks the required colours so no
    /// invented fallback icon is produced.
    pub fn icon_svg(&self) -> Option<String> {
        let accent = self.accent_bg?;
        let paper = self.accent_fg.or(self.selected_fg).or(self.fg)?;
        let gradient_end = accent.mix(self.bg.unwrap_or(accent), 0.45).hex();
        let paper_soft = paper.mix(self.base.unwrap_or(paper), 0.25).hex();
        let ink_soft = accent.mix(paper, 0.45).hex();
        Some(format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128" viewBox="0 0 128 128" role="img" aria-label="HyprFiles icon">
  <defs>
    <linearGradient id="bg" x1="0" y1="0" x2="1" y2="1">
      <stop offset="0" stop-color="{accent_hex}"/>
      <stop offset="1" stop-color="{gradient_end}"/>
    </linearGradient>
    <linearGradient id="paper" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="{paper_hex}"/>
      <stop offset="1" stop-color="{paper_soft}"/>
    </linearGradient>
  </defs>
  <rect x="8" y="8" width="112" height="112" rx="26" fill="url(#bg)"/>
  <path d="M26 46a9 9 0 0 1 9-9h23l9 10h26a9 9 0 0 1 9 9v32a9 9 0 0 1-9 9H35a9 9 0 0 1-9-9V46z" fill="url(#paper)"/>
  <rect x="62.5" y="56" width="3" height="27" rx="1.5" fill="{accent_hex}" opacity="0.85"/>
  <rect x="36" y="58" width="18" height="6" rx="3" fill="{accent_hex}" opacity="0.72"/>
  <rect x="36" y="71" width="13" height="6" rx="3" fill="{ink_soft}" opacity="0.62"/>
  <rect x="72" y="58" width="20" height="6" rx="3" fill="{accent_hex}" opacity="0.72"/>
  <rect x="72" y="71" width="14" height="6" rx="3" fill="{ink_soft}" opacity="0.62"/>
</svg>
"##,
            accent_hex = accent.hex(),
            gradient_end = gradient_end,
            paper_hex = paper.hex(),
            paper_soft = paper_soft,
            ink_soft = ink_soft,
        ))
    }
}

/// Write a palette-specific application icon into the cache directory, add the
/// directory to the current icon theme search path, and return the icon name
/// and file path. The file name embeds a hash of the SVG so a new palette
/// produces a new icon name that GTK will not serve from its lookup cache.
pub fn write_theme_icon(palette: &ThemePalette, cache_dir: &Path) -> Option<(String, PathBuf)> {
    let svg = palette.icon_svg()?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    svg.hash(&mut hasher);
    let hash = hasher.finish();
    let dir = cache_dir.join("theme-icons");
    std::fs::create_dir_all(&dir).ok()?;
    let name = format!("hyprfiles-theme-{hash:016x}");
    let path = dir.join(format!("{name}.svg"));
    if !path.exists() {
        std::fs::write(&path, svg).ok()?;
    }
    if let Some(display) = gdk::Display::default() {
        gtk::IconTheme::for_display(&display).add_search_path(&dir);
    }
    Some((name, path))
}

// ---- XDG Desktop Portal Settings interface ----

/// Connect to the XDG Desktop Portal Settings interface on the session bus.
/// Returns `None` when no session bus is available.
pub fn create_portal_proxy() -> Option<gio::DBusProxy> {
    gio::DBusProxy::for_bus_sync(
        gio::BusType::Session,
        gio::DBusProxyFlags::NONE,
        None,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
        gio::Cancellable::NONE,
    )
    .ok()
}

/// Unwrap nested variants and single-element tuples produced by D-Bus method
/// replies and signal payloads.
fn unwrap_single(mut value: glib::Variant) -> glib::Variant {
    loop {
        let type_name = value.type_().as_str();
        if type_name == "v" {
            match value.get::<glib::Variant>() {
                Some(inner) => {
                    value = inner;
                    continue;
                }
                None => return value,
            }
        }
        if type_name.starts_with('(') && type_name.ends_with(')') && value.n_children() == 1 {
            value = value.child_value(0);
            continue;
        }
        return value;
    }
}

fn read_portal_setting(
    proxy: &gio::DBusProxy,
    namespace: &str,
    key: &str,
) -> Option<glib::Variant> {
    let parameters = (namespace, key).to_variant();
    // Portal Settings v2 exposes ReadOne; older portals only implement Read.
    for method in ["ReadOne", "Read"] {
        if let Ok(reply) = proxy.call_sync(
            method,
            Some(&parameters),
            gio::DBusCallFlags::NONE,
            1000,
            gio::Cancellable::NONE,
        ) {
            return Some(unwrap_single(reply));
        }
    }
    None
}

/// Parse the value of the `org.freedesktop.appearance accent-color` setting,
/// which the portal exposes as `(ddd)` RGB components in 0.0..=1.0.
pub fn parse_portal_accent(value: &glib::Variant) -> Option<PaletteColor> {
    let inner = unwrap_single(value.clone());
    let (r, g, b) = inner.get::<(f64, f64, f64)>()?;
    Some(PaletteColor::rgb(
        PaletteColor::channel(r),
        PaletteColor::channel(g),
        PaletteColor::channel(b),
    ))
}

/// Parse the value of the `org.freedesktop.appearance color-scheme` setting
/// (`0` = no preference, `1` = dark, `2` = light).
pub fn parse_portal_color_scheme(value: &glib::Variant) -> Option<u32> {
    unwrap_single(value.clone()).get::<u32>()
}

/// Read the desktop accent colour from the XDG Desktop Portal, if exposed.
pub fn read_portal_accent(proxy: &gio::DBusProxy) -> Option<PaletteColor> {
    let value = read_portal_setting(proxy, PORTAL_APPEARANCE_NAMESPACE, PORTAL_ACCENT_KEY)?;
    parse_portal_accent(&value)
}

/// Read the desktop colour-scheme preference from the XDG Desktop Portal.
pub fn read_portal_color_scheme(proxy: &gio::DBusProxy) -> Option<u32> {
    let value = read_portal_setting(proxy, PORTAL_APPEARANCE_NAMESPACE, PORTAL_COLOR_SCHEME_KEY)?;
    parse_portal_color_scheme(&value)
}

/// Parse the payload of the portal `SettingChanged(namespace, key, value)`
/// signal.
pub fn parse_setting_changed(
    parameters: &glib::Variant,
) -> Option<(String, String, glib::Variant)> {
    if parameters.n_children() != 3 {
        return None;
    }
    let namespace = parameters.child_value(0).get::<String>()?;
    let key = parameters.child_value(1).get::<String>()?;
    let value = parameters.child_value(2);
    Some((namespace, key, value))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accents_css_for(accent: Option<PaletteColor>, source: AccentSource) -> String {
        let palette = ThemePalette {
            theme_name: "TestTheme".to_string(),
            icon_theme_name: "TestIcons".to_string(),
            prefer_dark: false,
            color_scheme: "default".to_string(),
            is_dark: false,
            fg: Some(PaletteColor::rgb(0x12, 0x34, 0x56)),
            bg: Some(PaletteColor::rgb(0xab, 0xcd, 0xef)),
            base: Some(PaletteColor::rgb(0xf0, 0xf0, 0xf0)),
            text: Some(PaletteColor::rgb(0x00, 0x00, 0x00)),
            selected_bg: Some(PaletteColor::rgb(0x33, 0x66, 0x99)),
            selected_fg: Some(PaletteColor::rgb(0xff, 0xff, 0xff)),
            accent_bg: accent,
            accent_fg: Some(PaletteColor::rgb(0x11, 0x11, 0x11)),
            accent_source: source,
            insensitive_bg: None,
            insensitive_fg: None,
            insensitive_base: None,
            unfocused_fg: None,
            unfocused_bg: None,
            unfocused_base: None,
            unfocused_selected_bg: None,
            unfocused_selected_fg: None,
            borders: Some(PaletteColor::rgb(0x22, 0x22, 0x22)),
            unfocused_borders: None,
            warning: None,
            error: None,
            success: None,
            content_view_bg: None,
            text_view_bg: None,
            window_bg: None,
            window_fg: None,
            view_bg: None,
            view_fg: None,
            headerbar_bg: None,
            headerbar_fg: None,
            card_bg: None,
            card_fg: None,
            popover_bg: None,
            popover_fg: None,
            sidebar_bg: None,
            sidebar_fg: None,
            secondary_sidebar_bg: None,
            secondary_sidebar_fg: None,
            dialog_bg: None,
            dialog_fg: None,
            destructive_bg: None,
            destructive_fg: None,
            error_bg: None,
            error_fg: None,
            semantic_override: false,
        };
        match (accent, source) {
            (Some(color), AccentSource::Portal | AccentSource::GtkSettings) => {
                accent_css(&palette, color)
            }
            _ => String::new(),
        }
    }

    #[test]
    fn palette_colors_mix_and_format() {
        let a = PaletteColor::rgb(0x10, 0x20, 0x30);
        let b = PaletteColor::rgb(0x90, 0xa0, 0xb0);
        assert_eq!(a.hex(), "#102030");
        assert_eq!(b.hex(), "#90a0b0");
        assert_eq!(a.mix(b, 0.0), a);
        assert_eq!(a.mix(b, 1.0), b);
        assert_eq!(a.mix(b, 0.5), PaletteColor::rgb(0x50, 0x60, 0x70));
        assert!(PaletteColor::rgb(0, 0, 0).luminance() < 0.01);
        assert!(PaletteColor::rgb(255, 255, 255).luminance() > 0.99);
    }

    #[test]
    fn accent_css_only_overrides_accent_roles_with_exact_colours() {
        let accent = PaletteColor::rgb(0xc8, 0x88, 0x00);
        let css = accents_css_for(Some(accent), AccentSource::Portal);
        assert!(css.contains("@define-color theme_selected_bg_color #c88800;"));
        assert!(css.contains("@define-color theme_selected_fg_color #111111;"));
        assert!(css.contains("@define-color accent_bg_color #c88800;"));
        assert!(!css.contains("theme_bg_color"));
        assert!(!css.contains("theme_fg_color"));
    }

    #[test]
    fn accent_css_is_empty_when_no_system_accent_is_exposed() {
        let accent = PaletteColor::rgb(0xc8, 0x88, 0x00);
        assert!(accents_css_for(Some(accent), AccentSource::Theme).is_empty());
        assert!(accents_css_for(None, AccentSource::Portal).is_empty());
    }

    #[test]
    fn icon_svg_recolours_with_palette_and_requires_theme_colours() {
        let base = ThemePalette {
            theme_name: "TestTheme".to_string(),
            icon_theme_name: "TestIcons".to_string(),
            prefer_dark: false,
            color_scheme: "default".to_string(),
            is_dark: false,
            fg: Some(PaletteColor::rgb(0x12, 0x34, 0x56)),
            bg: Some(PaletteColor::rgb(0xab, 0xcd, 0xef)),
            base: Some(PaletteColor::rgb(0xf0, 0xf0, 0xf0)),
            text: Some(PaletteColor::rgb(0x00, 0x00, 0x00)),
            selected_bg: Some(PaletteColor::rgb(0x33, 0x66, 0x99)),
            selected_fg: Some(PaletteColor::rgb(0xff, 0xff, 0xff)),
            accent_bg: Some(PaletteColor::rgb(0x11, 0x22, 0x33)),
            accent_fg: Some(PaletteColor::rgb(0xff, 0xff, 0xff)),
            accent_source: AccentSource::Theme,
            insensitive_bg: None,
            insensitive_fg: None,
            insensitive_base: None,
            unfocused_fg: None,
            unfocused_bg: None,
            unfocused_base: None,
            unfocused_selected_bg: None,
            unfocused_selected_fg: None,
            borders: None,
            unfocused_borders: None,
            warning: None,
            error: None,
            success: None,
            content_view_bg: None,
            text_view_bg: None,
            window_bg: None,
            window_fg: None,
            view_bg: None,
            view_fg: None,
            headerbar_bg: None,
            headerbar_fg: None,
            card_bg: None,
            card_fg: None,
            popover_bg: None,
            popover_fg: None,
            sidebar_bg: None,
            sidebar_fg: None,
            secondary_sidebar_bg: None,
            secondary_sidebar_fg: None,
            dialog_bg: None,
            dialog_fg: None,
            destructive_bg: None,
            destructive_fg: None,
            error_bg: None,
            error_fg: None,
            semantic_override: false,
        };
        let first = base.icon_svg().expect("icon");
        assert!(first.contains("#112233"));
        let second = ThemePalette {
            accent_bg: Some(PaletteColor::rgb(0xaa, 0xbb, 0xcc)),
            ..base.clone()
        }
        .icon_svg()
        .expect("icon");
        assert!(second.contains("#aabbcc"));
        assert_ne!(first, second);
        let missing = ThemePalette {
            accent_bg: None,
            accent_fg: None,
            selected_fg: None,
            fg: None,
            ..base
        };
        assert!(missing.icon_svg().is_none());
    }

    #[test]
    fn portal_accent_and_scheme_variants_parse() {
        let rgb = (0.25f64, 0.5, 0.75).to_variant();
        // ReadOne returns a tuple containing a variant, and the setting itself
        // is a variant wrapping the (ddd) struct.
        let body = ((rgb.to_variant(),),).to_variant();
        assert_eq!(
            parse_portal_accent(&body),
            Some(PaletteColor::rgb(64, 128, 191))
        );

        let scheme_body = ((2u32.to_variant(),),).to_variant();
        assert_eq!(parse_portal_color_scheme(&scheme_body), Some(2));
        assert_eq!(
            parse_portal_accent(&(0.0f64, 0.0, 0.0).to_variant()),
            Some(PaletteColor::rgb(0, 0, 0))
        );
    }

    #[test]
    fn portal_setting_changed_signal_payload_parses() {
        let value = (0.9f64, 0.8, 0.1).to_variant();
        let params = (
            PORTAL_APPEARANCE_NAMESPACE,
            PORTAL_ACCENT_KEY,
            value.to_variant(),
        )
            .to_variant();
        let (namespace, key, parsed_value) = parse_setting_changed(&params).expect("payload");
        assert_eq!(namespace, PORTAL_APPEARANCE_NAMESPACE);
        assert_eq!(key, PORTAL_ACCENT_KEY);
        assert_eq!(
            parse_portal_accent(&parsed_value),
            Some(PaletteColor::rgb(230, 204, 26))
        );
    }

    #[test]
    fn contrast_choice_uses_only_provided_candidates() {
        let accent = PaletteColor::rgb(0xf6, 0xd3, 0x2d); // yellow
        let white = PaletteColor::rgb(0xff, 0xff, 0xff);
        let black = PaletteColor::rgb(0x10, 0x10, 0x10);
        let chosen = best_contrast_foreground(accent, &[Some(white), Some(black), None]);
        assert_eq!(chosen, Some(black));
        assert_eq!(best_contrast_foreground(accent, &[None, None]), None);
    }

    #[test]
    fn stock_gtk_theme_detection() {
        assert!(is_stock_gtk_theme(""));
        assert!(is_stock_gtk_theme("Adwaita"));
        assert!(is_stock_gtk_theme("adwaita-dark"));
        assert!(is_stock_gtk_theme("Default"));
        assert!(!is_stock_gtk_theme("YellowDark"));
        assert!(!is_stock_gtk_theme("HighContrast"));
    }

    fn semantic_sample() -> ThemePalette {
        ThemePalette {
            theme_name: "Adwaita".to_string(),
            icon_theme_name: "Adwaita".to_string(),
            prefer_dark: false,
            color_scheme: "dark".to_string(),
            is_dark: true,
            fg: Some(PaletteColor::rgb(0xf5, 0xdd, 0xff)),
            bg: Some(PaletteColor::rgb(0x27, 0x0d, 0x38)),
            base: Some(PaletteColor::rgb(0x1f, 0x07, 0x2f)),
            text: Some(PaletteColor::rgb(0xf5, 0xdd, 0xff)),
            selected_bg: Some(PaletteColor::rgb(0xc3, 0x9b, 0xff)),
            selected_fg: Some(PaletteColor::rgb(0x41, 0x00, 0x84)),
            accent_bg: Some(PaletteColor::rgb(0xc3, 0x9b, 0xff)),
            accent_fg: Some(PaletteColor::rgb(0x41, 0x00, 0x84)),
            accent_source: AccentSource::Theme,
            insensitive_bg: None,
            insensitive_fg: None,
            insensitive_base: None,
            unfocused_fg: None,
            unfocused_bg: None,
            unfocused_base: None,
            unfocused_selected_bg: None,
            unfocused_selected_fg: None,
            borders: Some(PaletteColor::rgb(0x1b, 0x1b, 0x1b)),
            unfocused_borders: None,
            warning: None,
            error: Some(PaletteColor::rgb(0xff, 0x6e, 0x84)),
            success: None,
            content_view_bg: None,
            text_view_bg: None,
            window_bg: Some(PaletteColor::rgb(0x27, 0x0d, 0x38)),
            window_fg: Some(PaletteColor::rgb(0xf5, 0xdd, 0xff)),
            view_bg: Some(PaletteColor::rgb(0x1f, 0x07, 0x2f)),
            view_fg: Some(PaletteColor::rgb(0xf5, 0xdd, 0xff)),
            headerbar_bg: Some(PaletteColor::rgb(0x27, 0x0d, 0x38)),
            headerbar_fg: Some(PaletteColor::rgb(0xf5, 0xdd, 0xff)),
            sidebar_bg: Some(PaletteColor::rgb(0x2e, 0x12, 0x41)),
            sidebar_fg: Some(PaletteColor::rgb(0xf5, 0xdd, 0xff)),
            secondary_sidebar_bg: None,
            secondary_sidebar_fg: None,
            card_bg: Some(PaletteColor::rgb(0x2e, 0x12, 0x41)),
            card_fg: Some(PaletteColor::rgb(0xf5, 0xdd, 0xff)),
            popover_bg: Some(PaletteColor::rgb(0x2e, 0x12, 0x41)),
            popover_fg: Some(PaletteColor::rgb(0xf5, 0xdd, 0xff)),
            dialog_bg: Some(PaletteColor::rgb(0x27, 0x0d, 0x38)),
            dialog_fg: Some(PaletteColor::rgb(0xf5, 0xdd, 0xff)),
            destructive_bg: Some(PaletteColor::rgb(0xff, 0x6e, 0x84)),
            destructive_fg: Some(PaletteColor::rgb(0x49, 0x00, 0x13)),
            error_bg: Some(PaletteColor::rgb(0xff, 0x6e, 0x84)),
            error_fg: Some(PaletteColor::rgb(0x49, 0x00, 0x13)),
            semantic_override: true,
        }
    }

    #[test]
    fn semantic_palette_bridge_uses_exact_system_roles() {
        let palette = semantic_sample();
        let css = palette.palette_css();
        assert!(css.contains("@define-color hpf_window_bg #270d38;"));
        assert!(css.contains("@define-color hpf_window_fg #f5ddff;"));
        assert!(css.contains("@define-color hpf_view_bg #1f072f;"));
        assert!(css.contains("@define-color hpf_sidebar_bg #2e1241;"));
        assert!(css.contains("@define-color hpf_popover_bg #2e1241;"));
        assert!(css.contains("@define-color hpf_accent_bg #c39bff;"));
        assert!(css.contains("@define-color hpf_accent_fg #410084;"));
        assert!(css.contains("@define-color hpf_destructive_bg #ff6e84;"));
        assert!(css.contains("window.background"));
        assert!(css.contains("button.hyprfiles-sidebar-row.active-place"));
        // The bridge rules themselves must never contain colour literals; all
        // colours come from the generated aliases above.
        assert!(!SEMANTIC_LAYER_CSS.contains('#'));
        assert!(!SEMANTIC_LAYER_CSS.contains("rgb"));
        assert!(!SEMANTIC_LAYER_CSS.contains("rgba"));
        assert!(!SEMANTIC_LAYER_CSS.contains("hsl"));
    }

    #[test]
    fn third_party_theme_keeps_native_styling_without_semantic_bridge() {
        let mut palette = semantic_sample();
        palette.semantic_override = false;
        palette.theme_name = "CustomTheme".to_string();
        palette.bg = Some(PaletteColor::rgb(0x10, 0x2a, 0x2a));
        palette.fg = Some(PaletteColor::rgb(0xd8, 0xf3, 0xf0));
        palette.base = Some(PaletteColor::rgb(0x0b, 0x1f, 0x1f));
        palette.text = Some(PaletteColor::rgb(0xd8, 0xf3, 0xf0));
        let css = palette.palette_css();
        assert!(css.contains("@define-color hpf_window_bg #102a2a;"));
        assert!(css.contains("@define-color hpf_window_fg #d8f3f0;"));
        assert!(css.contains("@define-color hpf_view_bg #0b1f1f;"));
        assert!(!css.contains("window.background"));
        assert!(!css.contains("button {"));
    }
}
