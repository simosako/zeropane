# remote-ssh-browsing Specification

## Purpose

Defines non-interactive SSH/SFTP remote directory connections, on-demand SSH configuration discovery, Connect to Server workflows, bounded read-only remote browsing, session lifecycle discipline, and Phase 1 read-only safety guards in zeropane.

## Requirements

### Requirement: SSH remote connection using system SSH configuration
The application SHALL connect to remote servers off the UI thread via non-interactive SFTP over the system SSH client so the user's existing SSH configuration, keys, agent, jump hosts, and known-hosts entries work without interactive terminal hangs.

#### Scenario: Connecting to a pre-configured SSH host opens its remote home directory
- **WHEN** the user connects to a configured SSH host alias without specifying an explicit remote path
- **THEN** the application opens an SFTP session off the UI thread using the user's system SSH configuration, resolves the remote default directory, and displays that directory's listing in the active pane without blocking UI input

#### Scenario: Connecting to an explicit SSH URI opens the requested remote directory
- **WHEN** the user connects to an SSH location containing a target and path (such as `ssh://prod-web/var/log`, `ssh://prod-web/~/projects`, or `ssh://deploy@10.0.1.5:2222/srv/app`)
- **THEN** the application connects off the UI thread using any specified user and port overrides, resolves the remote path (expanding leading `/~` against the remote home directory), and loads that directory in the active pane

#### Scenario: Authentication failure or untrusted host key surfaces a concise non-blocking error
- **WHEN** a remote connection fails because the host is unreachable, the host key is not yet trusted, or non-interactive authentication is rejected
- **THEN** the connection fails promptly without hanging for interactive prompts, the pane displays a concise non-crashing error state containing the SSH error reason, and the user remains able to retry (`⌘R`) or navigate back to a local directory

### Requirement: On-demand SSH config host discovery
The application SHALL parse the user's SSH configuration file (and safe bounded `Include` files) strictly on demand off the UI thread when opening the Connect to Server workflow, with zero filesystem scanning at startup or idle rest.

#### Scenario: Startup and idle browsing perform zero SSH configuration scanning
- **WHEN** the application starts up, navigates local directories, or rests idle
- **THEN** no SSH configuration files are read and no SSH subprocesses are spawned

#### Scenario: Concrete Host aliases are discovered while wildcard patterns are excluded
- **WHEN** the user opens the Connect to Server workflow and `~/.ssh/config` (or its included files) defines concrete `Host` entries alongside wildcard or negated entries (such as `*`, `*.internal`, or `!bastion`)
- **THEN** only concrete non-wildcard `Host` aliases are listed in configuration order (deduplicated) with optional display hints (`HostName`, `User`, `Port`, `ProxyJump`) when present, while missing or unreadable SSH config files degrade cleanly to an empty host list

### Requirement: Connect to Server popover and remote target entry
Users SHALL be able to open a lightweight dark Connect to Server popover (`⌘K`, `Go -> Connect to Server…`, or the titlebar trigger) to pick a discovered SSH host, type a custom host or `ssh://` target, or disconnect active remote sessions.

#### Scenario: Selecting a discovered host connects the active pane
- **WHEN** the Connect to Server popover is open and the user selects a listed SSH host via keyboard (`ArrowUp`/`ArrowDown` + `Return`) or click
- **THEN** the popover closes cleanly and the active pane initiates an asynchronous connection to that host without altering the opposite pane

#### Scenario: Typing filters discovered hosts or connects to a custom target
- **WHEN** the user types into the Connect to Server input field
- **THEN** the listed SSH hosts filter live in memory by alias or host hint, and pressing `Return` connects to the highlighted match or parses the typed custom host or `ssh://[user@]host[:port][/path]` target directly

#### Scenario: Active sessions can be disconnected explicitly from the popover
- **WHEN** one or more remote SSH sessions are active and the user opens the Connect to Server popover and activates `Disconnect` on an active host
- **THEN** that host's SSH session closes immediately, any pane currently displaying that host transitions cleanly back to a readable local fallback directory (or shows a disconnected state cleanly), and the status bar confirms disconnection

#### Scenario: Dismissing the popover restores normal workspace control
- **WHEN** the Connect to Server popover is open and the user presses `Escape`, presses `⌘K`, or clicks outside the popover surface
- **THEN** the popover closes cleanly without starting a connection, discards transient parsed host entries, and restores keyboard focus to the active pane

### Requirement: Read-only remote directory listing and bounded network transfer
Remote panes SHALL load directory entries over SFTP off the UI thread with generation-based stale-result discarding, bounded listing protection, and zero automatic file-content downloads during browsing.

#### Scenario: Remote directory entries support standard sorting, filtering, selection, and history
- **WHEN** a remote SSH directory loads in a pane
- **THEN** entries render in the virtualized list with `..` pinned at the top (unless at `/`), directories grouped ahead of files, human-readable sizes and modification timestamps, and full support for per-pane sorting, hidden-files toggling, inline quick filter (`⌘F`), type-ahead selection, multi-selection, and Back/Forward history (`⌘[` / `⌘]`)

#### Scenario: Rapid remote navigation discards stale listings without piling up requests
- **WHEN** the user navigates rapidly across multiple remote directories before earlier directory reads finish
- **THEN** superseded remote directory reads are cancelled or discarded by generation fencing and only the latest directory's entries are displayed

#### Scenario: Oversized remote directory listings are safely bounded
- **WHEN** a remote directory contains more entries than the remote listing safety cap
- **THEN** the application stops reading at the cap, renders the bounded prefix without unbounded memory or network consumption, and displays a concise truncation notice in the status bar

#### Scenario: Remote macOS-style `.app` directories behave as regular directories
- **WHEN** a remote directory contains a subdirectory whose name ends with `.app`
- **THEN** the remote pane classifies and enters it as a regular directory rather than treating it as a launchable local macOS application bundle

### Requirement: On-demand remote symbolic link resolution
Remote directory listings SHALL avoid issuing per-entry `STAT` round trips for symbolic links, resolving symlink targets on demand only when the user explicitly activates a symlink row.

#### Scenario: Listing a remote directory containing symlinks performs zero per-entry stat calls
- **WHEN** a remote directory containing symbolic links is loaded
- **THEN** the directory listing completes using only directory-read metadata without issuing individual follow-up stat requests per symlink entry

#### Scenario: Activating a remote symlink resolves its target on demand
- **WHEN** the user presses `Return` or double-clicks a remote symbolic link entry
- **THEN** the application resolves the symlink target off the UI thread, navigating into the target directory if it resolves to a directory, opening bounded Quick Look preview if it resolves to a regular file, or surfacing a concise broken-symlink error notice without crashing

### Requirement: Zero-idle SSH session lifecycle with Quick Look preservation
The application SHALL reuse an active SSH session per remote target while needed, keep it alive when a remote pane is shadowed behind opposite-pane Quick Look, and terminate it promptly once no pane references that target or when the window enters standby or quits.

#### Scenario: Navigating within the same remote host reuses the existing session
- **WHEN** a pane moves between directories on the same SSH target (or both panes browse the same SSH target)
- **THEN** the application reuses the established SFTP session for that target instead of spawning a new SSH connection on every directory change

#### Scenario: Opening Quick Look over a remote pane preserves its SSH session
- **WHEN** the left pane is displaying an SSH remote directory and the user activates the right pane and opens Quick Look (`Space`) so Quick Look temporarily covers the left pane
- **THEN** the left pane's underlying remote directory remains intact, the left pane's SSH session stays connected without terminating, and closing Quick Look immediately restores the remote listing without reconnecting

#### Scenario: Leaving a remote host in both panes terminates its SSH session promptly
- **WHEN** neither the left pane's nor the right pane's current directory (including any pane shadowed behind Quick Look) references an SSH target anymore
- **THEN** the application terminates that target's SSH/SFTP session promptly off the UI thread so zero idle SSH subprocesses or background keepalive timers remain running

#### Scenario: Unexpected remote disconnect recovers safely
- **WHEN** an active SSH connection drops due to network loss or server termination and the user attempts a remote navigation or refresh
- **THEN** the broken session is cleaned up without crashing, the pane reports a concise connection-lost error state, and the user can reconnect via `⌘R` or return to a local directory

### Requirement: Local-only macOS action and drag-out guards on remote panes
While remote SSH panes support remote file mutations, bounded Quick Look, remote bookmarks, and external Finder drop-in uploads, local-only macOS actions and external macOS drag-out from remote panes SHALL remain cleanly disabled or refused with clear feedback without altering local-to-local workflows.

#### Scenario: Local-only macOS actions remain disabled on remote panes
- **WHEN** the active pane is a remote SSH pane and the user invokes `Compress` / `Extract`, `Reveal in Finder` (`⌥⌘R`), `Open in <Terminal>` (`⌃⌘T`), or `Calculate Folder Size` (`⌃⌘S`)
- **THEN** no local `/usr/bin/ditto` archive job, Finder launch, terminal launch, or remote recursive directory-size traversal runs, and the status bar or disabled menu state communicates clearly that the action applies only to local folders

#### Scenario: External macOS drag-out remains guarded on remote panes
- **WHEN** the user drags remote SSH entries outside the zeropane window boundary
- **THEN** no external macOS `NSDraggingSession` drag-out handoff is initiated and the drag ends cleanly with no file mutations or crash, while local-to-local external drag-and-drop, remote in-app drag-and-drop, and external Finder drop-in uploads onto remote panes continue working cleanly

#### Scenario: Headless snapshot scenes and automated tests never spawn real SSH processes
- **WHEN** remote pane UI states, remote Quick Look previews, remote bookmarks, external drop-in uploads, permanent-delete confirmations, or Connect to Server interactions are exercised inside headless snapshot scenes (`--scene`, `--snap`, `--tree`, `--script`) or automated tests
- **THEN** the application renders deterministic remote state and validates input cleanly without spawning `/usr/bin/ssh` against external hosts

### Requirement: Remote directory entry names are validated as safe path components
Every remote SFTP directory read SHALL accept an entry name only when it is a single non-empty POSIX path component that is not `.` or `..` and contains no `/` or NUL byte. A directory read that returns any other name SHALL fail as a whole with a concise error, without displaying or acting on a partial result, and SHALL keep the healthy SSH session connected.

#### Scenario: Listing a directory with a path-like entry name fails closed
- **WHEN** the user opens a remote directory and the server returns an entry named `/Users/me/.zshrc`, `a/../../x`, `sub/file`, or a name containing a NUL byte
- **THEN** the pane does not render any entries from that read, the status bar shows a concise error identifying an invalid entry name from the server, and no file operation is started

#### Scenario: Session remains usable after a rejected listing
- **WHEN** a remote directory listing is rejected because of an invalid entry name
- **THEN** the cached SSH session is not disconnected, and navigating to another directory on the same host succeeds without reconnecting

#### Scenario: Legitimate unusual names remain accepted
- **WHEN** a remote directory contains entries whose names have leading or trailing spaces, start with `.` (such as `.config` or `...`), contain backslashes or other non-`/` punctuation, or are not valid UTF-8
- **THEN** those entries list normally, exactly as before this change
