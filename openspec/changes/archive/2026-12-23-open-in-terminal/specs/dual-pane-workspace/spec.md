# Spec Delta

## ADDED Requirements

### Requirement: macOS menu bar terminal actions and on-demand Terminal App picker
The application SHALL expose `Open in <Terminal>` (`⌃⌘T`) in the macOS `File` menu and `Terminal App…` in the `zeropane` application menu without scanning installed applications at startup, and SHALL scan the curated macOS terminal catalog on demand off the UI thread only when the user opens the Terminal App picker popover to select an installed terminal or a custom `.app` bundle.

#### Scenario: Menu bar exposes File -> Open in Terminal and zeropane -> Terminal App cleanly
- **WHEN** the application builds its macOS menu bar alongside standard menus and the custom `About zeropane` item
- **THEN** the `File` menu includes `Open in <Terminal>` (reflecting the configured terminal name, defaulting to `Open in Terminal`) with `⌃⌘T` (`keys_first`), and the `zeropane` application menu includes `Terminal App…` below `About zeropane`, without duplicating standard macOS menu items

#### Scenario: Startup and idle browsing perform zero terminal application scanning
- **WHEN** zeropane starts up, switches directories, or remains idle
- **THEN** the application performs zero filesystem scans for installed terminal applications and maintains zero idle redraws or background polling timers

#### Scenario: Selecting zeropane -> Terminal App scans on demand and opens a lightweight dark picker popover
- **WHEN** the user selects `Terminal App…` from the `zeropane` application menu (bringing the window to front or reopening it from Dock standby if closed)
- **THEN** the application closes any conflicting inline editor or Bookmarks popover, scans standard macOS application folders (`/System/Applications/Utilities`, `/Applications`, `~/Applications`) off the UI thread against the curated terminal catalog (`Terminal`, `iTerm2`, `Ghostty`, `Warp`, `WezTerm`, `kitty`, `Alacritty`, `Rio`, `Hyper`, `Tabby`), and displays a dark popover listing detected terminals (with the active selection checked and any missing configured selection visibly marked as not found) plus a `Choose Other…` action

#### Scenario: Picking a terminal from the popover persists immediately and updates menu titles
- **WHEN** the user selects a detected terminal via click or keyboard (`ArrowUp`/`ArrowDown` and `Return`) inside the Terminal App picker popover
- **THEN** the application saves the new terminal preference atomically to `state.conf`, immediately refreshes the macOS `File` menu item title (and subsequent context menus) to `Open in <Terminal>`, shows a concise confirmation status notice, closes the popover, and discards the transient scan list from memory

#### Scenario: Choose Other opens a native macOS application picker for custom terminals
- **WHEN** the user clicks `Choose Other…` inside the Terminal App picker popover and selects a valid `.app` bundle via the native macOS open panel
- **THEN** the application persists the chosen application (normalizing to its catalog ID if it matches a curated terminal, or storing the custom `.app` path otherwise), updates menu titles to reflect its display name, closes the popover cleanly, and safely rejects non-`.app` selections with a concise status notice without corrupting the existing preference

#### Scenario: Dismissing the Terminal App picker popover cleans up cleanly
- **WHEN** the Terminal App picker popover is open and the user presses `Escape` or clicks the backdrop outside the popover
- **THEN** the popover closes cleanly without altering the saved terminal preference, discards the transient scan results, and restores normal keyboard navigation to the active pane
