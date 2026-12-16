//! Master keymap profiles, 5-zone dispatch, and zero-collision validator (`ADR-009`).

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::CommandId;
use crate::commands::FocusZone;

/// Target operating system for modifier and reserved-shortcut validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TargetOs {
    Windows,
    MacOs,
    Linux,
}

/// Supported keybinding profile presets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyProfile {
    #[default]
    StandardEditor,
    DirectFunctionKeys,
    Custom,
}

/// Logical key modifiers (`mod_key` maps to `Ctrl` on Win/Linux and `Cmd` on macOS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub struct KeyModifiers {
    pub mod_key: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

/// Normalized key codes independent of GUI framework.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KeyCode {
    Char(char),
    F(u8),
    Enter,
    Escape,
    Backspace,
    Tab,
    Up,
    Down,
    Left,
    Right,
    Space,
    BracketLeft,
    BracketRight,
    Period,
    Comma,
    Digit(u8),
}

/// Key chord combining modifiers and a normalized key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct KeyChord {
    pub modifiers: KeyModifiers,
    pub key: KeyCode,
}

impl KeyChord {
    /// Returns whether the physical `Ctrl` modifier is active on `os`.
    pub fn effective_ctrl(&self, os: TargetOs) -> bool {
        match os {
            TargetOs::Windows | TargetOs::Linux => self.modifiers.ctrl || self.modifiers.mod_key,
            TargetOs::MacOs => self.modifiers.ctrl,
        }
    }

    /// Returns whether `Cmd`/`Super` (`mod_key` on macOS) is active on `os`.
    pub fn effective_cmd(&self, os: TargetOs) -> bool {
        match os {
            TargetOs::MacOs => self.modifiers.mod_key,
            TargetOs::Windows | TargetOs::Linux => false,
        }
    }
}

/// Binding of a [`KeyChord`] inside a [`FocusZone`] to a [`CommandId`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyBinding {
    pub command_id: CommandId,
    pub zone: FocusZone,
    pub chord: KeyChord,
    /// When `true`, this chord is permitted on the `EmbeddedTerminal` pass-through allowlist.
    #[serde(default)]
    pub allow_in_pty: bool,
}

/// Conflict detected by [`validate_keymap`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeymapConflict {
    pub zone: FocusZone,
    pub chord: KeyChord,
    pub reason: String,
}

const fn mod_chord(key: KeyCode) -> KeyChord {
    KeyChord {
        modifiers: KeyModifiers {
            mod_key: true,
            ctrl: false,
            alt: false,
            shift: false,
        },
        key,
    }
}

const fn mod_shift_chord(key: KeyCode) -> KeyChord {
    KeyChord {
        modifiers: KeyModifiers {
            mod_key: true,
            ctrl: false,
            alt: false,
            shift: true,
        },
        key,
    }
}

const fn plain_chord(key: KeyCode) -> KeyChord {
    KeyChord {
        modifiers: KeyModifiers {
            mod_key: false,
            ctrl: false,
            alt: false,
            shift: false,
        },
        key,
    }
}

fn bind(zone: FocusZone, chord: KeyChord, cmd: &str, allow_in_pty: bool) -> KeyBinding {
    KeyBinding {
        command_id: CommandId::new(cmd),
        zone,
        chord,
        allow_in_pty,
    }
}

/// Builds the default zero-collision Master Keymap for `(profile, os)`.
pub fn default_bindings(profile: KeyProfile, os: TargetOs) -> Vec<KeyBinding> {
    let mut out = vec![
        // Global shortcuts (Master Table §4.2)
        bind(
            FocusZone::Global,
            plain_chord(KeyCode::F(1)),
            "help.shortcuts",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_shift_chord(KeyCode::Char('h')),
            "help.shortcuts",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_shift_chord(KeyCode::Char('p')),
            "command.palette",
            true,
        ),
        bind(
            FocusZone::Global,
            mod_chord(KeyCode::Char('k')),
            "model.picker",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_shift_chord(KeyCode::Char('k')),
            "skills.open",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_shift_chord(KeyCode::Char('m')),
            "voice.toggle",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_shift_chord(KeyCode::Space),
            "voice.ptt",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_shift_chord(KeyCode::Char('a')),
            "view.toggle_multiagent",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_shift_chord(KeyCode::Char('j')),
            "approvals.focus",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_shift_chord(KeyCode::Char('d')),
            "diffs.toggle",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_shift_chord(KeyCode::Char('l')),
            "ui.toggle_density_mode",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_chord(KeyCode::Char('b')),
            "sidebar.toggle",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_shift_chord(KeyCode::Char('b')),
            "mode.toggle_build_plan",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_chord(KeyCode::Char('p')),
            "project.switcher",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_chord(KeyCode::Char('n')),
            "thread.new",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_chord(KeyCode::Char('w')),
            "thread.close",
            false,
        ),
        bind(
            FocusZone::Global,
            KeyChord {
                modifiers: KeyModifiers {
                    mod_key: false,
                    ctrl: true,
                    alt: false,
                    shift: false,
                },
                key: KeyCode::Tab,
            },
            "thread.next",
            false,
        ),
        bind(
            FocusZone::Global,
            KeyChord {
                modifiers: KeyModifiers {
                    mod_key: false,
                    ctrl: true,
                    alt: false,
                    shift: true,
                },
                key: KeyCode::Tab,
            },
            "thread.prev",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_chord(KeyCode::Char('l')),
            "chat.focus",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_chord(KeyCode::Char('f')),
            "search.history",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_chord(KeyCode::Char('j')),
            "terminal.toggle",
            os == TargetOs::MacOs,
        ),
        bind(
            FocusZone::Global,
            mod_shift_chord(KeyCode::BracketRight),
            "pane.next",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_shift_chord(KeyCode::BracketLeft),
            "pane.prev",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_chord(KeyCode::Char('e')),
            "layout.leader",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_shift_chord(KeyCode::Char('t')),
            "agent.toggle_mode",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_shift_chord(KeyCode::Period),
            "agent.pause_resume",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_chord(KeyCode::Period),
            "agent.stop_current",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_shift_chord(KeyCode::Backspace),
            "agent.emergency_stop",
            true,
        ),
        bind(
            FocusZone::Global,
            mod_shift_chord(KeyCode::Char('s')),
            "checkpoint.create",
            false,
        ),
        bind(
            FocusZone::Global,
            mod_chord(KeyCode::Comma),
            "settings.open",
            false,
        ),
        // Zone-isolated shortcuts
        bind(
            FocusZone::ChatInput,
            plain_chord(KeyCode::Enter),
            "chat.send",
            false,
        ),
        bind(
            FocusZone::EmbeddedTerminal,
            KeyChord {
                modifiers: KeyModifiers {
                    mod_key: false,
                    ctrl: false,
                    alt: false,
                    shift: true,
                },
                key: KeyCode::Escape,
            },
            "terminal.exit_focus",
            true,
        ),
        bind(
            FocusZone::ApprovalQueue,
            plain_chord(KeyCode::Char('a')),
            "approval.approve",
            false,
        ),
        bind(
            FocusZone::ApprovalQueue,
            plain_chord(KeyCode::Enter),
            "approval.approve",
            false,
        ),
        bind(
            FocusZone::ApprovalQueue,
            plain_chord(KeyCode::Char('r')),
            "approval.reject",
            false,
        ),
        bind(
            FocusZone::ApprovalQueue,
            plain_chord(KeyCode::Escape),
            "approval.exit",
            false,
        ),
    ];

    for digit in 1..=9 {
        out.push(bind(
            FocusZone::Global,
            mod_chord(KeyCode::Digit(digit)),
            &format!("project.select_{digit}"),
            false,
        ));
    }

    match os {
        TargetOs::Windows | TargetOs::Linux => {
            out.push(bind(
                FocusZone::Global,
                plain_chord(KeyCode::F(11)),
                "window.fullscreen",
                false,
            ));
        }
        TargetOs::MacOs => {
            out.push(bind(
                FocusZone::Global,
                KeyChord {
                    modifiers: KeyModifiers {
                        mod_key: true,
                        ctrl: true,
                        alt: false,
                        shift: false,
                    },
                    key: KeyCode::Char('f'),
                },
                "window.fullscreen",
                false,
            ));
        }
    }

    if profile == KeyProfile::DirectFunctionKeys {
        out.extend([
            bind(
                FocusZone::Global,
                plain_chord(KeyCode::F(2)),
                "command.palette",
                false,
            ),
            bind(
                FocusZone::Global,
                plain_chord(KeyCode::F(3)),
                "model.picker",
                false,
            ),
            bind(
                FocusZone::Global,
                plain_chord(KeyCode::F(4)),
                "skills.open",
                false,
            ),
            bind(
                FocusZone::Global,
                plain_chord(KeyCode::F(5)),
                "voice.toggle",
                false,
            ),
            bind(
                FocusZone::Global,
                plain_chord(KeyCode::F(6)),
                "voice.ptt",
                false,
            ),
            bind(
                FocusZone::Global,
                plain_chord(KeyCode::F(7)),
                "view.toggle_multiagent",
                false,
            ),
            bind(
                FocusZone::Global,
                plain_chord(KeyCode::F(8)),
                "approvals.focus",
                false,
            ),
            bind(
                FocusZone::Global,
                plain_chord(KeyCode::F(9)),
                "diffs.toggle",
                false,
            ),
            // F10 remains unassigned by default (classic menu key on Win/Linux).
            bind(
                FocusZone::Global,
                plain_chord(KeyCode::F(12)),
                "ui.toggle_density_mode",
                false,
            ),
        ]);
    }

    out
}

/// Validates a keymap against OS/IME/AltGr reserved chords and zone collisions.
pub fn validate_keymap(bindings: &[KeyBinding], os: TargetOs) -> Vec<KeymapConflict> {
    let mut conflicts = Vec::new();
    let mut seen: HashMap<(FocusZone, KeyChord), CommandId> = HashMap::new();
    let mut seen_pty: HashMap<KeyChord, CommandId> = HashMap::new();

    for binding in bindings {
        let c = binding.chord;
        let ctrl = c.effective_ctrl(os);
        let cmd = c.effective_cmd(os);
        let alt = c.modifiers.alt;
        let shift = c.modifiers.shift;

        // Global OS / IME / AltGr prohibitions
        if ctrl && !alt && !shift && c.key == KeyCode::Space {
            conflicts.push(KeymapConflict {
                zone: binding.zone,
                chord: c,
                reason: String::from(
                    "Ctrl+Space is forbidden (macOS Input Source / Linux IME / PTY NUL)",
                ),
            });
        }
        if !ctrl && alt && shift && c.key == KeyCode::Space {
            conflicts.push(KeymapConflict {
                zone: binding.zone,
                chord: c,
                reason: String::from("Alt+Shift+Space is forbidden (Windows language switch)"),
            });
        }
        if matches!(os, TargetOs::Windows | TargetOs::Linux)
            && ctrl
            && alt
            && matches!(c.key, KeyCode::Char(_) | KeyCode::Period | KeyCode::Comma)
        {
            conflicts.push(KeymapConflict {
                zone: binding.zone,
                chord: c,
                reason: String::from("Ctrl+Alt+<char> collides with AltGr on ES/LATAM keyboards"),
            });
        }
        if os == TargetOs::Linux
            && ctrl
            && shift
            && matches!(c.key, KeyCode::Char('u') | KeyCode::Char('e'))
        {
            conflicts.push(KeymapConflict {
                zone: binding.zone,
                chord: c,
                reason: String::from("Ctrl+Shift+U/E is intercepted by IBus on Linux"),
            });
        }
        if alt && c.key == KeyCode::F(4) {
            conflicts.push(KeymapConflict {
                zone: binding.zone,
                chord: c,
                reason: String::from("Alt+F4 is reserved by the OS"),
            });
        }
        if ctrl && shift && c.key == KeyCode::Escape {
            conflicts.push(KeymapConflict {
                zone: binding.zone,
                chord: c,
                reason: String::from("Ctrl+Shift+Esc is reserved by Windows Task Manager"),
            });
        }
        if os == TargetOs::MacOs
            && cmd
            && !ctrl
            && !alt
            && !shift
            && matches!(
                c.key,
                KeyCode::Char('q')
                    | KeyCode::Char('h')
                    | KeyCode::Char('m')
                    | KeyCode::Space
                    | KeyCode::Tab
            )
        {
            conflicts.push(KeymapConflict {
                zone: binding.zone,
                chord: c,
                reason: String::from("Cmd+Q/H/M/Space/Tab is reserved by macOS"),
            });
        }

        if let Some(prev_cmd) = seen.insert((binding.zone, c), binding.command_id.clone()) {
            conflicts.push(KeymapConflict {
                zone: binding.zone,
                chord: c,
                reason: format!(
                    "Duplicate chord in {:?}: {} vs {}",
                    binding.zone, prev_cmd.0, binding.command_id.0
                ),
            });
        }

        if binding.allow_in_pty
            && let Some(prev_cmd) = seen_pty.insert(c, binding.command_id.clone())
        {
            conflicts.push(KeymapConflict {
                zone: binding.zone,
                chord: c,
                reason: format!(
                    "Duplicate PTY allowlist chord: {} vs {}",
                    prev_cmd.0, binding.command_id.0
                ),
            });
        }
    }

    conflicts
}

/// Resolves a pressed chord respecting 5-zone focus precedence and PTY pass-through.
pub fn resolve_key_event(
    bindings: &[KeyBinding],
    active_zone: FocusZone,
    chord: &KeyChord,
    text_input_focused: bool,
) -> Option<CommandId> {
    if active_zone == FocusZone::EmbeddedTerminal {
        return bindings
            .iter()
            .find(|b| b.allow_in_pty && &b.chord == chord)
            .map(|b| b.command_id.clone());
    }

    // Prevent bare single-character shortcuts while typing in any text filter/input box.
    let is_unmodified_text_key = !chord.modifiers.mod_key
        && !chord.modifiers.ctrl
        && !chord.modifiers.alt
        && matches!(
            chord.key,
            KeyCode::Char(_)
                | KeyCode::Space
                | KeyCode::Period
                | KeyCode::Comma
                | KeyCode::Digit(_)
        );
    if text_input_focused && is_unmodified_text_key {
        return None;
    }

    if let Some(exact) = bindings
        .iter()
        .find(|b| b.zone == active_zone && &b.chord == chord)
    {
        return Some(exact.command_id.clone());
    }

    if active_zone != FocusZone::ApprovalQueue && active_zone != FocusZone::Global {
        return bindings
            .iter()
            .find(|b| b.zone == FocusZone::Global && &b.chord == chord)
            .map(|b| b.command_id.clone());
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keymap_no_collisions() {
        for os in [TargetOs::Windows, TargetOs::MacOs, TargetOs::Linux] {
            for profile in [
                KeyProfile::StandardEditor,
                KeyProfile::DirectFunctionKeys,
                KeyProfile::Custom,
            ] {
                let bindings = default_bindings(profile, os);
                let conflicts = validate_keymap(&bindings, os);
                assert!(
                    conflicts.is_empty(),
                    "Expected zero collisions for {profile:?} on {os:?}, got: {conflicts:?}"
                );
            }
        }
    }

    #[test]
    fn zone_precedence_and_pty_passthrough_work_cleanly() {
        let bindings = default_bindings(KeyProfile::StandardEditor, TargetOs::Windows);

        // Mod+Shift+B resolves to Build/Plan toggle from ChatInput and Global.
        let build_plan_chord = mod_shift_chord(KeyCode::Char('b'));
        assert_eq!(
            resolve_key_event(&bindings, FocusZone::ChatInput, &build_plan_chord, true),
            Some(CommandId::new("mode.toggle_build_plan"))
        );

        // Single-letter 'a' is blocked while typing in an input, but fires in ApprovalQueue.
        let bare_a = plain_chord(KeyCode::Char('a'));
        assert_eq!(
            resolve_key_event(&bindings, FocusZone::ApprovalQueue, &bare_a, true),
            None
        );
        assert_eq!(
            resolve_key_event(&bindings, FocusZone::ApprovalQueue, &bare_a, false),
            Some(CommandId::new("approval.approve"))
        );

        // EmbeddedTerminal passes Mod+B through to CLI, but intercepts Shift+Esc and Emergency Stop.
        assert_eq!(
            resolve_key_event(
                &bindings,
                FocusZone::EmbeddedTerminal,
                &mod_chord(KeyCode::Char('b')),
                false
            ),
            None
        );
        assert_eq!(
            resolve_key_event(
                &bindings,
                FocusZone::EmbeddedTerminal,
                &mod_shift_chord(KeyCode::Backspace),
                false
            ),
            Some(CommandId::new("agent.emergency_stop"))
        );
    }
}
