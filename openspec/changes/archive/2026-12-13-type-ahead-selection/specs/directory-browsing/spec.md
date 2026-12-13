# Spec Delta

## ADDED Requirements

### Requirement: Type-ahead keyboard filename selection
Users SHALL be able to jump selection in the active pane by typing the leading character(s) of a filename, matching macOS Finder's prefix type-ahead behavior while preserving existing navigation, Quick Look, and conflict-prompt shortcuts.

#### Scenario: Single character jumps to the first matching entry
- **WHEN** the active pane contains entries and the user types a printable character (such as `f`) with no Command, Control, or Option modifier held
- **THEN** the active pane moves selection to the first non-parent (`..`) entry whose name starts with that character (case-insensitive) and scrolls the selected row into view

#### Scenario: Rapid multi-character typing refines the prefix match
- **WHEN** the user types multiple characters in succession within the type-ahead idle window (700 ms), such as `c` followed by `a`
- **THEN** the active pane matches against the combined prefix (`ca`, case-insensitive) and selects the first matching entry

#### Scenario: Idle pause resets the type-ahead buffer lazily
- **WHEN** more than 700 ms elapses after the previous typed character and the user types a new character (such as `m`)
- **THEN** the previous query is discarded and selection jumps to the first entry starting with `m` without running any background timer

#### Scenario: Repeated same-letter presses cycle through matching entries
- **WHEN** the user types the same single character repeatedly within the idle window and no entry starts with the doubled prefix (for example pressing `f` again when no entry starts with `ff`)
- **THEN** selection cycles forward to the next entry starting with that character, wrapping around to the first matching entry after the last match

#### Scenario: No matching entry preserves current selection
- **WHEN** the user types a character or prefix that matches no entry in the active pane
- **THEN** the current selection remains unchanged and the application stays responsive

#### Scenario: Type-ahead updates open Quick Look preview
- **WHEN** Quick Look preview mode is open in the opposite pane and type-ahead typing changes the active pane's selection
- **THEN** the Quick Look preview updates asynchronously to display the newly selected entry

#### Scenario: Space, navigation keys, and conflict banner take precedence cleanly
- **WHEN** the user presses `Space` (to toggle Quick Look), presses a navigation or file-operation key, switches panes, navigates directories, clicks a row, or has the conflict confirmation banner open
- **THEN** any active type-ahead buffer is cleared and the existing shortcut or conflict-banner action executes without interference
