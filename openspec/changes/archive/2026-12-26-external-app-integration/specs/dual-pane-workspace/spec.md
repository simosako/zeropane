# Spec Delta

## ADDED Requirements

### Requirement: macOS menu bar external integration actions
The application SHALL expose `Reveal in Finder` (`⌥⌘R`) in the macOS `File` menu and `Copy Path` (`⌥⌘C`) in the macOS `Edit` menu with `keys_first` shortcuts so keyboard focus in inline text fields and modal overlays is respected, while keeping all standard macOS `File` and `Edit` menu items clean and non-duplicated.

#### Scenario: File menu exposes Reveal in Finder alongside Open in Terminal
- **WHEN** the application builds its native macOS menu bar
- **THEN** the `File` menu includes `Reveal in Finder` with key equivalent `⌥⌘R` (`keys_first`) grouped beside `Open in <Terminal>` (`⌃⌘T`), without duplicating any standard macOS `File` menu items

#### Scenario: Edit menu exposes Copy Path alongside standard macOS Edit items
- **WHEN** the application builds its native macOS menu bar alongside Rune's standard menus
- **THEN** the `Edit` menu includes `Copy Path` with key equivalent `⌥⌘C` (`keys_first`) merged cleanly into the existing macOS `Edit` menu without duplicating `Undo`, `Redo`, `Cut`, `Copy`, `Paste`, `Select All`, or system Edit items
