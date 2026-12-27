# Spec Delta

## ADDED Requirements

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
