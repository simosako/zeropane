//! Native macOS application branding: embedded app icon and standard About panel metadata.

use rune::AboutPanel;

/// Application display name sourced from `Cargo.toml`.
pub const APP_NAME: &str = env!("CARGO_PKG_NAME");

/// Application marketing version sourced from `Cargo.toml`.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Human-readable copyright line shown in the macOS About panel.
pub const APP_COPYRIGHT: &str = "© 2026 Akira Shimosako";

/// Concise credits text shown in the macOS About panel.
pub const APP_CREDITS: &str =
    "Lightweight native macOS dual-pane file manager.\nLicensed under MIT OR Apache-2.0.";

/// Compact 256×256 PNG icon embedded for runtime Dock, App Switcher, and About panel display.
pub const APP_ICON_PNG: &[u8] = include_bytes!("../assets/AppIcon-256.png");

/// Installs zeropane's custom application icon for the macOS Dock and App Switcher.
pub fn install_app_icon() -> Result<(), String> {
    rune::set_app_icon(APP_ICON_PNG)
}

/// Builds the native macOS standard About panel specification populated from Cargo metadata.
#[must_use]
pub fn about_panel() -> AboutPanel {
    AboutPanel::new()
        .name(APP_NAME)
        .version(APP_VERSION)
        .build("")
        .copyright(APP_COPYRIGHT)
        .credits(APP_CREDITS)
        .icon(APP_ICON_PNG)
}

/// Opens AppKit's standard About panel on macOS.
pub fn show_about_panel() {
    let _ = about_panel().show();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_icon_is_valid_compact_256px_png() {
        assert!(APP_ICON_PNG.len() > 24);
        assert!(
            APP_ICON_PNG.len() < 64 * 1024,
            "embedded runtime icon should stay compact (<64 KB), got {} bytes",
            APP_ICON_PNG.len()
        );
        assert_eq!(&APP_ICON_PNG[..8], b"\x89PNG\r\n\x1a\n");
        assert_eq!(&APP_ICON_PNG[12..16], b"IHDR");

        let width = u32::from_be_bytes([
            APP_ICON_PNG[16],
            APP_ICON_PNG[17],
            APP_ICON_PNG[18],
            APP_ICON_PNG[19],
        ]);
        let height = u32::from_be_bytes([
            APP_ICON_PNG[20],
            APP_ICON_PNG[21],
            APP_ICON_PNG[22],
            APP_ICON_PNG[23],
        ]);
        assert_eq!((width, height), (256, 256));
    }

    #[test]
    fn install_app_icon_decodes_cleanly_in_appkit() {
        assert_eq!(install_app_icon(), Ok(()));
    }

    #[test]
    fn about_panel_populates_metadata_from_package() {
        assert!(!APP_VERSION.is_empty());
        assert!(!APP_COPYRIGHT.is_empty());
        assert!(!APP_CREDITS.is_empty());
        assert_eq!(
            about_panel(),
            AboutPanel::new()
                .name("zeropane")
                .version(env!("CARGO_PKG_VERSION"))
                .build("")
                .copyright(APP_COPYRIGHT)
                .credits(APP_CREDITS)
                .icon(APP_ICON_PNG)
        );
    }
}
