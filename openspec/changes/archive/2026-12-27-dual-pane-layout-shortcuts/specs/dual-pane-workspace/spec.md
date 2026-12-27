## ADDED Requirements

### Requirement: Swap left and right panes in place
The application SHALL allow users to swap the left and right panes instantaneously in memory via `⌘U` or `View -> Swap Panes` with zero filesystem or network I/O, moving each pane's location (`Local`, `SSH`, or virtual `.zip`), entries, selection, scroll offset, sort order, quick filter state, history stacks, and completed directory sizes to the opposite side while keeping active keyboard focus on the same physical side and closing any open Quick Look preview first.

#### Scenario: Swap panes exchanges full pane state in place while keeping physical focus side
- **WHEN** the left pane is active at `/src` (with its own sort order, selection, scroll offset, quick filter, history stack, and completed directory sizes) and the right pane is at `/dest`, and the user presses `⌘U` or invokes `View -> Swap Panes`
- **THEN** the left pane displays `/dest` with `/dest`'s preserved selection, scroll offset, sort order, quick filter, history stack, and completed directory sizes, the right pane displays `/src` with `/src`'s preserved state, active keyboard focus remains on the left pane, both viewports synchronize their scroll positions immediately, and zero directory reload or network I/O is triggered for already-loaded panes

#### Scenario: Swap panes closes an active Quick Look preview before swapping
- **WHEN** Quick Look preview mode is open in the opposite pane and the user presses `⌘U` or invokes `View -> Swap Panes`
- **THEN** Quick Look preview mode closes cleanly (releasing preview resources and restoring the shadowed pane) before the left and right panes are exchanged, leaving both panes visible with active focus preserved on the same physical side

#### Scenario: Swap panes supports Local, SSH, and virtual .zip panes and keeps watchers synchronized
- **WHEN** either or both panes hold a remote SSH location or virtual `.zip` archive location and the user invokes Swap Panes
- **THEN** the locations exchange cleanly without disconnecting active SSH sessions or evicting cached `.zip` archive indexes, FSEvents watching updates to match the swapped pane sides, and persisted local directory fallback paths and per-pane sort settings stay aligned with each swapped side

#### Scenario: Swap panes handles in-flight background work and modal guards safely
- **WHEN** Swap Panes is triggered while an inline editor or popover is open, or while a background directory load or directory-size calculation is in flight, or while a modal confirmation banner is open
- **THEN** Swap Panes is ignored while a modal confirmation banner (`ConflictPrompt` or `RemoteDeletePrompt`) is open or the window is closed in standby; otherwise it dismisses transient popovers and inline editors first, cancels in-flight pane directory-size jobs without discarding already-completed sizes inside `PaneState`, re-targets any mid-load pane to its swapped side so stale completions cannot corrupt the wrong pane, and updates any active batch transfer's source-pane side reference

### Requirement: Match opposite pane to active pane location
The application SHALL allow users to navigate the opposite pane to the active pane's current location (`Local`, `SSH`, or virtual `.zip`) via `⇧⌘U` or `View -> Match Opposite Pane`, closing any open Quick Look preview first, preserving active keyboard focus, recording the opposite pane's departed location on its Back history stack, preserving the opposite pane's sort configuration, and focusing the active pane's selected entry when present.

#### Scenario: Match opposite pane navigates opposite pane to active local directory
- **WHEN** the left pane is active at `/src` with non-parent entry `notes.md` selected and the right pane is at `/dest` sorted by `Size` descending, and the user presses `⇧⌘U` or invokes `View -> Match Opposite Pane`
- **THEN** the right pane navigates off the UI thread to `/src` with `notes.md` selected once loaded, `/dest` is pushed onto the right pane's Back history stack (`⌘[`), the right pane retains its `Size` descending sort order while clearing any previous quick filter, and keyboard focus remains on the left pane

#### Scenario: Match opposite pane closes Quick Look preview first
- **WHEN** Quick Look preview mode is open in the opposite pane and the user presses `⇧⌘U` or invokes `View -> Match Opposite Pane`
- **THEN** Quick Look preview mode closes first so the opposite pane's directory listing becomes immediately visible as it matches the active pane's location

#### Scenario: Match opposite pane works across remote SSH and virtual .zip locations
- **WHEN** the active pane is browsing a remote SSH directory or an internal virtual `.zip` archive directory and the user invokes Match Opposite Pane
- **THEN** the opposite pane navigates to the exact same `Location::Ssh` or `Location::Zip` path reusing the active SSH session or cached `.zip` index without spawning a duplicate SSH connection or evicting the archive cache

#### Scenario: Match opposite pane no-ops cleanly when already matched or when active pane has an error
- **WHEN** the opposite pane is already at the exact same location as the active pane, or the active pane is currently in a directory load error state, and the user invokes Match Opposite Pane
- **THEN** no redundant directory reload or network request is triggered (closing Quick Look first if it was open over an already-matching opposite pane, and preserving the opposite pane intact when the active pane is in an error state)

#### Scenario: Match opposite pane respects modal banners, standby, and transient UI
- **WHEN** Match Opposite Pane is invoked while a modal confirmation banner is open or the window is closed in standby, or while an inline editor or popover is open
- **THEN** the action is ignored during modal confirmation banners or closed standby, and otherwise dismisses conflicting popovers and inline editors cleanly before navigating the opposite pane

### Requirement: macOS View menu dual-pane layout actions
The application SHALL expose `Swap Panes` (`⌘U`) and `Match Opposite Pane` (`⇧⌘U`) in the native macOS `View` menu with `keys_first` key equivalents so both JIS and US keyboard layouts share identical ergonomics and inline text focus or modal banners retain keyboard precedence without duplicating standard macOS menu items.

#### Scenario: View menu exposes Swap Panes and Match Opposite Pane cleanly
- **WHEN** the application builds its native macOS menu bar alongside standard menus and existing `View` actions
- **THEN** the `View` menu includes `Swap Panes` with key equivalent `⌘U` (`keys_first`) and `Match Opposite Pane` with key equivalent `⇧⌘U` (`keys_first`), separated cleanly from existing `View` items and without duplicating any standard macOS menu items

#### Scenario: Inline text focus takes precedence over layout shortcuts
- **WHEN** an inline text input (such as path jump, rename, new folder, new file, quick filter, or Connect to Server) has keyboard focus and the user presses `⌘U` or `⇧⌘U`
- **THEN** the window capture handler does not hijack text editing for pane layout actions
