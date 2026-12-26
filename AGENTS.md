# AGENTS.md

Instructions and engineering guidelines for AI coding agents working on **zeropane**.

## Communication & Language

- **User conversation**: Always communicate with the user in **Japanese (日本語)**.
- **Repository artifacts**: Write all code, comments, commit messages, OpenSpec artifacts (proposals, specs, designs, tasks), documentation, and issue/PR text in **English**. This project is intended for open-source (OSS) publication.

## Project Overview

**zeropane** is a lightweight, native **macOS-only** file manager written in Rust as an alternative to Finder.

### Core Goals & Features
- Replace everyday Finder workflows: moving, copying, renaming, deleting/trashing files, and launching macOS applications.
- Support a **Midnight Commander-style dual-pane (left/right) layout** with fast keyboard-driven navigation and direct cross-pane copy/move operations.
- **Lightweight first**: Prioritize minimal memory footprint, near-zero idle CPU/GPU usage, and fast startup over feature bloat. Every new feature or dependency must justify its resource cost.
- **macOS only**: Target macOS exclusively. Do not add cross-platform abstractions or compatibility layers for Windows or Linux.

## Technology Stack

- **Language**: Rust (stable toolchain via `rustup`).
- **GUI Framework**: [Rune](https://github.com/anomalyco/rune) — a native GPU-rendered Rust UI framework using Apple Metal on macOS.
  - Rune is pre-release and pinned to an immutable commit revision (`rev`). Currently pinned to the public fork [`simosako/rune`](https://github.com/simosako/rune) (`fix/release-hidden-layout-rehydrate` at `cf087c85`, branched from `feat/macos-standard-menu-validation` / `feat/macos-drop-feedback` / `anomalyco/rune@fe9b5cfd`) for macOS file-drop `DropFeedback`/modifier forwarding, `validateMenuItem:` standard Edit Undo/Redo menu validation, and `LayoutStore` slot rehydration after `release_hidden` until upstreamed.
  - Because Cargo does not inherit `[patch.crates-io]` from Git dependencies, check Rune's root `Cargo.toml` on any bump and mirror any required `[patch.crates-io]` entries using the exact same repository URL and `rev` (currently none are required on `fe9b5cfd` / `cf087c85`).
  - Leverage Rune's built-in headless runtime (`cargo run --features devtools -- --snap ...` / `--tree` / `--script`) to verify UI layouts, visual regressions, and interactions without requiring manual GUI inspection.
- **Specification-Driven Development**: [OpenSpec](https://github.com/Fission-AI/openspec) (`openspec/`).
- **Code Search & Navigation**: [CodeGraph](https://github.com/colbymchenry/codegraph) (local index in `.codegraph/`, kept out of Git).

## Development Workflow

### 1. Specification-Driven Development with OpenSpec
- Use OpenSpec (`openspec/`) to drive design and implementation for features and non-trivial changes.
- Follow the standard lifecycle using the project-local skills in `.agents/skills/`:
  1. Explore & clarify requirements (`openspec-explore`).
  2. Draft a change proposal, specs, design, and tasks (`openspec-propose`).
  3. Align with the user before writing implementation code.
  4. Implement agreed tasks (`openspec-apply-change`).
  5. Sync and archive completed specs (`openspec-archive-change`).
- Respect project constraints configured in `openspec/config.yaml`.

### 2. Code Search & Impact Analysis with CodeGraph
- Prefer **CodeGraph** over brute-force `grep` or full-file scanning when exploring symbols, call paths, or refactoring impact.
- Use CodeGraph MCP tools (e.g., `codegraph_explore`, `codegraph_node`) when available, or CLI equivalents:
  - `codegraph explore <query>` — find relevant symbols and call paths
  - `codegraph query <search>` — search symbols
  - `codegraph node <symbol>` — inspect symbol definition and caller/callee trail
  - `codegraph callers <symbol>` / `codegraph callees <symbol>` — trace references
  - `codegraph impact <symbol>` — check blast radius before editing
  - `codegraph sync` — refresh the local index after changes

### 3. Project-Local Agent Skills
- Project skills live in `.agents/skills/` (tracked with `skills-lock.json`), including OpenSpec workflows and `rust-best-practices`.
- Follow `.agents/skills/rust-best-practices/SKILL.md` when writing or reviewing Rust code.
- If adding new skills via `npx skills add`, always install them **project-locally** (never pass `-g` / `--global`).

## Engineering & Performance Standards

### Lightweight Resource Discipline
- **Memory**: Avoid unnecessary clones, intermediate `.collect()` allocations, and caching unbounded directory trees or thumbnails in memory.
- **CPU / GPU**: Keep idle CPU and GPU usage near zero. Render on demand (event-driven), avoid polling loops, and prefer macOS native filesystem notifications (e.g., FSEvents) over periodic directory scans.
- **Responsiveness**: Never block the UI thread with filesystem I/O. Run directory reads, copies, moves, and metadata lookups off the UI thread with cancellation support.
- **Dependencies**: Keep `Cargo.toml` lean. Prefer `std` and focused macOS-native crates over heavy multi-purpose frameworks.

### Rust Code Quality
- Before finishing any code change, run:
  - `cargo fmt --check`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`
- Verify UI changes headlessly with Rune (`cargo run --features devtools -- --snap ...` / `--tree`) once the UI crate is in place.
- Handle errors explicitly with `Result`; avoid `.unwrap()` / `.expect()` in production code paths unless an invariant is strictly guaranteed and documented.
- Minimize `unsafe` code. Confine any required macOS FFI (`objc2`, CoreFoundation, AppKit, LaunchServices, POSIX/Darwin syscalls) to small, well-tested boundary modules with explicit `// SAFETY:` comments.

### macOS Native Semantics
- Respect macOS filesystem conventions: preserve metadata/permissions on copy/move, support APFS fast clones (`clonefile`) where appropriate, move deleted files to the macOS Trash by default rather than permanent unlinking unless explicitly confirmed, and launch `.app` bundles / files via native macOS APIs.
- Support intuitive keyboard-first workflows (dual-pane focus switching, copy/move between panes, inline rename, quick open) alongside standard macOS shortcuts.

### Open-Source Hygiene
- Never commit secrets, personal machine paths, or local tool artifacts (`.codegraph/`, `target/`, `.DS_Store`).
- Keep documentation, specs, and configuration clean and contributor-friendly.
