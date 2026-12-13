# Spec Delta: dual-pane-workspace

## ADDED Requirements

### Requirement: Hidden files indicator and workspace menu integration
The workspace SHALL surface a subtle, clickable top-bar indicator only when dotfiles are hidden so default chrome stays minimal, and SHALL expose new folder and hidden-files actions cleanly in macOS menus without duplicating standard menu items.

#### Scenario: Top bar shows clickable hidden-files indicator only when dotfiles are hidden
- **WHEN** dotfiles visibility is toggled off
- **THEN** the top bar displays a compact `Hidden Off` indicator next to the active pane badge that toggles dotfiles back on when clicked, and hides that indicator when dotfiles are visible

#### Scenario: Workspace menu actions preserve clean macOS standard menus
- **WHEN** the application adds menu actions for new folder creation and hidden-files visibility alongside standard macOS menus and the custom About item
- **THEN** the menu bar continues to show a single `About zeropane` item and a single `Quit zeropane` item without duplicate standard actions
