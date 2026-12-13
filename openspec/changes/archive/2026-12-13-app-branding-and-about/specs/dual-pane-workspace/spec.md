# Spec Delta

## ADDED Requirements

### Requirement: Custom macOS application icon
The application SHALL provide a custom macOS squircle application icon asset set and install it at runtime so the Dock and macOS App Switcher display zeropane's icon both in standalone binary launches and packaged `.app` bundles.

#### Scenario: Custom icon loads cleanly at startup
- **WHEN** the application launches on macOS (including direct `cargo run` launches outside a `.app` bundle)
- **THEN** the embedded application icon decodes cleanly and is installed as the macOS Dock and App Switcher icon without failing startup or adding idle redraws

#### Scenario: Multi-resolution bundle icon asset is available
- **WHEN** the repository assets are inspected for macOS `.app` bundle packaging
- **THEN** a crisp 1024×1024 PNG master icon, a compact embedded runtime PNG, and a valid multi-resolution `.icns` archive are present and reproducible from the icon generator script

### Requirement: Native macOS About panel with Cargo version metadata
The application SHALL replace the macOS app menu's standard About item with a single `About zeropane` item that opens AppKit's standard About panel displaying the application name, the `Cargo.toml` package version, copyright, credits, and custom icon without duplicating standard menu items.

#### Scenario: About panel displays Cargo package version and metadata
- **WHEN** the user selects `About zeropane` from the macOS application menu
- **THEN** AppKit's standard About panel opens showing `zeropane`, the version matching `CARGO_PKG_VERSION`, copyright text, credits summarizing the project and `MIT OR Apache-2.0` license, and the custom application icon

#### Scenario: Standard macOS menu items remain clean and non-duplicated
- **WHEN** the application runs with both standard menus and the custom About item enabled
- **THEN** the macOS menu bar shows a single `About zeropane` item and a single `Quit zeropane` (`⌘Q`) item alongside standard Edit and Window menus
