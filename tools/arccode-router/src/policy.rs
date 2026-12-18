//! Phase 6B: Pure path-normalization, hard-denylist, command-policy, and extensible
//! OS-isolation contract for ARCapp / ArcCode sandboxes.
//!
//! This module contains 100% pure logic (no Win32 calls, no subprocess spawning, no
//! filesystem I/O). Phase 6C (`sandbox.rs`) and future OS-level isolators build on top
//! of `PolicyGuard` and `OsIsolator`.

#![allow(dead_code)]

use crate::packs::PermissionMode;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Root classification of a lexically normalized path.
#[derive(Clone, Debug, PartialEq, Eq)]
enum PathRoot {
    /// Windows drive root, always stored as lowercase ASCII letter (e.g. `'d'`).
    Drive(char),
    /// Windows UNC share root (`//server/share`), compared case-insensitively.
    Unc(String, String),
    /// POSIX absolute root (`/`).
    Posix,
    /// Home-relative tilde path (`~` or `~/...`).
    HomeTilde,
    /// Relative path without an explicit root.
    Relative,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedPath {
    root: PathRoot,
    segments: Vec<String>,
}

impl ParsedPath {
    fn is_case_insensitive(&self) -> bool {
        matches!(self.root, PathRoot::Drive(_) | PathRoot::Unc(_, _))
    }

    fn is_concrete_absolute(&self) -> bool {
        matches!(
            self.root,
            PathRoot::Drive(_) | PathRoot::Unc(_, _) | PathRoot::Posix
        )
    }

    fn to_normalized_string(&self) -> String {
        match &self.root {
            PathRoot::Drive(letter) => {
                if self.segments.is_empty() {
                    format!("{letter}:/")
                } else {
                    format!("{letter}:/{}", self.segments.join("/"))
                }
            }
            PathRoot::Unc(server, share) => {
                if self.segments.is_empty() {
                    format!("//{server}/{share}")
                } else {
                    format!("//{server}/{share}/{}", self.segments.join("/"))
                }
            }
            PathRoot::Posix => {
                if self.segments.is_empty() {
                    "/".to_owned()
                } else {
                    format!("/{}", self.segments.join("/"))
                }
            }
            PathRoot::HomeTilde => {
                if self.segments.is_empty() {
                    "~".to_owned()
                } else {
                    format!("~/{}", self.segments.join("/"))
                }
            }
            PathRoot::Relative => {
                if self.segments.is_empty() {
                    ".".to_owned()
                } else {
                    self.segments.join("/")
                }
            }
        }
    }

    fn root_eq(&self, other: &Self) -> bool {
        match (&self.root, &other.root) {
            (PathRoot::Drive(a), PathRoot::Drive(b)) => a == b,
            (PathRoot::Unc(s1, sh1), PathRoot::Unc(s2, sh2)) => {
                s1.eq_ignore_ascii_case(s2) && sh1.eq_ignore_ascii_case(sh2)
            }
            (PathRoot::Posix, PathRoot::Posix) => true,
            (PathRoot::HomeTilde, PathRoot::HomeTilde) => true,
            (PathRoot::Relative, PathRoot::Relative) => true,
            _ => false,
        }
    }
}

fn parse_normalized_path(input: &str) -> Result<ParsedPath, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("[invalid_path] La ruta no puede estar vacia.".to_owned());
    }
    if trimmed.contains('\0') {
        return Err("[invalid_path] La ruta contiene caracteres NUL no permitidos.".to_owned());
    }

    // Unify separators first so both `\\?\` and `//?/` are handled uniformly.
    let unified = trimmed.replace('\\', "/");

    if unified.starts_with("//./") {
        return Err("[invalid_path] Las rutas de dispositivo Win32 (\\\\.\\) estan bloqueadas.".to_owned());
    }

    // Strip Windows extended-length verbatim prefixes (`\\?\` and `\\?\UNC\`, case-insensitive).
    let stripped: String = if unified.len() >= 8 && unified[..8].eq_ignore_ascii_case("//?/unc/") {
        format!("//{}", &unified[8..])
    } else if let Some(rest) = unified.strip_prefix("//?/") {
        rest.to_owned()
    } else {
        unified
    };

    let bytes = stripped.as_bytes();
    let (root, rest): (PathRoot, &str) = if bytes.len() >= 2
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
    {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        let after_colon = &stripped[2..];
        if after_colon.is_empty() {
            (PathRoot::Drive(drive), "")
        } else if let Some(after_slash) = after_colon.strip_prefix('/') {
            (PathRoot::Drive(drive), after_slash)
        } else {
            return Err(format!(
                "[invalid_path] Ruta relativa a unidad no permitida ('{input}'); usa una ruta absoluta."
            ));
        }
    } else if let Some(unc_rest) = stripped.strip_prefix("//") {
        let mut parts = unc_rest.split('/').filter(|s| !s.is_empty());
        let Some(server) = parts.next() else {
            return Err("[invalid_path] Ruta UNC sin servidor.".to_owned());
        };
        let Some(share) = parts.next() else {
            return Err("[invalid_path] Ruta UNC sin recurso compartido.".to_owned());
        };
        if server == "." || server == ".." || share == "." || share == ".." {
            return Err("[invalid_path] Ruta UNC invalida.".to_owned());
        }
        let remainder: Vec<&str> = parts.collect();
        let joined = remainder.join("/");
        return resolve_segments(
            PathRoot::Unc(server.to_ascii_lowercase(), share.to_ascii_lowercase()),
            &joined,
        );
    } else if let Some(after_root) = stripped.strip_prefix('/') {
        (PathRoot::Posix, after_root)
    } else if stripped == "~" {
        (PathRoot::HomeTilde, "")
    } else if let Some(after_tilde) = stripped.strip_prefix("~/") {
        (PathRoot::HomeTilde, after_tilde)
    } else {
        (PathRoot::Relative, stripped.as_str())
    };

    resolve_segments(root, rest)
}

fn resolve_segments(root: PathRoot, rest: &str) -> Result<ParsedPath, String> {
    let mut segments: Vec<String> = Vec::new();
    for part in rest.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            if segments.pop().is_none() {
                return Err(
                    "[path_traversal] La ruta contiene '..' que escapa de la raiz permitida."
                        .to_owned(),
                );
            }
            continue;
        }
        // Reject NTFS alternate data streams (`file.txt:stream`) or embedded colons inside segments.
        if part.contains(':') {
            return Err(format!(
                "[invalid_path] Segmento invalido '{part}' con ':' no permitido."
            ));
        }
        segments.push(part.to_owned());
    }
    Ok(ParsedPath { root, segments })
}

/// Portably normalizes Windows and POSIX paths without requiring the target to exist on disk:
/// - Strips `\\?\` / `\\?\UNC\` extended-length prefixes
/// - Unifies separators to `/`
/// - Lowercases Windows drive letters (`D:` -> `d:`)
/// - Lexically resolves `.` and `..`
/// - Rejects `..` escaping above root, drive-relative paths (`D:foo`), NUL bytes, and NTFS streams
pub fn normalize_path(input: &str) -> Result<String, String> {
    Ok(parse_normalized_path(input)?.to_normalized_string())
}

fn fnv1a_hex(data: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in data {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

/// Computes a deterministic 16-character lowercase hexadecimal FNV-1a hash for a project path.
///
/// Guarantees the same hash for equivalent Windows representations such as
/// `D:\Repo\App`, `d:/repo/app/`, and `\\?\D:\Repo\App`.
pub fn project_hash(canonical_path: &str) -> String {
    let key = match parse_normalized_path(canonical_path) {
        Ok(parsed) => {
            let norm = parsed.to_normalized_string();
            if parsed.is_case_insensitive() {
                norm.to_ascii_lowercase()
            } else {
                norm
            }
        }
        Err(_) => canonical_path
            .trim()
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_ascii_lowercase(),
    };
    fnv1a_hex(key.as_bytes())
}

/// Safe component-level containment check: returns `true` iff `child` is strictly equal to or
/// nested inside `root`. Prevents prefix false positives such as `D:\sandboxes\abc` vs
/// `D:\sandboxes\abcdef`.
pub fn is_within(child: &str, root: &str) -> bool {
    let Ok(parsed_root) = parse_normalized_path(root) else {
        return false;
    };
    let Ok(parsed_child) = parse_normalized_path(child) else {
        return false;
    };
    is_within_parsed(&parsed_child, &parsed_root)
}

fn is_within_parsed(child: &ParsedPath, root: &ParsedPath) -> bool {
    if !child.root_eq(root) || child.segments.len() < root.segments.len() {
        return false;
    }
    let ci = root.is_case_insensitive();
    root.segments
        .iter()
        .zip(child.segments.iter())
        .all(|(r, c)| if ci { r.eq_ignore_ascii_case(c) } else { r == c })
}

/// Decision returned by path access validation.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PolicyDecision {
    Allow { normalized_path: String },
    Deny { reason: String, rule: String },
}

impl PolicyDecision {
    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::Allow { .. })
    }

    pub fn is_denied(&self) -> bool {
        matches!(self, Self::Deny { .. })
    }

    pub fn rule(&self) -> Option<&str> {
        match self {
            Self::Allow { .. } => None,
            Self::Deny { rule, .. } => Some(rule.as_str()),
        }
    }
}

/// Decision returned by command classification.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandDecision {
    Allow { reason: String },
    RequireApproval { reason: String, rule: String },
    Deny { reason: String, rule: String },
}

impl CommandDecision {
    pub fn is_allowed(&self) -> bool {
        matches!(self, Self::Allow { .. })
    }

    pub fn requires_approval(&self) -> bool {
        matches!(self, Self::RequireApproval { .. })
    }

    pub fn is_denied(&self) -> bool {
        matches!(self, Self::Deny { .. })
    }
}

const DENIED_SSH_FILES: &[&str] = &[
    "id_rsa",
    "id_rsa.pub",
    "id_ed25519",
    "id_ed25519.pub",
    "id_ecdsa",
    "id_dsa",
    "authorized_keys",
    "known_hosts",
];

const DENIED_CREDENTIAL_FILES: &[&str] = &[
    "credentials.json",
    "credentials",
    ".netrc",
    "_netrc",
    ".npmrc",
    ".pypirc",
    ".pgpass",
    ".my.cnf",
    ".git-credentials",
    "auth.json",
    "token.json",
    "secrets.json",
    "secrets.yaml",
    "secrets.yml",
    "service-account.json",
    "kubeconfig",
    ".htpasswd",
    "id_rsa",
    "id_ed25519",
];

const DENIED_CREDENTIAL_EXTENSIONS: &[&str] = &[
    ".pem", ".key", ".p12", ".pfx", ".jks", ".keystore", ".kdbx",
];

const DENIED_CREDENTIAL_DIRS: &[&str] = &[".aws", ".gnupg", ".kube"];

const DENIED_POWERSHELL_PROFILE_FILES: &[&str] = &[
    "microsoft.powershell_profile.ps1",
    "microsoft.vscode_profile.ps1",
    "microsoft.powershellise_profile.ps1",
    "profile.ps1",
    "currentusercurrenthost.ps1",
    "currentuserallhosts.ps1",
];

fn has_consecutive_pair(lower_segs: &[String], a: &str, b: &str) -> bool {
    lower_segs.windows(2).any(|w| w[0] == a && w[1] == b)
}

fn has_consecutive_triple(lower_segs: &[String], a: &str, b: &str, c: &str) -> bool {
    lower_segs
        .windows(3)
        .any(|w| w[0] == a && w[1] == b && w[2] == c)
}

/// Checks the hard denylist against parsed path segments.
/// Returns `Some((rule, reason))` whenever the path touches a forbidden target,
/// even if the target is nested inside `allowed_root`.
fn check_hard_denylist(parsed: &ParsedPath, inside_allowed_root: bool) -> Option<(&'static str, String)> {
    let lower: Vec<String> = parsed
        .segments
        .iter()
        .map(|s| s.to_ascii_lowercase())
        .collect();

    // 1. `.env` and `.env.*`
    if lower.iter().any(|s| s == ".env" || s.starts_with(".env.")) {
        return Some((
            "denied_env_file",
            "Acceso bloqueado a archivo de variables de entorno (.env / .env.*).".to_owned(),
        ));
    }

    // 2. `.ssh` directory or SSH private key files
    if lower.iter().any(|s| s == ".ssh")
        || lower
            .last()
            .is_some_and(|f| DENIED_SSH_FILES.contains(&f.as_str()))
    {
        return Some((
            "denied_ssh",
            "Acceso bloqueado a directorio o claves SSH (.ssh).".to_owned(),
        ));
    }

    // 3. Global OpenCode config/data (`~/.config/opencode`, `~/.local/share/opencode`)
    if has_consecutive_pair(&lower, ".config", "opencode")
        || has_consecutive_triple(&lower, ".local", "share", "opencode")
    {
        return Some((
            "denied_opencode_config",
            "Acceso bloqueado a la configuracion externa de OpenCode (.config/opencode).".to_owned(),
        ));
    }

    // 4. Global Herdr config (`~/.config/herdr-app`)
    if has_consecutive_pair(&lower, ".config", "herdr-app")
        || has_consecutive_pair(&lower, ".config", "herdr")
    {
        return Some((
            "denied_herdr_config",
            "Acceso bloqueado a la configuracion externa de Herdr (.config/herdr-app).".to_owned(),
        ));
    }

    // 5. PowerShell profiles (`Microsoft.PowerShell_profile.ps1`, `WindowsPowerShell`, `Documents/PowerShell`)
    let last_file = lower.last().map(String::as_str).unwrap_or("");
    if DENIED_POWERSHELL_PROFILE_FILES.contains(&last_file)
        || lower.iter().any(|s| s == "windowspowershell")
        || has_consecutive_pair(&lower, "documents", "powershell")
        || has_consecutive_pair(&lower, "powershell", "7")
        || (lower.iter().any(|s| s == "powershell")
            && last_file.ends_with(".ps1")
            && last_file.contains("profile"))
    {
        return Some((
            "denied_powershell_profile",
            "Acceso bloqueado al perfil o directorio de configuracion de PowerShell.".to_owned(),
        ));
    }

    // 6. Common credential stores, keyrings, and secret files
    if lower
        .iter()
        .any(|s| DENIED_CREDENTIAL_DIRS.contains(&s.as_str()))
        || has_consecutive_pair(&lower, "microsoft", "credentials")
        || DENIED_CREDENTIAL_FILES.contains(&last_file)
        || DENIED_CREDENTIAL_EXTENSIONS
            .iter()
            .any(|ext| last_file.ends_with(ext))
    {
        return Some((
            "denied_credentials_file",
            "Acceso bloqueado a archivo o directorio de credenciales.".to_owned(),
        ));
    }

    // 7. Parent `.git` directory outside worktree control (and direct `.git` metadata tampering)
    if lower.iter().any(|s| s == ".git") {
        if !inside_allowed_root {
            return Some((
                "denied_parent_git",
                "Acceso bloqueado al directorio .git padre fuera del control del worktree."
                    .to_owned(),
            ));
        }
        return Some((
            "denied_git_metadata",
            "Acceso directo bloqueado a metadatos internos .git del worktree.".to_owned(),
        ));
    }

    None
}

/// Resolves a candidate path against `allowed_root` (if relative) and checks:
/// 1. Lexical validity & no root-escaping `..` traversal
/// 2. Hard denylist (blocked even when inside `allowed_root`)
/// 3. Component-level containment within `allowed_root`
pub fn validate_path_access(candidate: &str, allowed_root: &str) -> PolicyDecision {
    let parsed_root = match parse_normalized_path(allowed_root) {
        Ok(r) if r.is_concrete_absolute() => r,
        Ok(_) => {
            return PolicyDecision::Deny {
                rule: "invalid_allowed_root".to_owned(),
                reason: "La raiz permitida (allowed_root) debe ser una ruta absoluta concreta."
                    .to_owned(),
            };
        }
        Err(reason) => {
            return PolicyDecision::Deny {
                rule: "invalid_allowed_root".to_owned(),
                reason,
            };
        }
    };

    let trimmed = candidate.trim();
    if trimmed.is_empty() {
        return PolicyDecision::Deny {
            rule: "invalid_path".to_owned(),
            reason: "La ruta candidata no puede estar vacia.".to_owned(),
        };
    }

    // Determine whether candidate is relative to `allowed_root` or standalone absolute/tilde.
    let unified = trimmed.replace('\\', "/");
    let looks_absolute_or_tilde = unified.starts_with('/')
        || unified == "~"
        || unified.starts_with("~/")
        || (unified.len() >= 2
            && unified.as_bytes()[0].is_ascii_alphabetic()
            && unified.as_bytes()[1] == b':');

    let parsed_candidate = if looks_absolute_or_tilde {
        match parse_normalized_path(trimmed) {
            Ok(p) => p,
            Err(reason) => {
                let rule = if reason.contains("[path_traversal]") {
                    "path_traversal"
                } else {
                    "invalid_path"
                };
                return PolicyDecision::Deny {
                    rule: rule.to_owned(),
                    reason,
                };
            }
        }
    } else {
        let root_str = parsed_root.to_normalized_string();
        let joined = if root_str.ends_with('/') {
            format!("{root_str}{unified}")
        } else {
            format!("{root_str}/{unified}")
        };
        match parse_normalized_path(&joined) {
            Ok(p) => p,
            Err(reason) => {
                let rule = if reason.contains("[path_traversal]") {
                    "path_traversal"
                } else {
                    "invalid_path"
                };
                return PolicyDecision::Deny {
                    rule: rule.to_owned(),
                    reason,
                };
            }
        }
    };

    let inside = is_within_parsed(&parsed_candidate, &parsed_root);

    if let Some((rule, reason)) = check_hard_denylist(&parsed_candidate, inside) {
        return PolicyDecision::Deny {
            rule: rule.to_owned(),
            reason,
        };
    }

    if !inside {
        return PolicyDecision::Deny {
            rule: "outside_allowed_root".to_owned(),
            reason: format!(
                "La ruta '{}' esta fuera del worktree permitido '{}'.",
                parsed_candidate.to_normalized_string(),
                parsed_root.to_normalized_string()
            ),
        };
    }

    PolicyDecision::Allow {
        normalized_path: parsed_candidate.to_normalized_string(),
    }
}

/// Resolves `target` on disk via `std::fs::canonicalize`; if the final file/subdirectories do
/// not exist yet, canonicalizes the nearest existing ancestor and re-appends the remaining tail.
fn canonicalize_with_missing_tail(target: &Path) -> Result<PathBuf, String> {
    if let Ok(canon) = std::fs::canonicalize(target) {
        return Ok(canon);
    }
    let mut missing_tail: Vec<std::ffi::OsString> = Vec::new();
    let mut cursor = target;
    loop {
        let Some(name) = cursor.file_name() else {
            return Err(format!(
                "No se encontro ningun ancestro existente en disco para '{}'.",
                target.display()
            ));
        };
        missing_tail.push(name.to_os_string());
        let Some(parent) = cursor.parent() else {
            return Err(format!(
                "No se encontro ningun ancestro existente en disco para '{}'.",
                target.display()
            ));
        };
        if parent.as_os_str().is_empty() {
            return Err(format!(
                "No se encontro ningun ancestro existente en disco para '{}'.",
                target.display()
            ));
        }
        if let Ok(canon_parent) = std::fs::canonicalize(parent) {
            let mut resolved = canon_parent;
            for part in missing_tail.into_iter().rev() {
                resolved.push(part);
            }
            return Ok(resolved);
        }
        cursor = parent;
    }
}

/// Validates a path both lexically (`validate_path_access`) and physically on disk using
/// `std::fs::canonicalize` to defeat symlink and NTFS junction escapes.
///
/// - Rejects lexical traversal, invalid paths, and hard-denied names before touching disk.
/// - Canonicalizes `allowed_root` and `candidate` (or its nearest existing ancestor when the
///   target file has not been created yet), normalizes both with `normalize_path` (stripping
///   Windows `\\?\` prefixes), and re-checks `is_within` + the hard denylist.
/// - Returns `PolicyDecision::Deny` with `rule = "symlink_or_junction_escape"` whenever the
///   resolved physical target escapes `allowed_root` or points to a protected path.
pub fn validate_existing_path_access(candidate: &Path, allowed_root: &Path) -> PolicyDecision {
    let cand_str = candidate.to_string_lossy();
    let root_str = allowed_root.to_string_lossy();

    let lexical_norm = match validate_path_access(&cand_str, &root_str) {
        PolicyDecision::Allow { normalized_path } => normalized_path,
        deny @ PolicyDecision::Deny { .. } => return deny,
    };

    let canon_root = match std::fs::canonicalize(allowed_root) {
        Ok(p) => p,
        Err(e) => {
            return PolicyDecision::Deny {
                rule: "invalid_allowed_root".to_owned(),
                reason: format!(
                    "No se pudo resolver allowed_root '{}' en disco: {e}",
                    allowed_root.display()
                ),
            };
        }
    };
    let parsed_root = match parse_normalized_path(&canon_root.to_string_lossy()) {
        Ok(p) if p.is_concrete_absolute() => p,
        Ok(_) => {
            return PolicyDecision::Deny {
                rule: "invalid_allowed_root".to_owned(),
                reason: "allowed_root canonicalizado no es una ruta absoluta concreta.".to_owned(),
            };
        }
        Err(reason) => {
            return PolicyDecision::Deny {
                rule: "invalid_allowed_root".to_owned(),
                reason,
            };
        }
    };

    let target_on_disk = PathBuf::from(&lexical_norm);
    let resolved_disk = match canonicalize_with_missing_tail(&target_on_disk) {
        Ok(p) => p,
        Err(reason) => {
            return PolicyDecision::Deny {
                rule: "invalid_path".to_owned(),
                reason,
            };
        }
    };

    let parsed_resolved = match parse_normalized_path(&resolved_disk.to_string_lossy()) {
        Ok(p) => p,
        Err(reason) => {
            return PolicyDecision::Deny {
                rule: "symlink_or_junction_escape".to_owned(),
                reason: format!("Ruta fisica invalida tras canonicalizar: {reason}"),
            };
        }
    };

    let inside = is_within_parsed(&parsed_resolved, &parsed_root);
    if !inside {
        return PolicyDecision::Deny {
            rule: "symlink_or_junction_escape".to_owned(),
            reason: format!(
                "La ruta fisica '{}' escapa del worktree '{}' a traves de un symlink o NTFS junction.",
                parsed_resolved.to_normalized_string(),
                parsed_root.to_normalized_string()
            ),
        };
    }

    if let Some((_deny_rule, deny_reason)) = check_hard_denylist(&parsed_resolved, inside) {
        return PolicyDecision::Deny {
            rule: "symlink_or_junction_escape".to_owned(),
            reason: format!(
                "La ruta fisica '{}' redirige hacia una ruta bloqueada: {deny_reason}",
                parsed_resolved.to_normalized_string()
            ),
        };
    }

    PolicyDecision::Allow {
        normalized_path: parsed_resolved.to_normalized_string(),
    }
}

fn base_program_name(program: &str) -> String {
    let unified = program
        .trim()
        .trim_matches('"')
        .trim_matches('\'')
        .replace('\\', "/");
    let leaf = unified.rsplit('/').next().unwrap_or("").to_ascii_lowercase();
    for ext in [".exe", ".cmd", ".bat", ".com", ".ps1"] {
        if let Some(stripped) = leaf.strip_suffix(ext) {
            return stripped.to_owned();
        }
    }
    leaf
}

fn looks_like_path_token(token: &str) -> bool {
    let t = token.trim().trim_matches('"').trim_matches('\'');
    if t.is_empty() || t.starts_with("http://") || t.starts_with("https://") {
        return false;
    }
    t.starts_with('/')
        || t.starts_with('\\')
        || t == "~"
        || t.starts_with("~/")
        || t.starts_with("~\\")
        || t.starts_with("./")
        || t.starts_with(".\\")
        || t.starts_with("../")
        || t.starts_with("..\\")
        || t == ".."
        || (t.len() >= 2 && t.as_bytes()[0].is_ascii_alphabetic() && t.as_bytes()[1] == b':')
        || t.contains('/')
        || t.contains('\\')
}

fn extract_candidate_tokens(arg: &str) -> Vec<&str> {
    let trimmed = arg.trim().trim_matches('"').trim_matches('\'');
    if trimmed.is_empty() {
        return Vec::new();
    }
    let mut out = vec![trimmed];
    if let Some((_, rhs)) = trimmed.split_once('=') {
        let val = rhs.trim().trim_matches('"').trim_matches('\'');
        if !val.is_empty() {
            out.push(val);
        }
    }
    out
}

fn inspect_token_against_denylist(token: &str, allowed_root: Option<&str>) -> Option<CommandDecision> {
    let t = token.trim().trim_matches('"').trim_matches('\'');
    if t.is_empty() || t.starts_with("http://") || t.starts_with("https://") {
        return None;
    }

    // If an explicit allowed_root is provided, enforce full path containment for path-like tokens
    // and hard-denylist checks for bare filenames (without falsely rejecting non-path tokens
    // such as `policy::tests` or commit messages containing `:`).
    if let Some(root) = allowed_root {
        if looks_like_path_token(t) {
            if let PolicyDecision::Deny { reason, rule } = validate_path_access(t, root) {
                return Some(CommandDecision::Deny { reason, rule });
            }
            return None;
        }
        if !t.starts_with('-') {
            let bare = ParsedPath {
                root: PathRoot::Relative,
                segments: vec![t.to_owned()],
            };
            if let Some((rule, reason)) = check_hard_denylist(&bare, true) {
                return Some(CommandDecision::Deny {
                    rule: rule.to_owned(),
                    reason,
                });
            }
            // Also guard NTFS ADS on bare denied filenames (e.g. `.env:Zone.Identifier`)
            // while ignoring Rust module paths (`::`) and prose with spaces.
            if !t.contains("::") && !t.contains(' ') {
                if let Some((stem, _)) = t.split_once(':') {
                    let bare_stem = ParsedPath {
                        root: PathRoot::Relative,
                        segments: vec![stem.to_owned()],
                    };
                    if let Some((rule, reason)) = check_hard_denylist(&bare_stem, true) {
                        return Some(CommandDecision::Deny {
                            rule: rule.to_owned(),
                            reason,
                        });
                    }
                }
            }
        }
        return None;
    }

    // Standalone `validate_command` without an allowed_root: still catch hard-denied paths/files
    // and root-escaping traversal.
    let unified = t.replace('\\', "/");
    if unified.starts_with("../") || unified.contains("/../") || unified == ".." {
        if unified.to_ascii_lowercase().contains(".git") {
            return Some(CommandDecision::Deny {
                rule: "denied_parent_git".to_owned(),
                reason: "Acceso bloqueado al directorio .git padre via traversal ('..').".to_owned(),
            });
        }
        return Some(CommandDecision::Deny {
            rule: "path_traversal".to_owned(),
            reason: format!("Argumento con traversal de ruta ('{t}') bloqueado."),
        });
    }

    if let Ok(parsed) = parse_normalized_path(t) {
        if let Some((rule, reason)) = check_hard_denylist(&parsed, false) {
            return Some(CommandDecision::Deny {
                rule: rule.to_owned(),
                reason,
            });
        }
    } else if looks_like_path_token(t) {
        return Some(CommandDecision::Deny {
            rule: "path_traversal".to_owned(),
            reason: format!("Ruta invalida o traversal bloqueado en argumento '{t}'."),
        });
    }

    None
}

fn contains_destructive_shell_snippet(joined_lower: &str) -> Option<(&'static str, String)> {
    let destructive_patterns: &[(&str, &str)] = &[
        ("rm -rf /", "Eliminacion recursiva destructiva sobre raiz bloqueada."),
        ("rm -fr /", "Eliminacion recursiva destructiva sobre raiz bloqueada."),
        ("rm -rf ~", "Eliminacion recursiva destructiva sobre HOME bloqueada."),
        ("rm -rf ..", "Eliminacion recursiva sobre directorio padre bloqueada."),
        ("remove-item -recurse -force c:\\", "Eliminacion recursiva destructiva en PowerShell bloqueada."),
        ("remove-item -recurse -force /", "Eliminacion recursiva destructiva en PowerShell bloqueada."),
        ("del /s /q c:\\", "Eliminacion recursiva destructiva en cmd bloqueada."),
        ("rmdir /s /q c:\\", "Eliminacion recursiva destructiva en cmd bloqueada."),
        ("format c:", "Formateo de disco bloqueado."),
        ("invoke-expression", "Ejecucion dinamica Invoke-Expression bloqueada."),
        ("downloadstring(", "Descarga y ejecucion remota en memoria bloqueada."),
        ("| iex", "Pipeline remoto hacia iex bloqueado."),
        ("| sh", "Pipeline remoto hacia sh bloqueado."),
        ("| bash", "Pipeline remoto hacia bash bloqueado."),
        ("| powershell", "Pipeline remoto hacia PowerShell bloqueado."),
        ("| pwsh", "Pipeline remoto hacia pwsh bloqueado."),
    ];
    for (pat, msg) in destructive_patterns {
        if joined_lower.contains(pat) {
            return Some(("destructive_shell", (*msg).to_owned()));
        }
    }
    None
}

fn validate_command_internal(
    program: &str,
    args: &[String],
    permission_mode: &PermissionMode,
    allowed_root: Option<&str>,
) -> CommandDecision {
    let trimmed_program = program.trim();
    if trimmed_program.is_empty() {
        return CommandDecision::Deny {
            rule: "empty_program".to_owned(),
            reason: "El nombre del programa no puede estar vacio.".to_owned(),
        };
    }

    // If `program` itself is a path (e.g. `C:\Program Files\Git\cmd\git.exe` or `../../evil.exe`),
    // enforce traversal and hard-denylist checks without requiring system binaries to live inside `allowed_root`.
    if looks_like_path_token(trimmed_program) {
        if let Some(deny) = inspect_token_against_denylist(trimmed_program, None) {
            return deny;
        }
    }

    let base = base_program_name(trimmed_program);
    let lower_args: Vec<String> = args.iter().map(|a| a.to_ascii_lowercase()).collect();
    let joined_lower = format!("{base} {}", lower_args.join(" "));

    // 1. Always-blocked dangerous system / elevation / credential programs
    const HARD_DENY_PROGRAMS: &[(&str, &str, &str)] = &[
        ("sudo", "privilege_escalation", "Elevacion de privilegios (sudo) bloqueada."),
        ("su", "privilege_escalation", "Cambio de usuario privilegiado (su) bloqueado."),
        ("runas", "privilege_escalation", "Elevacion de privilegios (runas) bloqueada."),
        ("doas", "privilege_escalation", "Elevacion de privilegios (doas) bloqueada."),
        ("gsudo", "privilege_escalation", "Elevacion de privilegios (gsudo) bloqueada."),
        ("cmdkey", "credential_access", "Acceso a Windows Credential Manager (cmdkey) bloqueado."),
        ("vaultcmd", "credential_access", "Acceso a Windows Vault (vaultcmd) bloqueado."),
        ("format", "destructive_system", "Comando de formateo de disco bloqueado."),
        ("diskpart", "destructive_system", "Particionado de disco (diskpart) bloqueado."),
        ("bcdedit", "destructive_system", "Modificacion de arranque (bcdedit) bloqueada."),
        ("reg", "destructive_system", "Modificacion del registro de Windows (reg) bloqueada."),
        ("regedit", "destructive_system", "Modificacion del registro de Windows (regedit) bloqueada."),
        ("shutdown", "destructive_system", "Apagado/reinicio del sistema bloqueado."),
        ("reboot", "destructive_system", "Reinicio del sistema bloqueado."),
        ("mkfs", "destructive_system", "Creacion/formateo de sistema de archivos bloqueado."),
        ("fdisk", "destructive_system", "Particionado de disco (fdisk) bloqueado."),
        ("dd", "destructive_system", "Escritura de bloques crudos (dd) bloqueada."),
        ("takeown", "destructive_system", "Cambio de propietario NTFS (takeown) bloqueado."),
    ];
    for (prog, rule, msg) in HARD_DENY_PROGRAMS {
        if base == *prog {
            return CommandDecision::Deny {
                rule: (*rule).to_owned(),
                reason: (*msg).to_owned(),
            };
        }
    }

    // 2. Shell bypass flags (PowerShell encoded commands / ExecutionPolicy bypass)
    if matches!(base.as_str(), "powershell" | "pwsh") {
        let has_bypass = lower_args.iter().any(|a| {
            matches!(
                a.as_str(),
                "-encodedcommand" | "-enc" | "-ec" | "-e" | "bypass" | "unrestricted"
            )
        });
        if has_bypass {
            return CommandDecision::Deny {
                rule: "shell_bypass".to_owned(),
                reason: "Flags de bypass o comandos codificados de PowerShell bloqueados."
                    .to_owned(),
            };
        }
    }

    // 3. Destructive inline shell snippets or `engram sync` (per workspace rules)
    if let Some((rule, reason)) = contains_destructive_shell_snippet(&joined_lower) {
        return CommandDecision::Deny {
            rule: rule.to_owned(),
            reason,
        };
    }
    if base == "engram" && lower_args.first().map(String::as_str) == Some("sync") {
        return CommandDecision::Deny {
            rule: "forbidden_engram_sync".to_owned(),
            reason: "engram sync esta prohibido para evitar ensuciar el repositorio con .engram/."
                .to_owned(),
        };
    }

    // 4. Git-specific host protection: block `--global`/`--system` config writes and `--git-dir` override
    if base == "git" {
        if lower_args.iter().any(|a| a == "--global" || a == "--system")
            && lower_args.iter().any(|a| a == "config")
        {
            return CommandDecision::Deny {
                rule: "denied_host_git_config".to_owned(),
                reason: "Modificar la configuracion global o de sistema de Git esta bloqueado."
                    .to_owned(),
            };
        }
        if lower_args
            .iter()
            .any(|a| a == "--git-dir" || a.starts_with("--git-dir="))
        {
            return CommandDecision::Deny {
                rule: "denied_parent_git".to_owned(),
                reason: "Reasignar --git-dir manualmente esta bloqueado dentro del worktree."
                    .to_owned(),
            };
        }
    }

    // 5. Inspect every argument token (and whitespace sub-tokens inside shell `-c` / `/c` commands)
    for arg in args {
        for candidate in extract_candidate_tokens(arg) {
            if let Some(deny) = inspect_token_against_denylist(candidate, allowed_root) {
                return deny;
            }
        }
        // Also inspect tokens inside shell command strings (e.g. `bash -c "cat .env"`).
        if matches!(base.as_str(), "sh" | "bash" | "zsh" | "cmd" | "powershell" | "pwsh")
            && arg.contains(char::is_whitespace)
        {
            for piece in arg.split_whitespace() {
                for candidate in extract_candidate_tokens(piece) {
                    if let Some(deny) = inspect_token_against_denylist(candidate, allowed_root) {
                        return deny;
                    }
                }
            }
        }
    }

    // 6. Destructive recursive delete (`rm -rf` on root/parent, `rd`/`rmdir /s` on parent)
    if base == "rm" {
        let recursive = lower_args
            .iter()
            .any(|a| a == "-r" || a == "-rf" || a == "-fr" || a == "--recursive");
        let dangerous_target = lower_args
            .iter()
            .any(|a| matches!(a.as_str(), "/" | "/*" | "~" | ".." | "../" | "*"));
        if recursive && dangerous_target {
            return CommandDecision::Deny {
                rule: "destructive_delete".to_owned(),
                reason: "Eliminacion recursiva sobre objetivo amplio o padre bloqueada.".to_owned(),
            };
        }
    }

    // 7. Safe read-only & standard developer build/test tools -> Allow in all permission modes
    const SAFE_READ_ONLY: &[&str] = &[
        "ls", "dir", "pwd", "echo", "cat", "type", "head", "tail", "wc", "find", "rg", "ripgrep",
        "grep", "fd", "tree", "which", "where", "stat", "file", "diff", "sort", "uniq",
    ];
    if SAFE_READ_ONLY.contains(&base.as_str()) {
        return CommandDecision::Allow {
            reason: format!("Comando de lectura segura '{base}' permitido."),
        };
    }

    if base == "git" {
        let sub = lower_args
            .iter()
            .find(|a| !a.starts_with('-'))
            .map(String::as_str)
            .unwrap_or("");
        if matches!(
            sub,
            "status" | "diff" | "log" | "show" | "rev-parse" | "ls-files" | "grep" | "describe"
        ) {
            return CommandDecision::Allow {
                reason: format!("Subcomando git de solo lectura ('git {sub}') permitido."),
            };
        }
        if matches!(sub, "push" | "reset" | "clean") {
            return match permission_mode {
                PermissionMode::Turbo => CommandDecision::Allow {
                    reason: format!("Subcomando 'git {sub}' permitido en modo turbo."),
                },
                PermissionMode::Review | PermissionMode::Auto => CommandDecision::RequireApproval {
                    rule: "git_mutation".to_owned(),
                    reason: format!("'git {sub}' requiere aprobacion del usuario."),
                },
            };
        }
        return match permission_mode {
            PermissionMode::Review => CommandDecision::RequireApproval {
                rule: "review_mode_mutation".to_owned(),
                reason: format!("En modo review, 'git {sub}' requiere aprobacion."),
            },
            PermissionMode::Auto | PermissionMode::Turbo => CommandDecision::Allow {
                reason: format!("Subcomando local 'git {sub}' permitido en modo {permission_mode:?}."),
            },
        };
    }

    if matches!(
        base.as_str(),
        "cargo" | "rustc" | "rustfmt" | "zig" | "pytest" | "tsc" | "eslint" | "prettier" | "vitest" | "jest"
    ) {
        let sub = lower_args.first().map(String::as_str).unwrap_or("");
        if base == "cargo" && matches!(sub, "publish" | "install" | "login") {
            return match permission_mode {
                PermissionMode::Turbo => CommandDecision::Allow {
                    reason: format!("'cargo {sub}' permitido en modo turbo."),
                },
                PermissionMode::Review | PermissionMode::Auto => CommandDecision::RequireApproval {
                    rule: "package_publish_or_install".to_owned(),
                    reason: format!("'cargo {sub}' requiere aprobacion."),
                },
            };
        }
        return CommandDecision::Allow {
            reason: format!("Herramienta de desarrollo '{base}' permitida dentro del worktree."),
        };
    }

    if matches!(base.as_str(), "npm" | "pnpm" | "yarn" | "bun" | "go") {
        let sub = lower_args.first().map(String::as_str).unwrap_or("");
        if matches!(
            sub,
            "test" | "run" | "build" | "lint" | "check" | "typecheck" | "vet" | "fmt"
        ) {
            return CommandDecision::Allow {
                reason: format!("Comando de desarrollo '{base} {sub}' permitido."),
            };
        }
    }

    // 8. Interactive shells, network tools, and generic mutating commands depend on PermissionMode
    let is_shell_or_network = matches!(
        base.as_str(),
        "sh" | "bash" | "zsh" | "cmd" | "powershell" | "pwsh" | "curl" | "wget" | "rm" | "del" | "rmdir" | "rd"
    );

    match permission_mode {
        PermissionMode::Review => CommandDecision::RequireApproval {
            rule: "review_mode_approval".to_owned(),
            reason: format!("En modo review, el comando '{base}' requiere aprobacion explicita."),
        },
        PermissionMode::Auto => {
            if is_shell_or_network {
                CommandDecision::RequireApproval {
                    rule: "auto_mode_shell_or_network".to_owned(),
                    reason: format!(
                        "El comando '{base}' (shell, red o borrado) requiere aprobacion en modo auto."
                    ),
                }
            } else {
                CommandDecision::Allow {
                    reason: format!("Comando local '{base}' permitido en modo auto."),
                }
            }
        }
        PermissionMode::Turbo => CommandDecision::Allow {
            reason: format!("Comando '{base}' permitido en modo turbo (tras pasar la denylist dura)."),
        },
    }
}

/// Classifies a command into `Allow`, `RequireApproval`, or `Deny` according to the hard
/// denylist, destructive/bypass guards, and active `PermissionMode`.
pub fn validate_command(
    program: &str,
    args: &[String],
    permission_mode: &PermissionMode,
) -> CommandDecision {
    validate_command_internal(program, args, permission_mode, None)
}

/// Stateful policy guard bound to a normalized `allowed_root` (typically a git worktree)
/// and a `PermissionMode`.
#[derive(Clone, Debug)]
pub struct PolicyGuard {
    allowed_root: String,
    permission_mode: PermissionMode,
}

impl PolicyGuard {
    pub fn new(allowed_root: impl AsRef<Path>, permission_mode: PermissionMode) -> Result<Self, String> {
        let raw = allowed_root.as_ref().to_string_lossy();
        let parsed = parse_normalized_path(&raw)?;
        if !parsed.is_concrete_absolute() {
            return Err(
                "[invalid_allowed_root] allowed_root debe ser una ruta absoluta concreta."
                    .to_owned(),
            );
        }
        if let Some((rule, reason)) = check_hard_denylist(&parsed, false) {
            return Err(format!("[{rule}] {reason}"));
        }
        Ok(Self {
            allowed_root: parsed.to_normalized_string(),
            permission_mode,
        })
    }

    pub fn allowed_root(&self) -> &str {
        &self.allowed_root
    }

    pub fn permission_mode(&self) -> &PermissionMode {
        &self.permission_mode
    }

    pub fn is_within(child: &str, root: &str) -> bool {
        is_within(child, root)
    }

    pub fn validate_path_access(&self, candidate: &str) -> PolicyDecision {
        validate_path_access(candidate, &self.allowed_root)
    }

    pub fn validate_existing_path_access(&self, candidate: &Path) -> PolicyDecision {
        validate_existing_path_access(candidate, Path::new(&self.allowed_root))
    }

    pub fn validate_command(&self, program: &str, args: &[String]) -> CommandDecision {
        validate_command_internal(program, args, &self.permission_mode, Some(&self.allowed_root))
    }
}

// =============================================================================================
// Extensible OS Isolation Contract (Phase 6B -> consumed by Phase 6C sandbox.rs)
// =============================================================================================

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IsolationCapabilities {
    pub path_policy: bool,
    pub command_policy: bool,
    pub process_tree_kill: bool,
    pub memory_limit: bool,
    pub cpu_limit: bool,
    pub network_isolation: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreparedCommand {
    pub program: String,
    pub args: Vec<String>,
    pub current_dir: PathBuf,
    pub normalized_worktree_root: String,
    pub isolator: String,
    pub decision: CommandDecision,
    pub env_overrides: BTreeMap<String, String>,
}

/// Extensible OS-level process isolation contract.
///
/// Phase 6B ships `LogicalPolicyIsolator` (pure path/command policy + `current_dir` pinning).
///
/// **Future local Windows extension point (`WindowsJobObjectIsolator`):**
/// A Windows-specific implementation in Phase 6C/6D can compose `LogicalPolicyIsolator` to
/// validate paths and commands first, then attach the spawned child process to a Win32 Job
/// Object (`CreateJobObjectW` + `SetInformationJobObject` with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`
/// and optional memory/process limits, spawned with `CREATE_NO_WINDOW`) without changing any
/// caller that depends on `dyn OsIsolator`.
pub trait OsIsolator: Send + Sync {
    fn name(&self) -> &'static str;
    fn check_capabilities(&self) -> IsolationCapabilities;
    fn prepare_command(
        &self,
        worktree_root: &Path,
        program: &str,
        args: &[String],
    ) -> Result<PreparedCommand, String>;
}

/// Pure policy-based isolator that enforces `PolicyGuard` rules and pins `current_dir`
/// strictly to the validated `worktree_root`.
///
/// Extension point: wrap this struct inside a future `WindowsJobObjectIsolator` to add
/// OS-enforced process-tree termination and resource caps while keeping all policy checks
/// identical and testable on every platform.
#[derive(Clone, Debug)]
pub struct LogicalPolicyIsolator {
    permission_mode: PermissionMode,
    allowed_root: Option<String>,
}

impl LogicalPolicyIsolator {
    pub fn new(permission_mode: PermissionMode) -> Self {
        Self {
            permission_mode,
            allowed_root: None,
        }
    }

    pub fn from_guard(guard: PolicyGuard) -> Self {
        Self {
            permission_mode: guard.permission_mode().clone(),
            allowed_root: Some(guard.allowed_root().to_owned()),
        }
    }
}

impl Default for LogicalPolicyIsolator {
    fn default() -> Self {
        Self::new(PermissionMode::Review)
    }
}

impl OsIsolator for LogicalPolicyIsolator {
    fn name(&self) -> &'static str {
        "logical-policy"
    }

    fn check_capabilities(&self) -> IsolationCapabilities {
        IsolationCapabilities {
            path_policy: true,
            command_policy: true,
            process_tree_kill: false,
            memory_limit: false,
            cpu_limit: false,
            network_isolation: false,
        }
    }

    fn prepare_command(
        &self,
        worktree_root: &Path,
        program: &str,
        args: &[String],
    ) -> Result<PreparedCommand, String> {
        let guard = PolicyGuard::new(worktree_root, self.permission_mode.clone())?;
        if let Some(ref bound_root) = self.allowed_root {
            if !is_within(guard.allowed_root(), bound_root) {
                return Err(format!(
                    "[outside_allowed_root] El worktree '{}' esta fuera de la raiz autorizada '{}'.",
                    guard.allowed_root(),
                    bound_root
                ));
            }
        }
        let decision = guard.validate_command(program, args);
        if let CommandDecision::Deny { reason, rule } = decision {
            return Err(format!("[{rule}] {reason}"));
        }

        Ok(PreparedCommand {
            program: program.trim().to_owned(),
            args: args.to_vec(),
            current_dir: worktree_root.to_path_buf(),
            normalized_worktree_root: guard.allowed_root().to_owned(),
            isolator: self.name().to_owned(),
            decision,
            env_overrides: BTreeMap::new(),
        })
    }
}

#[cfg(windows)]
#[allow(unused_imports)]
pub use crate::win_job::{IsolatedChild, WinJobHandle, WindowsJobObjectIsolator};

/// Returns the platform-default OS isolator bound to `guard`:
/// - On Windows: `WindowsJobObjectIsolator` (real Win32 Job Objects with `KILL_ON_JOB_CLOSE`).
/// - On non-Windows platforms: `LogicalPolicyIsolator` bound to `guard`.
pub fn default_os_isolator(guard: PolicyGuard) -> Box<dyn OsIsolator> {
    #[cfg(windows)]
    {
        Box::new(crate::win_job::WindowsJobObjectIsolator::new(guard))
    }
    #[cfg(not(windows))]
    {
        Box::new(LogicalPolicyIsolator::from_guard(guard))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_path_handles_windows_prefixes_case_and_lexical_resolution() {
        assert_eq!(normalize_path(r"\\?\D:\Repo\App\").unwrap(), "d:/Repo/App");
        assert_eq!(normalize_path("D:/Repo/./sub/../App/").unwrap(), "d:/Repo/App");
        assert_eq!(normalize_path(r"\\?\UNC\Server\Share\dir\..\file.rs").unwrap(), "//server/share/file.rs");
        assert_eq!(normalize_path("/workspace/app/./src/../Cargo.toml").unwrap(), "/workspace/app/Cargo.toml");
        assert_eq!(normalize_path("~/.config/opencode").unwrap(), "~/.config/opencode");

        // Escaping root via `..` must always fail.
        assert!(normalize_path(r"D:\Repo\..\..\etc").is_err());
        assert!(normalize_path("/workspace/../../etc/passwd").is_err());
        assert!(normalize_path("../outside").is_err());
        assert!(normalize_path("D:relative_without_slash").is_err());
        assert!(normalize_path(r"\\.\PhysicalDrive0").is_err());
        assert!(normalize_path(r"D:\Repo\file.txt:stream").is_err());
    }

    #[test]
    fn project_hash_is_equivalent_across_windows_variants() {
        let h1 = project_hash(r"D:\Repo");
        let h2 = project_hash("d:/repo/");
        let h3 = project_hash(r"\\?\D:\Repo\");
        assert_eq!(h1.len(), 16);
        assert!(h1.bytes().all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert_eq!(h1, h2);
        assert_eq!(h2, h3);

        let a1 = project_hash(r"D:\Repo\App");
        let a2 = project_hash("d:/repo/app/");
        let a3 = project_hash(r"\\?\D:\Repo\App");
        assert_eq!(a1, a2);
        assert_eq!(a2, a3);
        assert_ne!(h1, a1);
    }

    #[test]
    fn is_within_prevents_prefix_false_positives() {
        assert!(!is_within(r"D:\sandboxes\abcdef", r"D:\sandboxes\abc"));
        assert!(!is_within(r"D:\sandboxes\abcdef\main.rs", r"D:\sandboxes\abc"));
        assert!(!is_within("/sandboxes/abcdef", "/sandboxes/abc"));

        assert!(is_within(r"D:\sandboxes\abc", r"D:\sandboxes\abc"));
        assert!(is_within(r"D:\sandboxes\abc\src\lib.rs", r"D:\sandboxes\abc"));
        assert!(is_within("d:/Sandboxes/ABC/src/lib.rs", r"\\?\D:\sandboxes\abc"));
        assert!(!is_within(r"D:\sandboxes\abc\..\abcdef\lib.rs", r"D:\sandboxes\abc"));

        let decision = validate_path_access(r"D:\sandboxes\abcdef\file.txt", r"D:\sandboxes\abc");
        assert!(decision.is_denied());
        assert_eq!(decision.rule(), Some("outside_allowed_root"));
    }

    #[test]
    fn hard_denylist_blocks_traversal_secrets_configs_profiles_and_parent_git() {
        let root = r"D:\sandboxes\wt1";

        // Safe paths inside worktree are allowed (including `.gitignore`).
        assert!(validate_path_access(r"D:\sandboxes\wt1\src\main.rs", root).is_allowed());
        assert!(validate_path_access("src/lib.rs", root).is_allowed());
        assert!(validate_path_access(r"D:\sandboxes\wt1\.gitignore", root).is_allowed());

        // `..` traversal outside allowed_root
        assert!(validate_path_access(r"D:\sandboxes\wt1\..\secret.txt", root).is_denied());
        assert!(validate_path_access("../outside.txt", root).is_denied());
        assert!(validate_path_access(r"D:\sandboxes\wt1\..\..\..\Windows\win.ini", root).is_denied());

        // `.env` and `.env.*` blocked even inside `allowed_root`
        assert_eq!(
            validate_path_access(r"D:\sandboxes\wt1\.env", root).rule(),
            Some("denied_env_file")
        );
        assert_eq!(
            validate_path_access(r"D:\sandboxes\wt1\.env.local", root).rule(),
            Some("denied_env_file")
        );
        assert_eq!(
            validate_path_access(".env.production", root).rule(),
            Some("denied_env_file")
        );

        // `.ssh/id_rsa` (both home and inside worktree)
        assert_eq!(
            validate_path_access("~/.ssh/id_rsa", root).rule(),
            Some("denied_ssh")
        );
        assert_eq!(
            validate_path_access(r"D:\sandboxes\wt1\.ssh\id_rsa", root).rule(),
            Some("denied_ssh")
        );

        // `~/.config/opencode` and `~/.config/herdr-app`
        assert_eq!(
            validate_path_access("~/.config/opencode/opencode.json", root).rule(),
            Some("denied_opencode_config")
        );
        assert_eq!(
            validate_path_access(r"C:\Users\dev\.config\opencode\auth.json", root).rule(),
            Some("denied_opencode_config")
        );
        assert_eq!(
            validate_path_access("~/.config/herdr-app/docs.json", root).rule(),
            Some("denied_herdr_config")
        );
        assert_eq!(
            validate_path_access(r"C:\Users\dev\.config\herdr-app\state.json", root).rule(),
            Some("denied_herdr_config")
        );

        // PowerShell profiles
        assert_eq!(
            validate_path_access(
                r"C:\Users\dev\Documents\WindowsPowerShell\Microsoft.PowerShell_profile.ps1",
                root
            )
            .rule(),
            Some("denied_powershell_profile")
        );
        assert_eq!(
            validate_path_access(
                r"C:\Users\dev\Documents\PowerShell\Microsoft.PowerShell_profile.ps1",
                root
            )
            .rule(),
            Some("denied_powershell_profile")
        );
        assert_eq!(
            validate_path_access(r"D:\sandboxes\wt1\Microsoft.PowerShell_profile.ps1", root).rule(),
            Some("denied_powershell_profile")
        );

        // Common credential files inside worktree
        assert_eq!(
            validate_path_access(r"D:\sandboxes\wt1\credentials.json", root).rule(),
            Some("denied_credentials_file")
        );
        assert_eq!(
            validate_path_access(r"D:\sandboxes\wt1\keys\prod.pem", root).rule(),
            Some("denied_credentials_file")
        );

        // Parent `.git` directory outside worktree control
        let wt_root = r"D:\repo\worktrees\wt1";
        assert_eq!(
            validate_path_access(r"D:\repo\.git\config", wt_root).rule(),
            Some("denied_parent_git")
        );
        assert_eq!(
            validate_path_access(r"D:\repo\worktrees\wt1\..\..\.git\HEAD", wt_root).rule(),
            Some("denied_parent_git")
        );
    }

    #[test]
    fn command_classification_enforces_modes_and_hard_blocks() {
        let args = |xs: &[&str]| xs.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();

        // Safe dev/read-only commands allowed even in Review mode.
        assert!(validate_command("cargo", &args(&["test"]), &PermissionMode::Review).is_allowed());
        assert!(validate_command("git", &args(&["status"]), &PermissionMode::Review).is_allowed());
        assert!(validate_command("rg", &args(&["PolicyGuard", "src"]), &PermissionMode::Review).is_allowed());

        // Shell / mutating commands require approval in Review mode.
        assert!(
            validate_command("git", &args(&["commit", "-m", "msg"]), &PermissionMode::Review)
                .requires_approval()
        );
        assert!(
            validate_command("git", &args(&["commit", "-m", "msg"]), &PermissionMode::Auto)
                .is_allowed()
        );
        assert!(
            validate_command("curl", &args(&["https://example.com"]), &PermissionMode::Auto)
                .requires_approval()
        );
        assert!(
            validate_command("curl", &args(&["https://example.com"]), &PermissionMode::Turbo)
                .is_allowed()
        );

        // Hard blocks hold even in Turbo mode.
        assert!(
            validate_command("powershell", &args(&["-EncodedCommand", "QQ=="]), &PermissionMode::Turbo)
                .is_denied()
        );
        assert!(validate_command("sudo", &args(&["ls"]), &PermissionMode::Turbo).is_denied());
        assert!(validate_command("cmdkey", &args(&["/list"]), &PermissionMode::Turbo).is_denied());
        assert!(validate_command("rm", &args(&["-rf", "/"]), &PermissionMode::Turbo).is_denied());
        assert!(validate_command("cat", &args(&[".env.local"]), &PermissionMode::Turbo).is_denied());
        assert!(
            validate_command("git", &args(&["config", "--global", "user.name", "x"]), &PermissionMode::Turbo)
                .is_denied()
        );
        assert!(validate_command("engram", &args(&["sync"]), &PermissionMode::Turbo).is_denied());
    }

    #[test]
    fn logical_policy_isolator_prepares_safe_command_and_rejects_outside_worktree() {
        let isolator = LogicalPolicyIsolator::new(PermissionMode::Review);
        assert_eq!(isolator.name(), "logical-policy");
        let caps = isolator.check_capabilities();
        assert!(caps.path_policy && caps.command_policy);
        assert!(!caps.process_tree_kill);

        let worktree = Path::new(r"D:\sandboxes\abc");
        let args = |xs: &[&str]| xs.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();

        // Safe command inside worktree succeeds and pins current_dir to worktree.
        let prepared = isolator
            .prepare_command(worktree, "cargo", &args(&["test", "--manifest-path", "Cargo.toml"]))
            .expect("safe command inside worktree should be prepared");
        assert_eq!(prepared.program, "cargo");
        assert_eq!(prepared.current_dir, worktree);
        assert_eq!(prepared.normalized_worktree_root, "d:/sandboxes/abc");
        assert_eq!(prepared.isolator, "logical-policy");
        assert!(prepared.decision.is_allowed());

        // Safe read inside worktree succeeds.
        let ok_read = isolator
            .prepare_command(worktree, "cat", &args(&[r"D:\sandboxes\abc\src\main.rs"]))
            .expect("read inside worktree allowed");
        assert!(ok_read.decision.is_allowed());

        // Access outside worktree (including prefix sibling) is rejected.
        let err_sibling = isolator
            .prepare_command(worktree, "cat", &args(&[r"D:\sandboxes\abcdef\secret.txt"]))
            .unwrap_err();
        assert!(err_sibling.starts_with("[outside_allowed_root]"), "{err_sibling}");

        // Relative traversal escaping worktree is rejected.
        let err_trav = isolator
            .prepare_command(worktree, "cat", &args(&[r"..\other\file.txt"]))
            .unwrap_err();
        assert!(err_trav.starts_with("[outside_allowed_root]"), "{err_trav}");

        // Access to `.env` inside worktree is rejected.
        let err_env = isolator
            .prepare_command(worktree, "cat", &args(&[r"D:\sandboxes\abc\.env.local"]))
            .unwrap_err();
        assert!(err_env.starts_with("[denied_env_file]"), "{err_env}");

        // Access to external OpenCode config is rejected.
        let err_oc = isolator
            .prepare_command(worktree, "cat", &args(&["~/.config/opencode/opencode.json"]))
            .unwrap_err();
        assert!(err_oc.starts_with("[denied_opencode_config]"), "{err_oc}");

        // Non-path tokens with colons (Rust test filters, commit messages) and installed tool paths work.
        let ok_filter = isolator
            .prepare_command(worktree, "cargo", &args(&["test", "policy::tests"]))
            .expect("cargo test filter with :: should be allowed");
        assert!(ok_filter.decision.is_allowed());

        let auto_isolator = LogicalPolicyIsolator::new(PermissionMode::Auto);
        let ok_commit = auto_isolator
            .prepare_command(
                worktree,
                r"C:\Program Files\Git\cmd\git.exe",
                &args(&["commit", "-m", "fix: normalize path"]),
            )
            .expect("installed git binary with colon in commit message should be allowed in auto mode");
        assert!(ok_commit.decision.is_allowed());

        // Relative traversal in program executable path is still rejected.
        let err_prog = isolator
            .prepare_command(worktree, r"..\..\evil.exe", &args(&[]))
            .unwrap_err();
        assert!(err_prog.starts_with("[path_traversal]"), "{err_prog}");

        // Tilde is not accepted as a concrete allowed_root; POSIX root join works cleanly.
        assert!(PolicyGuard::new("~/sandbox", PermissionMode::Review).is_err());
        assert!(validate_path_access("src/main.rs", "/").is_allowed());
    }

    #[test]
    fn validate_existing_path_access_handles_valid_pending_and_outside_paths() {
        let base = std::env::temp_dir().join(format!(
            "arccode-policy-disk-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let worktree = base.join("worktree");
        let subdir = worktree.join("src");
        let outside = base.join("outside");
        std::fs::create_dir_all(&subdir).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let existing_file = subdir.join("lib.rs");
        std::fs::write(&existing_file, "pub fn ok() {}\n").unwrap();
        let outside_file = outside.join("secret.txt");
        std::fs::write(&outside_file, "top-secret\n").unwrap();

        // Existing valid file inside worktree -> Allow
        assert!(validate_existing_path_access(&existing_file, &worktree).is_allowed());
        assert!(validate_existing_path_access(Path::new("src/lib.rs"), &worktree).is_allowed());

        // Not-yet-created file inside valid subdirectory -> Allow
        let pending_file = subdir.join("nested").join("new_mod.rs");
        assert!(validate_existing_path_access(&pending_file, &worktree).is_allowed());

        // Outside worktree -> Deny
        let deny_outside = validate_existing_path_access(&outside_file, &worktree);
        assert!(deny_outside.is_denied());
        assert_eq!(deny_outside.rule(), Some("outside_allowed_root"));

        // default_os_isolator enforces worktree_root within guard.allowed_root()
        let guard = PolicyGuard::new(&worktree, PermissionMode::Review).unwrap();
        assert!(guard.validate_existing_path_access(&existing_file).is_allowed());
        let isolator = default_os_isolator(guard);
        let caps = isolator.check_capabilities();
        assert!(caps.path_policy && caps.command_policy);
        #[cfg(windows)]
        {
            assert_eq!(isolator.name(), "windows-job-object");
            assert!(caps.process_tree_kill && caps.memory_limit);
        }
        #[cfg(not(windows))]
        {
            assert_eq!(isolator.name(), "logical-policy");
            assert!(!caps.process_tree_kill && !caps.memory_limit);
        }

        let err_outside_wt = isolator
            .prepare_command(&outside, "cargo", &["test".to_owned()])
            .unwrap_err();
        assert!(
            err_outside_wt.starts_with("[outside_allowed_root]"),
            "{err_outside_wt}"
        );

        let ok_subdir_wt = isolator
            .prepare_command(&subdir, "cargo", &["test".to_owned()])
            .expect("subdirectory inside guard.allowed_root() should be accepted");
        assert!(ok_subdir_wt.decision.is_allowed());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn validate_existing_path_access_blocks_unix_symlink_escape() {
        let base = std::env::temp_dir().join(format!(
            "arccode-policy-symlink-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let worktree = base.join("worktree");
        let outside = base.join("outside");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let secret = outside.join("secret.txt");
        std::fs::write(&secret, "secret\n").unwrap();
        let link = worktree.join("escape_link");
        std::os::unix::fs::symlink(&outside, &link).unwrap();

        let decision = validate_existing_path_access(&link.join("secret.txt"), &worktree);
        assert!(decision.is_denied());
        assert_eq!(decision.rule(), Some("symlink_or_junction_escape"));

        let pending = validate_existing_path_access(&link.join("future.txt"), &worktree);
        assert!(pending.is_denied());
        assert_eq!(pending.rule(), Some("symlink_or_junction_escape"));

        let _ = std::fs::remove_file(&link);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    #[test]
    fn validate_existing_path_access_blocks_windows_ntfs_junction_escape() {
        use std::os::windows::process::CommandExt;

        let base = std::env::temp_dir().join(format!(
            "arccode-policy-junction-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let worktree = base.join("worktree");
        let outside = base.join("outside");
        std::fs::create_dir_all(&worktree).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let secret = outside.join("secret.txt");
        std::fs::write(&secret, "top-secret-outside\n").unwrap();

        let junction_path = worktree.join("escape_junction");
        let out = std::process::Command::new("cmd.exe")
            .args(["/C", "mklink", "/J"])
            .arg(&junction_path)
            .arg(&outside)
            .creation_flags(0x0800_0000)
            .output()
            .expect("spawn cmd.exe mklink /J");
        assert!(
            out.status.success(),
            "mklink /J failed: stdout={} stderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );

        let via_junction = junction_path.join("secret.txt");
        let decision = validate_existing_path_access(&via_junction, &worktree);
        assert!(decision.is_denied(), "junction escape must be denied: {decision:?}");
        assert_eq!(decision.rule(), Some("symlink_or_junction_escape"));

        let pending_via_junction = junction_path.join("not_yet_created.txt");
        let pending_decision = validate_existing_path_access(&pending_via_junction, &worktree);
        assert!(
            pending_decision.is_denied(),
            "pending file through junction must be denied: {pending_decision:?}"
        );
        assert_eq!(pending_decision.rule(), Some("symlink_or_junction_escape"));

        // Remove the NTFS junction reparse point FIRST before removing temporary directories.
        let _ = std::fs::remove_dir(&junction_path);
        let _ = std::fs::remove_dir_all(&base);
    }
}
