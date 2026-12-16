//! Main `iced 0.14.0` application loop wired to `arccode-runtime` over `mpsc`.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arccode_core::commands::{FocusZone, WorkMode};
use arccode_core::guard::ContextMeter;
use arccode_core::keymap::{
    KeyCode, KeyModifiers, KeyProfile, TargetOs, default_bindings, resolve_key_event,
};
use arccode_core::ui_utils::{ApprovalGuard, ListNav, TabState};
use arccode_core::{CommandId, CommandInvocation, UiEvent};
use arccode_runtime::create_channel_pair;
use arccode_runtime::engine::RuntimeEngine;
use iced::futures::SinkExt;
use iced::futures::stream::Stream;
use iced::keyboard::key::Named;
use iced::widget::text_editor;
use iced::{Element, Event, Subscription, Task, keyboard, window};
use tokio::sync::mpsc;

use crate::i18n::Language;
use crate::themes::ThemeChoice;
use crate::views::clean_chat;
use crate::widgets::approval_modal::PendingApproval;

/// Single chat message bubble in the Clean View.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatEntry {
    pub author: String,
    pub body: String,
    pub is_user: bool,
}

/// Heavy per-tab UI state instantiated lazily only when a tab is activated.
#[derive(Debug)]
pub struct BuiltTabData {
    pub editor: text_editor::Content,
    pub messages: Vec<ChatEntry>,
    pub streaming_text: String,
    pub streaming_reasoning: String,
    pub ansi_lines: Vec<String>,
    pub context_meter: Option<ContextMeter>,
    pub last_model_footer: Option<String>,
    pub failover_banner: Option<String>,
}

impl Default for BuiltTabData {
    fn default() -> Self {
        Self {
            editor: text_editor::Content::new(),
            messages: Vec::new(),
            streaming_text: String::new(),
            streaming_reasoning: String::new(),
            ansi_lines: Vec::new(),
            context_meter: None,
            last_model_footer: None,
            failover_banner: None,
        }
    }
}

/// Saved project/thread tab keeping inactive tabs as [`TabState::Unbuilt`].
#[derive(Debug)]
pub struct SavedTab {
    pub id: String,
    pub title: String,
    pub work_mode: WorkMode,
    pub state: TabState<BuiltTabData>,
}

/// Application messages connecting `iced`, keyboard shortcuts, and `RuntimeEngine`.
#[derive(Debug, Clone)]
pub enum Message {
    RuntimeConnected(mpsc::Sender<CommandInvocation>),
    RuntimeEvent(UiEvent),
    EditorAction(text_editor::Action),
    SelectCombo(String),
    SelectTab(usize),
    NewTab,
    SendPrompt,
    EmergencyStop,
    ToggleBuildPlan,
    ToggleSettings,
    TogglePalette,
    ToggleHelp,
    ToggleLanguage,
    CycleTheme,
    SettingsApiKeyChanged(String),
    SaveProviderKey,
    ExecutePaletteCommand(String),
    DecideApproval { request_id: String, approved: bool },
    VoiceStubClicked,
    AutosaveTick,
    WindowFocused(bool),
    KeyboardShortcut(CommandId),
    CloseRequested,
    NoOp,
}

/// Root application state for `arccode`.
pub struct ArcCodeApp {
    pub lang: Language,
    pub theme_choice: ThemeChoice,
    pub tabs: Vec<SavedTab>,
    pub active_tab_idx: usize,
    pub combo_options: Vec<String>,
    pub selected_combo: String,
    pub is_streaming: bool,
    pub show_settings: bool,
    pub show_palette: bool,
    pub show_help: bool,
    pub palette_nav: ListNav,
    pub settings_api_key: String,
    pub notice_banner: Option<String>,
    pub pending_approval: Option<PendingApproval>,
    pub approval_guard: ApprovalGuard,
    pub window_focused: bool,
    pub draft_dirty: bool,
    pub runtime_tx: Option<mpsc::Sender<CommandInvocation>>,
}

impl Default for ArcCodeApp {
    fn default() -> Self {
        Self::new_with_saved_tabs(1)
    }
}

impl ArcCodeApp {
    /// Initializes `ArcCodeApp` with `tab_count` saved tabs where only tab `0` is built
    /// and tabs `1..tab_count` stay in [`TabState::Unbuilt`] for `< 40 MB` idle RAM.
    pub fn new_with_saved_tabs(tab_count: usize) -> Self {
        let count = tab_count.max(1);
        let mut tabs = Vec::with_capacity(count);
        for i in 0..count {
            let state = if i == 0 {
                TabState::Built(BuiltTabData::default())
            } else {
                TabState::Unbuilt
            };
            tabs.push(SavedTab {
                id: format!("thread-{}", i + 1),
                title: format!("Hilo {}", i + 1),
                work_mode: WorkMode::Build,
                state,
            });
        }

        Self {
            lang: Language::Es,
            theme_choice: ThemeChoice::DarkZeroChrome,
            tabs,
            active_tab_idx: 0,
            combo_options: vec![
                String::from("tier1-free"),
                String::from("ai_studio/gemini-2.5-flash"),
                String::from("cerebras/qwen-3-32b"),
                String::from("openrouter/free"),
                String::from("ollama/qwen2.5-coder:7b"),
            ],
            selected_combo: String::from("tier1-free"),
            is_streaming: false,
            show_settings: false,
            show_palette: false,
            show_help: false,
            palette_nav: ListNav::default(),
            settings_api_key: String::new(),
            notice_banner: None,
            pending_approval: None,
            approval_guard: ApprovalGuard::default(),
            window_focused: true,
            draft_dirty: false,
            runtime_tx: None,
        }
    }

    pub fn boot() -> (Self, Task<Message>) {
        (Self::default(), Task::none())
    }

    pub fn title(&self) -> String {
        let tab = self.active_tab();
        let mode = if tab.work_mode.allows_write_tools() {
            "Build"
        } else {
            "Plan"
        };
        format!("ARCcode · {} [{mode}]", tab.title)
    }

    pub fn theme(&self) -> iced::Theme {
        self.theme_choice.to_iced_theme()
    }

    pub fn active_tab(&self) -> &SavedTab {
        &self.tabs[self.active_tab_idx]
    }

    pub fn active_tab_mut(&mut self) -> &mut SavedTab {
        &mut self.tabs[self.active_tab_idx]
    }

    pub fn count_unbuilt_tabs(&self) -> usize {
        self.tabs.iter().filter(|t| !t.state.is_built()).count()
    }

    pub fn dispatch_command(&self, id: &str, args: serde_json::Value) {
        if let Some(tx) = &self.runtime_tx {
            let _ = tx.try_send(CommandInvocation {
                id: CommandId::new(id),
                args,
            });
        }
    }

    /// Processes a UI message; returns `Task<Message>` cleanly without panicking.
    pub fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::RuntimeConnected(tx) => {
                self.runtime_tx = Some(tx);
            }
            Message::RuntimeEvent(ev) => self.handle_runtime_event(ev),
            Message::EditorAction(action) => {
                if matches!(action, text_editor::Action::Edit(_)) {
                    self.draft_dirty = true;
                }
                if let TabState::Built(built) = &mut self.active_tab_mut().state {
                    built.editor.perform(action);
                }
            }
            Message::SelectCombo(combo) => {
                self.selected_combo = combo;
            }
            Message::SelectTab(idx) => {
                if idx < self.tabs.len() {
                    self.active_tab_idx = idx;
                    self.tabs[idx].state.get_or_init(BuiltTabData::default);
                }
            }
            Message::NewTab => {
                let next_num = self.tabs.len() + 1;
                self.tabs.push(SavedTab {
                    id: format!("thread-{next_num}"),
                    title: format!("Hilo {next_num}"),
                    work_mode: WorkMode::Build,
                    state: TabState::Built(BuiltTabData::default()),
                });
                self.active_tab_idx = self.tabs.len() - 1;
            }
            Message::SendPrompt => self.send_active_prompt(),
            Message::EmergencyStop => {
                self.is_streaming = false;
                self.pending_approval = None;
                self.dispatch_command("agent.emergency_stop", serde_json::json!({}));
                self.notice_banner = Some(String::from(
                    "Parada de Emergencia ejecutada (borrador conservado).",
                ));
            }
            Message::ToggleBuildPlan => {
                let thread_id = self.active_tab().id.clone();
                let next_mode = self.active_tab().work_mode.toggle();
                self.active_tab_mut().work_mode = next_mode;
                self.dispatch_command(
                    "mode.toggle_build_plan",
                    serde_json::json!({ "thread_id": thread_id }),
                );
            }
            Message::ToggleSettings => {
                self.show_settings = !self.show_settings;
                if self.show_settings {
                    self.show_palette = false;
                    self.show_help = false;
                }
            }
            Message::TogglePalette => {
                self.show_palette = !self.show_palette;
                if self.show_palette {
                    self.show_settings = false;
                    self.show_help = false;
                }
            }
            Message::ToggleHelp => {
                self.show_help = !self.show_help;
                if self.show_help {
                    self.show_settings = false;
                    self.show_palette = false;
                }
            }
            Message::ToggleLanguage => {
                self.lang = self.lang.toggle();
            }
            Message::CycleTheme => {
                self.theme_choice = self.theme_choice.next();
            }
            Message::SettingsApiKeyChanged(val) => {
                self.settings_api_key = val;
            }
            Message::SaveProviderKey => {
                let key_val = self.settings_api_key.trim().to_string();
                if !key_val.is_empty() {
                    let provider_key = if key_val.starts_with("sk-or-") {
                        "provider.openrouter"
                    } else if key_val.starts_with("csk-") {
                        "provider.cerebras"
                    } else {
                        "provider.ai_studio"
                    };
                    self.dispatch_command(
                        "secret.set",
                        serde_json::json!({ "key": provider_key, "value": key_val }),
                    );
                    self.settings_api_key.clear();
                    self.notice_banner = Some(format!(
                        "Clave enviada al llavero nativo del SO ({provider_key})."
                    ));
                }
            }
            Message::ExecutePaletteCommand(cmd_id) => {
                self.show_palette = false;
                return self.apply_command_id(&CommandId::new(cmd_id), unix_now_ms());
            }
            Message::DecideApproval {
                request_id,
                approved,
            } => {
                return self.try_decide_approval(&request_id, approved, unix_now_ms());
            }
            Message::VoiceStubClicked => {
                self.notice_banner = Some(String::from(
                    "Voz offline (whisper-cli) se habilita en Fase 3; micrófono apagado (0 MB).",
                ));
            }
            Message::AutosaveTick => {
                if self.draft_dirty {
                    let thread_id = self.active_tab().id.clone();
                    let content = match &self.active_tab().state {
                        TabState::Built(b) => b.editor.text(),
                        TabState::Unbuilt => String::new(),
                    };
                    self.dispatch_command(
                        "draft.save",
                        serde_json::json!({
                            "thread_id": thread_id,
                            "content": content,
                            "now_ms": unix_now_ms()
                        }),
                    );
                    self.draft_dirty = false;
                }
            }
            Message::WindowFocused(focused) => {
                self.window_focused = focused;
            }
            Message::KeyboardShortcut(cmd_id) => {
                return self.apply_command_id(&cmd_id, unix_now_ms());
            }
            Message::CloseRequested => {
                self.dispatch_command("agent.emergency_stop", serde_json::json!({}));
                return iced::exit();
            }
            Message::NoOp => {}
        }
        Task::none()
    }

    pub fn try_decide_approval(
        &mut self,
        request_id: &str,
        approved: bool,
        now_ms: u64,
    ) -> Task<Message> {
        if !self.approval_guard.can_decide(now_ms) {
            self.notice_banner = Some(String::from(
                "Guarda anti-error de 250 ms activa: espera un instante antes de confirmar.",
            ));
            return Task::none();
        }
        self.pending_approval = None;
        self.dispatch_command(
            "approval.decide",
            serde_json::json!({
                "request_id": request_id,
                "approved": approved,
                "now_ms": now_ms
            }),
        );
        Task::none()
    }

    pub fn apply_command_id(&mut self, cmd_id: &CommandId, now_ms: u64) -> Task<Message> {
        match cmd_id.0.as_str() {
            "mode.toggle_build_plan" => self.update(Message::ToggleBuildPlan),
            "command.palette" => self.update(Message::TogglePalette),
            "help.shortcuts" => self.update(Message::ToggleHelp),
            "settings.open" => self.update(Message::ToggleSettings),
            "thread.new" => self.update(Message::NewTab),
            "agent.emergency_stop" => self.update(Message::EmergencyStop),
            "chat.send" => self.update(Message::SendPrompt),
            "approval.approve" => {
                if let Some(p) = self.pending_approval.clone() {
                    return self.try_decide_approval(&p.request_id, true, now_ms);
                }
                Task::none()
            }
            "approval.reject" => {
                if let Some(p) = self.pending_approval.clone() {
                    return self.try_decide_approval(&p.request_id, false, now_ms);
                }
                Task::none()
            }
            "approval.exit" => {
                self.show_palette = false;
                self.show_help = false;
                self.show_settings = false;
                Task::none()
            }
            _ => Task::none(),
        }
    }

    fn send_active_prompt(&mut self) {
        let thread_id = self.active_tab().id.clone();
        let combo = self.selected_combo.clone();
        let prompt = match &mut self.active_tab_mut().state {
            TabState::Built(built) => {
                let text = built.editor.text().trim().to_string();
                if text.is_empty() {
                    return;
                }
                built.messages.push(ChatEntry {
                    author: String::from("Tú"),
                    body: text.clone(),
                    is_user: true,
                });
                built.editor = text_editor::Content::new();
                built.streaming_text.clear();
                built.streaming_reasoning.clear();
                built.failover_banner = None;
                text
            }
            TabState::Unbuilt => return,
        };

        self.draft_dirty = false;
        self.is_streaming = true;
        self.dispatch_command(
            "chat.send",
            serde_json::json!({
                "thread_id": thread_id,
                "prompt": prompt,
                "combo_id": combo
            }),
        );
    }

    fn handle_runtime_event(&mut self, ev: UiEvent) {
        match ev {
            UiEvent::Ready { app_version } => {
                self.notice_banner = Some(format!("ARCcode {app_version} listo (offline-first)."));
            }
            UiEvent::Notice { message } => {
                self.notice_banner = Some(message);
            }
            UiEvent::WorkModeChanged { thread_id, mode } => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == thread_id) {
                    tab.work_mode = mode;
                }
            }
            UiEvent::StreamDelta {
                thread_id,
                text_delta,
                reasoning_delta,
            } => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == thread_id)
                    && let TabState::Built(built) = &mut tab.state
                {
                    built.streaming_text.push_str(&text_delta);
                    built.streaming_reasoning.push_str(&reasoning_delta);
                }
            }
            UiEvent::TurnCompleted {
                thread_id,
                provider_id,
                model_id,
                final_text,
            } => {
                self.is_streaming = false;
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == thread_id)
                    && let TabState::Built(built) = &mut tab.state
                {
                    built.streaming_text.clear();
                    built.streaming_reasoning.clear();
                    built.messages.push(ChatEntry {
                        author: format!("{provider_id}/{model_id}"),
                        body: final_text,
                        is_user: false,
                    });
                    built.last_model_footer = Some(format!("{provider_id} · {model_id}"));
                }
            }
            UiEvent::FailoverNotice {
                thread_id,
                from_candidate,
                to_candidate,
                reason,
            } => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == thread_id)
                    && let TabState::Built(built) = &mut tab.state
                {
                    built.failover_banner =
                        Some(format!("{from_candidate} -> {to_candidate} ({reason})"));
                }
            }
            UiEvent::ApprovalRequested {
                request_id,
                command_preview,
                is_write_action,
                ..
            } => {
                let now = unix_now_ms();
                self.approval_guard.on_item_changed(now);
                self.pending_approval = Some(PendingApproval {
                    request_id,
                    command_preview,
                    is_write_action,
                    shown_at_ms: now,
                });
            }
            UiEvent::ApprovalResolved { .. } => {
                self.pending_approval = None;
            }
            UiEvent::AnsiOutputLine {
                thread_id, line, ..
            } => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == thread_id)
                    && let TabState::Built(built) = &mut tab.state
                {
                    built.ansi_lines.push(line);
                }
            }
            UiEvent::ContextMeterUpdated { thread_id, meter } => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == thread_id)
                    && let TabState::Built(built) = &mut tab.state
                {
                    built.context_meter = Some(meter);
                }
            }
            UiEvent::EmergencyStopped {
                cancelled_approvals,
            } => {
                self.is_streaming = false;
                self.pending_approval = None;
                self.notice_banner = Some(format!(
                    "Parada de Emergencia completa ({cancelled_approvals} aprobaciones canceladas)."
                ));
            }
            UiEvent::ErrorOccurred { message, .. } => {
                self.is_streaming = false;
                self.notice_banner = Some(message);
            }
        }
    }

    pub fn view(&self) -> Element<'_, Message> {
        let pack = self.theme_choice.theme_pack();
        clean_chat::view(self, &pack)
    }

    pub fn subscription(&self) -> Subscription<Message> {
        let runtime_sub = Subscription::run(runtime_bridge_stream);
        let event_sub = iced::event::listen_with(handle_raw_event);
        let autosave_sub = if self.window_focused && self.draft_dirty {
            iced::time::every(Duration::from_secs(2)).map(|_| Message::AutosaveTick)
        } else {
            Subscription::none()
        };

        Subscription::batch([runtime_sub, event_sub, autosave_sub])
    }
}

fn runtime_bridge_stream() -> impl Stream<Item = Message> {
    iced::stream::channel(
        64,
        |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            let mut channels = create_channel_pair(64);
            let _ = output
                .send(Message::RuntimeConnected(channels.command_tx))
                .await;

            let engine_res = RuntimeEngine::initialize_default();
            match engine_res {
                Ok(mut engine) => {
                    let _ = output
                        .send(Message::RuntimeEvent(UiEvent::Ready {
                            app_version: String::from("0.1.0-mvp"),
                        }))
                        .await;

                    loop {
                        tokio::select! {
                            maybe_cmd = channels.command_rx.recv() => {
                                let Some(cmd) = maybe_cmd else {
                                    break;
                                };
                                engine.handle_command(cmd, &channels.event_tx).await;
                            }
                            maybe_ev = channels.event_rx.recv() => {
                                if let Some(ev) = maybe_ev {
                                    let _ = output.send(Message::RuntimeEvent(ev)).await;
                                }
                            }
                        }
                    }
                }
                Err(err) => {
                    let _ = output
                        .send(Message::RuntimeEvent(UiEvent::ErrorOccurred {
                            thread_id: None,
                            message: format!("Runtime init failed: {err}"),
                        }))
                        .await;
                }
            }
        },
    )
}

fn handle_raw_event(
    event: Event,
    status: iced::event::Status,
    _window_id: window::Id,
) -> Option<Message> {
    match event {
        Event::Window(window::Event::Focused) => Some(Message::WindowFocused(true)),
        Event::Window(window::Event::Unfocused) => Some(Message::WindowFocused(false)),
        Event::Window(window::Event::CloseRequested) => Some(Message::CloseRequested),
        Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            modifiers,
            repeat,
            ..
        }) => {
            if repeat {
                return None;
            }
            let chord = to_core_chord(&key, modifiers)?;
            let os = if cfg!(target_os = "macos") {
                TargetOs::MacOs
            } else if cfg!(target_os = "linux") {
                TargetOs::Linux
            } else {
                TargetOs::Windows
            };
            let bindings = default_bindings(KeyProfile::StandardEditor, os);
            let text_focused = status == iced::event::Status::Captured;
            // Allow Mod/Ctrl/Function global shortcuts even while text editor has focus.
            let zone = if text_focused {
                FocusZone::ChatInput
            } else {
                FocusZone::Global
            };
            // Don't double-fire plain Enter inside text_editor unless Shift isn't pressed.
            if chord.key == arccode_core::keymap::KeyCode::Enter
                && !chord.modifiers.shift
                && !chord.modifiers.mod_key
                && zone == FocusZone::ChatInput
            {
                return None;
            }
            resolve_key_event(&bindings, zone, &chord, text_focused).map(Message::KeyboardShortcut)
        }
        _ => None,
    }
}

fn to_core_chord(
    key: &keyboard::Key,
    modifiers: keyboard::Modifiers,
) -> Option<arccode_core::keymap::KeyChord> {
    let mapped_key = match key.as_ref() {
        keyboard::Key::Named(Named::F1) => KeyCode::F(1),
        keyboard::Key::Named(Named::F11) => KeyCode::F(11),
        keyboard::Key::Named(Named::Enter) => KeyCode::Enter,
        keyboard::Key::Named(Named::Escape) => KeyCode::Escape,
        keyboard::Key::Named(Named::Backspace) => KeyCode::Backspace,
        keyboard::Key::Named(Named::Tab) => KeyCode::Tab,
        keyboard::Key::Named(Named::Space) => KeyCode::Space,
        keyboard::Key::Character(s) => {
            let mut chars = s.chars();
            let ch = chars.next()?.to_ascii_lowercase();
            match ch {
                ',' => KeyCode::Comma,
                '.' => KeyCode::Period,
                '[' => KeyCode::BracketLeft,
                ']' => KeyCode::BracketRight,
                '0'..='9' => KeyCode::Digit(ch.to_digit(10)? as u8),
                c if c.is_ascii_alphabetic() => KeyCode::Char(c),
                _ => return None,
            }
        }
        _ => return None,
    };

    Some(arccode_core::keymap::KeyChord {
        modifiers: KeyModifiers {
            mod_key: modifiers.contains(keyboard::Modifiers::COMMAND),
            ctrl: modifiers.control(),
            alt: modifiers.alt(),
            shift: modifiers.shift(),
        },
        key: mapped_key,
    })
}

fn unix_now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}
