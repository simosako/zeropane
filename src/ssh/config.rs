//! On-demand `~/.ssh/config` parser discovering concrete `Host` aliases and display hints.
//!
//! Designed strictly for on-demand background execution when the user opens `Connect to Server…`
//! (`⌘K`). Zero scanning occurs at application startup or during idle rest.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Maximum `Include` recursion depth to guard against deep or cyclic SSH configs.
const MAX_INCLUDE_DEPTH: usize = 4;

/// Maximum individual SSH config file size read into memory (1 MiB).
const MAX_CONFIG_FILE_BYTES: u64 = 1024 * 1024;

/// A concrete SSH host alias discovered from `~/.ssh/config` (or an included file).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshHostEntry {
    pub alias: String,
    pub hostname: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub proxy_jump: Option<String>,
}

impl SshHostEntry {
    /// Formats a concise display subtitle for the Connect to Server popover
    /// (e.g., `deploy@10.0.1.5:2222 • via bastion`).
    #[must_use]
    pub fn subtitle(&self) -> String {
        let mut endpoint = String::new();
        if let Some(user) = &self.user {
            endpoint.push_str(user);
            endpoint.push('@');
        }
        if let Some(host) = &self.hostname {
            endpoint.push_str(host);
        } else if !endpoint.is_empty() {
            endpoint.push_str(&self.alias);
        }
        if let Some(port) = self.port {
            if endpoint.is_empty() {
                endpoint.push_str(&self.alias);
            }
            endpoint.push(':');
            endpoint.push_str(&port.to_string());
        }

        match (&endpoint.is_empty(), &self.proxy_jump) {
            (false, Some(jump)) => format!("{endpoint} • via {jump}"),
            (false, None) => endpoint,
            (true, Some(jump)) => format!("via {jump}"),
            (true, None) => String::new(),
        }
    }

    /// Returns `true` when `query_lower` (already lowercased) matches this entry's alias or hints.
    #[must_use]
    pub fn matches_query(&self, query_lower: &str) -> bool {
        if query_lower.is_empty() {
            return true;
        }
        contains_lower_query(&self.alias, query_lower)
            || self
                .hostname
                .as_deref()
                .is_some_and(|h| contains_lower_query(h, query_lower))
            || self
                .user
                .as_deref()
                .is_some_and(|u| contains_lower_query(u, query_lower))
            || self
                .proxy_jump
                .as_deref()
                .is_some_and(|j| contains_lower_query(j, query_lower))
    }
}

fn contains_lower_query(haystack: &str, query_lower: &str) -> bool {
    if haystack.is_ascii() && query_lower.is_ascii() {
        let h = haystack.as_bytes();
        let q = query_lower.as_bytes();
        if q.len() > h.len() {
            return false;
        }
        return h
            .windows(q.len())
            .any(|win| win.iter().zip(q).all(|(a, b)| a.to_ascii_lowercase() == *b));
    }
    haystack.to_lowercase().contains(query_lower)
}

/// Discovers concrete SSH `Host` aliases from `<home>/.ssh/config` and its bounded `Include` files.
///
/// Missing or unreadable files degrade cleanly to an empty list.
#[must_use]
pub fn discover_ssh_hosts(home_dir: Option<&Path>) -> Vec<SshHostEntry> {
    let Some(home) = home_dir else {
        return Vec::new();
    };
    let ssh_dir = home.join(".ssh");
    let config_path = ssh_dir.join("config");
    parse_ssh_config_file(&config_path, &ssh_dir, Some(home))
}

/// Parses an SSH config file and its bounded `Include` directives into deduplicated concrete hosts.
#[must_use]
pub fn parse_ssh_config_file(
    config_path: &Path,
    ssh_dir: &Path,
    home_dir: Option<&Path>,
) -> Vec<SshHostEntry> {
    let mut state = ParseState::default();
    parse_file_recursive(config_path, ssh_dir, home_dir, 0, &mut state);
    state.entries
}

/// Maximum total config files read across `Include` directives to prevent unbounded I/O.
const MAX_INCLUDED_FILES: usize = 64;

#[derive(Default)]
struct ParseState {
    entries: Vec<SshHostEntry>,
    index_by_alias: HashMap<String, usize>,
    visited_files: HashSet<PathBuf>,
    /// Indices of concrete hosts currently targeted by the active `Host` section.
    active_hosts: Vec<usize>,
}

fn parse_file_recursive(
    path: &Path,
    ssh_dir: &Path,
    home_dir: Option<&Path>,
    depth: usize,
    state: &mut ParseState,
) {
    if depth > MAX_INCLUDE_DEPTH || state.visited_files.len() >= MAX_INCLUDED_FILES {
        return;
    }
    let visit_key = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    if !state.visited_files.insert(visit_key) {
        return;
    }
    let Ok(meta) = fs::metadata(path) else {
        return;
    };
    if !meta.is_file() || meta.len() > MAX_CONFIG_FILE_BYTES {
        return;
    }
    let Ok(contents) = fs::read_to_string(path) else {
        return;
    };

    for raw_line in contents.lines() {
        let line = strip_comment(raw_line).trim();
        if line.is_empty() {
            continue;
        }
        let Some((keyword, args_str)) = split_keyword_and_args(line) else {
            continue;
        };

        if keyword.eq_ignore_ascii_case("include") {
            // Isolate `active_hosts` across included files so a `Host` section at the end of an
            // included file does not leak into subsequent directives of the parent file.
            let saved_active_hosts = std::mem::take(&mut state.active_hosts);
            for pattern in split_ssh_tokens(args_str) {
                for included in expand_include_pattern(&pattern, ssh_dir, home_dir) {
                    if state.visited_files.len() >= MAX_INCLUDED_FILES {
                        break;
                    }
                    state.active_hosts.clear();
                    parse_file_recursive(&included, ssh_dir, home_dir, depth + 1, state);
                }
            }
            state.active_hosts = saved_active_hosts;
            continue;
        }

        if keyword.eq_ignore_ascii_case("match") {
            // Do not attribute `Match`-scoped options to the preceding concrete `Host` block.
            state.active_hosts.clear();
            continue;
        }

        if keyword.eq_ignore_ascii_case("host") {
            apply_host_directive(args_str, state);
            continue;
        }

        apply_host_option(keyword, args_str, state);
    }
}

fn apply_host_directive(args_str: &str, state: &mut ParseState) {
    state.active_hosts.clear();
    for pattern in split_ssh_tokens(args_str) {
        if !is_concrete_host_alias(&pattern) {
            continue;
        }
        let idx = if let Some(&existing) = state.index_by_alias.get(&pattern) {
            existing
        } else {
            let next_idx = state.entries.len();
            state.index_by_alias.insert(pattern.clone(), next_idx);
            state.entries.push(SshHostEntry {
                alias: pattern,
                hostname: None,
                user: None,
                port: None,
                proxy_jump: None,
            });
            next_idx
        };
        if !state.active_hosts.contains(&idx) {
            state.active_hosts.push(idx);
        }
    }
}

fn apply_host_option(keyword: &str, args_str: &str, state: &mut ParseState) {
    if state.active_hosts.is_empty() {
        return;
    }
    let Some(first_value) = split_ssh_tokens(args_str).into_iter().next() else {
        return;
    };

    if keyword.eq_ignore_ascii_case("hostname") {
        for &idx in &state.active_hosts {
            if state.entries[idx].hostname.is_none() {
                state.entries[idx].hostname = Some(first_value.clone());
            }
        }
    } else if keyword.eq_ignore_ascii_case("user") {
        for &idx in &state.active_hosts {
            if state.entries[idx].user.is_none() {
                state.entries[idx].user = Some(first_value.clone());
            }
        }
    } else if keyword.eq_ignore_ascii_case("port") {
        if let Ok(port) = first_value.parse::<u16>()
            && port > 0
        {
            for &idx in &state.active_hosts {
                if state.entries[idx].port.is_none() {
                    state.entries[idx].port = Some(port);
                }
            }
        }
    } else if keyword.eq_ignore_ascii_case("proxyjump") && !first_value.eq_ignore_ascii_case("none")
    {
        for &idx in &state.active_hosts {
            if state.entries[idx].proxy_jump.is_none() {
                state.entries[idx].proxy_jump = Some(first_value.clone());
            }
        }
    }
}

fn is_concrete_host_alias(pattern: &str) -> bool {
    !pattern.is_empty()
        && !pattern.starts_with('!')
        && !pattern.starts_with('-')
        && !pattern.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, '*' | '?' | '@' | ':' | '/' | '[' | ']')
        })
}

fn strip_comment(line: &str) -> &str {
    let mut in_quotes = false;
    for (idx, ch) in line.char_indices() {
        match ch {
            '"' => in_quotes = !in_quotes,
            '#' if !in_quotes => return &line[..idx],
            _ => {}
        }
    }
    line
}

fn split_keyword_and_args(line: &str) -> Option<(&str, &str)> {
    let split_idx = line.find(|c: char| c.is_whitespace() || c == '=')?;
    let keyword = &line[..split_idx];
    let rest = line[split_idx..].trim_start();
    let args = rest.strip_prefix('=').unwrap_or(rest).trim_start();
    if keyword.is_empty() || args.is_empty() {
        return None;
    }
    Some((keyword, args))
}

fn split_ssh_tokens(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for ch in input.chars() {
        match ch {
            '"' => {
                in_quotes = !in_quotes;
            }
            c if c.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn expand_include_pattern(pattern: &str, ssh_dir: &Path, home_dir: Option<&Path>) -> Vec<PathBuf> {
    let resolved = if pattern == "~" {
        match home_dir {
            Some(home) => home.to_path_buf(),
            None => return Vec::new(),
        }
    } else if let Some(rest) = pattern.strip_prefix("~/") {
        match home_dir {
            Some(home) => home.join(rest),
            None => return Vec::new(),
        }
    } else {
        let p = Path::new(pattern);
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            ssh_dir.join(p)
        }
    };

    let resolved_str = resolved.to_string_lossy();
    if !resolved_str.contains('*') && !resolved_str.contains('?') {
        return if resolved.is_file() {
            vec![resolved]
        } else {
            Vec::new()
        };
    }

    let Some(parent) = resolved.parent() else {
        return Vec::new();
    };
    let Some(file_pattern) = resolved.file_name().and_then(|n| n.to_str()) else {
        return Vec::new();
    };
    let Ok(read_dir) = fs::read_dir(parent) else {
        return Vec::new();
    };

    let mut matches: Vec<PathBuf> = read_dir
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let name_str = name.to_str()?;
            if wildcard_match(file_pattern, name_str) {
                let path = entry.path();
                if path.is_file() {
                    return Some(path);
                }
            }
            None
        })
        .collect();
    matches.sort();
    matches
}

/// Simple non-backtracking wildcard matcher supporting `*` and `?`.
fn wildcard_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0, 0);
    let mut star_pi: Option<usize> = None;
    let mut star_ti = 0;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TestDir;

    #[test]
    fn parses_concrete_hosts_excludes_wildcards_and_keeps_first_win_hints() {
        let dir = TestDir::new("ssh-config-basic");
        let ssh_dir = dir.join(".ssh");
        fs::create_dir(&ssh_dir).expect("create .ssh");
        let cfg = ssh_dir.join("config");
        fs::write(
            &cfg,
            r#"
# Global defaults should be ignored as a host entry
Host *
    ServerAliveInterval 60
    User fallback

Host prod-web prod-api *.internal !bastion
    HostName 10.0.1.10
    User deploy
    Port 2222
    ProxyJump bastion

Host prod-web
    # Subsequent block should NOT overwrite first-win User/Port, only fill missing fields
    User root
    Port 22

Match host prod-web
    User match-only-user

Host dev-box
    HostName=dev.example.com
    User=alice # inline comment
"#,
        )
        .expect("write config");

        let hosts = parse_ssh_config_file(&cfg, &ssh_dir, Some(dir.path()));
        assert_eq!(hosts.len(), 3);

        assert_eq!(hosts[0].alias, "prod-web");
        assert_eq!(hosts[0].hostname.as_deref(), Some("10.0.1.10"));
        assert_eq!(hosts[0].user.as_deref(), Some("deploy"));
        assert_eq!(hosts[0].port, Some(2222));
        assert_eq!(hosts[0].proxy_jump.as_deref(), Some("bastion"));
        assert_eq!(hosts[0].subtitle(), "deploy@10.0.1.10:2222 • via bastion");

        assert_eq!(hosts[1].alias, "prod-api");
        assert_eq!(hosts[1].hostname.as_deref(), Some("10.0.1.10"));

        assert_eq!(hosts[2].alias, "dev-box");
        assert_eq!(hosts[2].hostname.as_deref(), Some("dev.example.com"));
        assert_eq!(hosts[2].user.as_deref(), Some("alice"));
        assert_eq!(hosts[2].port, None);
        assert_eq!(hosts[2].subtitle(), "alice@dev.example.com");
    }

    #[test]
    fn follows_bounded_includes_and_globs_without_cycles() {
        let dir = TestDir::new("ssh-config-include");
        let ssh_dir = dir.join(".ssh");
        let conf_d = ssh_dir.join("config.d");
        fs::create_dir_all(&conf_d).expect("create config.d");

        fs::write(
            conf_d.join("01-work.conf"),
            "Host work-db\n  HostName db.work.local\nInclude ../config\n",
        )
        .expect("write 01-work.conf");
        fs::write(
            conf_d.join("02-lab.conf"),
            "Host lab-gpu\n  HostName 192.168.1.50\n  User ml\n",
        )
        .expect("write 02-lab.conf");
        fs::write(conf_d.join("ignore.txt"), "Host should-not-match\n").expect("write ignore.txt");

        let cfg = ssh_dir.join("config");
        fs::write(
            &cfg,
            "Include config.d/*.conf\nHost home-nas\n  HostName nas.local\n",
        )
        .expect("write root config");

        let hosts = discover_ssh_hosts(Some(dir.path()));
        let aliases: Vec<&str> = hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(aliases, vec!["work-db", "lab-gpu", "home-nas"]);
    }

    #[test]
    fn missing_config_degrades_to_empty_list() {
        let dir = TestDir::new("ssh-config-missing");
        assert!(discover_ssh_hosts(Some(dir.path())).is_empty());
        assert!(discover_ssh_hosts(None).is_empty());
    }

    #[test]
    fn include_does_not_leak_host_context_and_rejects_metacharacter_aliases() {
        let dir = TestDir::new("ssh-config-include-isolation");
        let ssh_dir = dir.join(".ssh");
        fs::create_dir_all(&ssh_dir).expect("mkdir .ssh");

        fs::write(
            ssh_dir.join("child.conf"),
            "Host child-box\n  HostName 10.0.0.2\n",
        )
        .expect("write child.conf");

        let cfg = ssh_dir.join("config");
        fs::write(
            &cfg,
            "\
Host parent-box
  HostName 10.0.0.1
Include child.conf
  User parent-user
Host bad@alias bad:port bad/path [bracket] good-alias
  HostName 10.0.0.9
",
        )
        .expect("write config");

        let hosts = parse_ssh_config_file(&cfg, &ssh_dir, Some(dir.path()));
        let aliases: Vec<&str> = hosts.iter().map(|h| h.alias.as_str()).collect();
        assert_eq!(aliases, vec!["parent-box", "child-box", "good-alias"]);

        let parent = hosts
            .iter()
            .find(|h| h.alias == "parent-box")
            .expect("parent");
        let child = hosts
            .iter()
            .find(|h| h.alias == "child-box")
            .expect("child");
        assert_eq!(
            parent.user.as_deref(),
            Some("parent-user"),
            "options after Include must remain attached to parent Host block"
        );
        assert_eq!(
            child.user, None,
            "options in parent after Include must not leak into included Host block"
        );
    }
}
