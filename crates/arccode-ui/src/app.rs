//! Main `iced 0.14.0` application loop wired to `arccode-runtime` over `mpsc`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use arccode_core::commands::{FocusZone, WorkMode};
use arccode_core::guard::ContextMeter;
use arccode_core::keymap::{
    KeyCode, KeyModifiers, KeyProfile, TargetOs, default_bindings, resolve_key_event,
};
use arccode_core::model_discovery::{
    ALL_TIER1_PROVIDERS, CatalogSource, ComboSubstitutionWarning, DEFAULT_OLLAMA_BASE_URL,
    DiscoveredModel, ModelFilterOptions, ModelPricingTier, PROVIDER_AI_STUDIO, PROVIDER_CEREBRAS,
    PROVIDER_OLLAMA, PROVIDER_OPENROUTER, ProviderCatalogSnapshot, empty_provider_snapshot,
    filter_models, format_relative_age, missing_key_message, normalize_discovered_models,
    ollama_not_detected_message,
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

/// Provider choices available in the chat bar and Settings drawer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderChoice {
    AutoCombo,
    AiStudio,
    OpenRouter,
    Cerebras,
    Ollama,
}

impl ProviderChoice {
    pub const ALL_BAR: [Self; 5] = [
        Self::AutoCombo,
        Self::AiStudio,
        Self::OpenRouter,
        Self::Cerebras,
        Self::Ollama,
    ];

    pub const ALL_SETTINGS: [Self; 4] = [
        Self::AiStudio,
        Self::OpenRouter,
        Self::Cerebras,
        Self::Ollama,
    ];

    pub fn provider_id(self) -> &'static str {
        match self {
            Self::AutoCombo => "tier1-free",
            Self::AiStudio => PROVIDER_AI_STUDIO,
            Self::OpenRouter => PROVIDER_OPENROUTER,
            Self::Cerebras => PROVIDER_CEREBRAS,
            Self::Ollama => PROVIDER_OLLAMA,
        }
    }

    pub fn from_provider_id(id: &str) -> Self {
        match id {
            PROVIDER_AI_STUDIO => Self::AiStudio,
            PROVIDER_OPENROUTER => Self::OpenRouter,
            PROVIDER_CEREBRAS => Self::Cerebras,
            PROVIDER_OLLAMA => Self::Ollama,
            _ => Self::AutoCombo,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::AutoCombo => "Combo Auto (Tier 1)",
            Self::AiStudio => "Google AI Studio",
            Self::OpenRouter => "OpenRouter",
            Self::Cerebras => "Cerebras",
            Self::Ollama => "Ollama Local",
        }
    }
}

impl fmt::Display for ProviderChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Pick-list option preserving the exact upstream `model_id` alongside its formatted label.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelOption {
    pub model_id: String,
    pub label: String,
}

impl fmt::Display for ModelOption {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.label)
    }
}

/// Single chat message bubble in the Clean View.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatEntry {
    pub author: String,
    pub body: String,
    pub is_user: bool,
    pub is_error: bool,
}

/// Heavy per-tab UI state instantiated lazily only when a tab is activated.
#[derive(Debug)]
pub struct BuiltTabData {
    pub editor: text_editor::Content,
    pub messages: Vec<ChatEntry>,
    pub is_thinking: bool,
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
            is_thinking: false,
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
    SelectProvider(ProviderChoice),
    SelectSettingsProvider(ProviderChoice),
    SelectModel(ModelOption),
    RefreshModels { provider_id: String, force: bool },
    VerifyFreeModels { provider_id: String },
    ToggleFreeOnlyFilter,
    ToggleShowNonChatFilter,
    OllamaBaseUrlChanged(String),
    SaveOllamaBaseUrl,
    ApplyComboSubstitutions,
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
    pub selected_provider: ProviderChoice,
    pub settings_provider: ProviderChoice,
    pub model_options: Vec<ModelOption>,
    pub selected_model: String,
    pub provider_catalogs: BTreeMap<String, ProviderCatalogSnapshot>,
    pub configured_providers: Vec<String>,
    pub refreshing_providers: BTreeSet<String>,
    pub verifying_status: BTreeMap<String, (usize, usize)>,
    pub filter_free_only: bool,
    pub filter_show_non_chat: bool,
    pub ollama_base_url: String,
    pub combo_warnings: Vec<ComboSubstitutionWarning>,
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

        let mut provider_catalogs = BTreeMap::new();
        for provider_id in ALL_TIER1_PROVIDERS {
            let init_msg = if provider_id == PROVIDER_OLLAMA {
                Some(ollama_not_detected_message(true))
            } else {
                Some(missing_key_message(provider_id, true))
            };
            provider_catalogs.insert(
                provider_id.to_string(),
                empty_provider_snapshot(provider_id, init_msg),
            );
        }

        let mut app = Self {
            lang: Language::Es,
            theme_choice: ThemeChoice::DarkZeroChrome,
            tabs,
            active_tab_idx: 0,
            selected_provider: ProviderChoice::AutoCombo,
            settings_provider: ProviderChoice::AiStudio,
            model_options: Vec::new(),
            selected_model: String::new(),
            provider_catalogs,
            configured_providers: Vec::new(),
            refreshing_providers: BTreeSet::new(),
            verifying_status: BTreeMap::new(),
            filter_free_only: true,
            filter_show_non_chat: false,
            ollama_base_url: String::from(DEFAULT_OLLAMA_BASE_URL),
            combo_warnings: Vec::new(),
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
        };
        app.recompute_model_options();
        app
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

    pub fn filter_options(&self) -> ModelFilterOptions {
        ModelFilterOptions {
            free_only: self.filter_free_only,
            chat_code_only: !self.filter_show_non_chat,
        }
    }

    /// Returns filtered [`DiscoveredModel`] entries for `provider_id`.
    pub fn visible_models_for(&self, provider_id: &str) -> Vec<&DiscoveredModel> {
        let Some(snap) = self.provider_catalogs.get(provider_id) else {
            return Vec::new();
        };
        filter_models(&snap.models, &self.filter_options())
    }

    /// Returns the currently selected [`ModelOption`] for the chat bar pick_list.
    pub fn selected_model_option(&self) -> Option<ModelOption> {
        self.model_options
            .iter()
            .find(|o| o.model_id == self.selected_model)
            .cloned()
            .or_else(|| self.model_options.first().cloned())
    }

    /// Formats catalog source and freshness label for `provider_id`.
    pub fn catalog_status_text(&self, provider_id: &str, now_ms: i64) -> String {
        if self.refreshing_providers.contains(provider_id) {
            return String::from(self.lang.t("settings.refreshing"));
        }
        let is_es = self.lang == Language::Es;
        if provider_id == "tier1-free" {
            let active_count = self.configured_providers.len();
            if active_count == 0 {
                return String::from(if is_es {
                    "Sin proveedores configurados · Abre Ajustes"
                } else {
                    "No providers configured · Open Settings"
                });
            }
            let latest_ts = self
                .provider_catalogs
                .values()
                .map(|s| s.updated_at_ms)
                .max()
                .unwrap_or(0);
            let age = format_relative_age(latest_ts, now_ms, is_es);
            return if is_es {
                format!("{active_count} proveedor(es) listos · {age}")
            } else {
                format!("{active_count} provider(s) ready · {age}")
            };
        }
        let Some(snap) = self.provider_catalogs.get(provider_id) else {
            return String::from(self.lang.t("catalog.empty"));
        };
        if snap.models.is_empty() {
            if let Some(err) = &snap.last_error {
                return err.clone();
            }
            return if provider_id == PROVIDER_OLLAMA {
                ollama_not_detected_message(is_es)
            } else {
                missing_key_message(provider_id, is_es)
            };
        }

        let count = self.visible_models_for(provider_id).len();
        if provider_id == PROVIDER_OPENROUTER && !self.is_provider_configured(PROVIDER_OPENROUTER) {
            let missing = missing_key_message(PROVIDER_OPENROUTER, is_es);
            return format!("{missing} · {count} gratis");
        }
        let src = match snap.source {
            CatalogSource::Live => self.lang.t("catalog.live"),
            CatalogSource::SqliteCache => self.lang.t("catalog.cache"),
            CatalogSource::Empty => self.lang.t("catalog.empty"),
        };
        let age = format_relative_age(snap.updated_at_ms, now_ms, is_es);
        format!("{src} · {age} · {count} mod.")
    }

    pub fn is_provider_configured(&self, provider_id: &str) -> bool {
        self.configured_providers.iter().any(|p| p == provider_id)
    }

    fn recompute_model_options(&mut self) {
        if self.selected_provider == ProviderChoice::AutoCombo {
            self.model_options.clear();
            return;
        }
        let provider_id = self.selected_provider.provider_id();
        let visible = self.visible_models_for(provider_id);
        self.model_options = visible
            .into_iter()
            .map(|m| ModelOption {
                model_id: m.model_id.clone(),
                label: format_model_option(m),
            })
            .collect();

        if !self
            .model_options
            .iter()
            .any(|o| o.model_id == self.selected_model)
        {
            self.selected_model = self
                .model_options
                .first()
                .map(|o| o.model_id.clone())
                .unwrap_or_default();
        }
    }

    pub fn dispatch_command(&self, id: &str, args: serde_json::Value) {
        if let Some(tx) = &self.runtime_tx {
            let _ = tx.try_send(CommandInvocation {
                id: CommandId::new(id),
                args,
            });
        }
    }

    fn trigger_refresh(&mut self, provider_id: &str, force: bool) {
        if provider_id == "all" {
            for pid in ALL_TIER1_PROVIDERS {
                self.refreshing_providers.insert(pid.to_string());
            }
        } else {
            self.refreshing_providers.insert(provider_id.to_string());
        }
        self.dispatch_command(
            "models.refresh",
            serde_json::json!({
                "provider_id": provider_id,
                "force": force,
                "ollama_base_url": self.ollama_base_url
            }),
        );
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
            Message::SelectProvider(choice) => {
                self.selected_provider = choice;
                if choice != ProviderChoice::AutoCombo {
                    self.settings_provider = choice;
                    let pid = choice.provider_id().to_string();
                    self.recompute_model_options();
                    self.trigger_refresh(&pid, false);
                } else {
                    self.recompute_model_options();
                }
            }
            Message::SelectSettingsProvider(choice) => {
                self.settings_provider = choice;
                let pid = choice.provider_id().to_string();
                self.trigger_refresh(&pid, false);
            }
            Message::SelectModel(opt) => {
                self.selected_model = opt.model_id;
            }
            Message::RefreshModels { provider_id, force } => {
                self.trigger_refresh(&provider_id, force);
            }
            Message::VerifyFreeModels { provider_id } => {
                self.verifying_status.insert(provider_id.clone(), (0, 0));
                self.dispatch_command(
                    "models.verify_free",
                    serde_json::json!({ "provider_id": provider_id }),
                );
            }
            Message::ToggleFreeOnlyFilter => {
                self.filter_free_only = !self.filter_free_only;
                self.recompute_model_options();
            }
            Message::ToggleShowNonChatFilter => {
                self.filter_show_non_chat = !self.filter_show_non_chat;
                self.recompute_model_options();
            }
            Message::OllamaBaseUrlChanged(val) => {
                self.ollama_base_url = val;
            }
            Message::SaveOllamaBaseUrl => {
                let url = self.ollama_base_url.trim().to_string();
                if !url.is_empty() {
                    self.ollama_base_url = url.clone();
                    self.refreshing_providers
                        .insert(PROVIDER_OLLAMA.to_string());
                    self.dispatch_command(
                        "ollama.set_base_url",
                        serde_json::json!({ "base_url": url }),
                    );
                }
            }
            Message::ApplyComboSubstitutions => {
                self.dispatch_command("combo.apply_substitutions", serde_json::json!({}));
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
                    let provider_id = self.settings_provider.provider_id().to_string();
                    let provider_key = format!("provider.{provider_id}");
                    self.refreshing_providers.insert(provider_id.clone());
                    self.dispatch_command(
                        "secret.set",
                        serde_json::json!({
                            "provider_id": provider_id,
                            "key": provider_key,
                            "value": key_val
                        }),
                    );
                    self.settings_api_key.clear();
                    self.notice_banner = Some(format!(
                        "Clave guardada en llavero ({provider_key}); actualizando modelos..."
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
            "models.refresh" => self.update(Message::RefreshModels {
                provider_id: String::from("all"),
                force: true,
            }),
            "models.verify_free" => self.update(Message::VerifyFreeModels {
                provider_id: String::from(PROVIDER_AI_STUDIO),
            }),
            "combo.apply_substitutions" => self.update(Message::ApplyComboSubstitutions),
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
        let provider_id = self.selected_provider.provider_id().to_string();
        let model_id = if self.selected_provider == ProviderChoice::AutoCombo {
            String::new()
        } else if !self.selected_model.trim().is_empty() {
            self.selected_model.clone()
        } else {
            self.model_options
                .first()
                .map(|o| o.model_id.clone())
                .unwrap_or_default()
        };
        let combo_id = if self.selected_provider == ProviderChoice::AutoCombo {
            String::from("tier1-free")
        } else {
            format!("{provider_id}/{model_id}")
        };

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
                    is_error: false,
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
        self.notice_banner = None;

        let preflight_error: Option<String> = if self.selected_provider != ProviderChoice::AutoCombo
        {
            if provider_id == PROVIDER_OLLAMA {
                if self.visible_models_for(PROVIDER_OLLAMA).is_empty() {
                    Some(format!(
                        "{}. Instálalo o descarga un modelo en este equipo.",
                        ollama_not_detected_message(self.lang == Language::Es)
                    ))
                } else if model_id.is_empty() {
                    Some(String::from(
                        "Selecciona un modelo local de Ollama antes de enviar.",
                    ))
                } else {
                    None
                }
            } else if !self.is_provider_configured(&provider_id) {
                Some(format!(
                    "{}. Agrégala en Ajustes (⚙) para enviar mensajes.",
                    missing_key_message(&provider_id, self.lang == Language::Es)
                ))
            } else if model_id.is_empty() {
                Some(String::from(
                    "No hay modelos visibles para este proveedor. Pulsa Actualizar (↻) o revisa los filtros en Ajustes.",
                ))
            } else {
                None
            }
        } else if self.configured_providers.is_empty() {
            Some(String::from(
                "No hay ningún proveedor configurado con modelos reales disponibles. Abre Ajustes (⚙) e ingresa una API key (Google AI Studio, OpenRouter o Cerebras) o inicia Ollama.",
            ))
        } else {
            None
        };

        if let Some(err_msg) = preflight_error {
            if let TabState::Built(built) = &mut self.active_tab_mut().state {
                built.is_thinking = false;
                built.messages.push(ChatEntry {
                    author: String::from("Error"),
                    body: err_msg,
                    is_user: false,
                    is_error: true,
                });
            }
            self.is_streaming = false;
            return;
        }

        let send_ok = self.runtime_tx.as_ref().is_some_and(|tx| {
            tx.try_send(CommandInvocation {
                id: CommandId::new("chat.send"),
                args: serde_json::json!({
                    "thread_id": thread_id,
                    "prompt": prompt,
                    "combo_id": combo_id,
                    "provider_id": provider_id,
                    "model_id": model_id
                }),
            })
            .is_ok()
        });

        if !send_ok {
            let msg = String::from(
                "El motor interno no está listo o la cola está ocupada; intenta enviar de nuevo.",
            );
            if let TabState::Built(built) = &mut self.active_tab_mut().state {
                built.is_thinking = false;
                built.messages.push(ChatEntry {
                    author: String::from("Error"),
                    body: msg,
                    is_user: false,
                    is_error: true,
                });
            }
            self.is_streaming = false;
            return;
        }

        if let TabState::Built(built) = &mut self.active_tab_mut().state {
            built.is_thinking = true;
        }
        self.is_streaming = true;
    }

    fn handle_runtime_event(&mut self, ev: UiEvent) {
        match ev {
            UiEvent::Ready { app_version } => {
                self.notice_banner = Some(format!(
                    "ARCcode {app_version} listo (descubrimiento dinámico + caché SQLite)."
                ));
            }
            UiEvent::Notice { message } => {
                self.notice_banner = Some(message);
            }
            UiEvent::CatalogUpdated { mut snapshot } => {
                let pid = snapshot.provider_id.clone();
                self.refreshing_providers.remove(&pid);
                normalize_discovered_models(&pid, &mut snapshot.models);
                if let Some(err) = &snapshot.last_error
                    && pid == self.settings_provider.provider_id()
                {
                    self.notice_banner = Some(format!("Aviso catálogo ({pid}): {err}"));
                }
                self.provider_catalogs.insert(pid, snapshot);
                self.recompute_model_options();
            }
            UiEvent::FreeVerificationStatus {
                provider_id,
                in_progress,
                checked,
                total,
                ..
            } => {
                if in_progress {
                    self.verifying_status.insert(provider_id, (checked, total));
                } else {
                    self.verifying_status.remove(&provider_id);
                }
            }
            UiEvent::ComboHealthWarnings { warnings } => {
                self.combo_warnings = warnings;
            }
            UiEvent::ModelMarkedPaidOnly {
                provider_id,
                model_id,
                reason,
            } => {
                if let Some(snap) = self.provider_catalogs.get_mut(&provider_id) {
                    for m in &mut snap.models {
                        if m.model_id == model_id {
                            m.pricing = ModelPricingTier::PaidOnly;
                            m.verified_free = false;
                            m.paid_override_reason = Some(reason.clone());
                        }
                    }
                    normalize_discovered_models(&provider_id, &mut snap.models);
                }
                self.recompute_model_options();
                self.notice_banner = Some(format!(
                    "'{model_id}' ({provider_id}) marcó cuota 0 / Solo pago y fue omitido de los combos gratuitos."
                ));
            }
            UiEvent::ModelProbeDegraded {
                provider_id,
                model_id,
                short_tag,
                reason,
            } => {
                if let Some(snap) = self.provider_catalogs.get_mut(&provider_id) {
                    for m in &mut snap.models {
                        if m.model_id == model_id {
                            m.verified_free = false;
                            m.probe_failure_reason = Some(format!("{short_tag} · {reason}"));
                        }
                    }
                    normalize_discovered_models(&provider_id, &mut snap.models);
                }
                self.recompute_model_options();
            }
            UiEvent::ProviderStatusUpdated {
                configured_providers,
            } => {
                self.configured_providers = configured_providers;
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
                    built.is_thinking = false;
                    built.streaming_text.clear();
                    built.streaming_reasoning.clear();
                    if final_text.trim().is_empty() {
                        built.messages.push(ChatEntry {
                            author: String::from("Error"),
                            body: String::from(
                                "El proveedor terminó el turno sin texto de respuesta.",
                            ),
                            is_user: false,
                            is_error: true,
                        });
                    } else {
                        built.messages.push(ChatEntry {
                            author: format!("{provider_id}/{model_id}"),
                            body: final_text,
                            is_user: false,
                            is_error: false,
                        });
                        built.last_model_footer = Some(format!("{provider_id} · {model_id}"));
                    }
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
                for tab in &mut self.tabs {
                    if let TabState::Built(built) = &mut tab.state {
                        built.is_thinking = false;
                    }
                }
                self.notice_banner = Some(format!(
                    "Parada de Emergencia completa ({cancelled_approvals} aprobaciones canceladas)."
                ));
            }
            UiEvent::ErrorOccurred { thread_id, message } => {
                self.is_streaming = false;
                let has_thread = thread_id.is_some();
                let target_idx = thread_id
                    .as_deref()
                    .and_then(|tid| self.tabs.iter().position(|t| t.id == tid))
                    .unwrap_or(self.active_tab_idx);
                if let Some(tab) = self.tabs.get_mut(target_idx)
                    && let TabState::Built(built) = &mut tab.state
                {
                    built.is_thinking = false;
                    built.streaming_text.clear();
                    built.streaming_reasoning.clear();
                    built.messages.push(ChatEntry {
                        author: String::from("Error"),
                        body: message.clone(),
                        is_user: false,
                        is_error: true,
                    });
                }
                // Never repeat thread chat errors in both the red chat card and the bottom notice bar.
                if has_thread {
                    self.notice_banner = None;
                } else {
                    self.notice_banner = Some(message);
                }
            }
            UiEvent::ExecutionModeChanged { .. }
            | UiEvent::TerminalSnapshotUpdated { .. }
            | UiEvent::TerminalExited { .. }
            | UiEvent::DiffSummaryUpdated { .. }
            | UiEvent::DiffHunksLoaded { .. }
            | UiEvent::ExternalEditDetected { .. }
            | UiEvent::CliAdaptersStatus { .. }
            | UiEvent::UndoRedoStatus { .. }
            | UiEvent::CheckpointCreated { .. }
            | UiEvent::AgentStateChanged { .. } => {}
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

/// Truncates a string to at most `max_chars` Unicode scalar values, appending `…` if cut.
pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// Formats a [`DiscoveredModel`] for display in selectors (`✓ Gratis`, `✕ <motivo>`, `Solo pago`).
pub fn format_model_option(m: &DiscoveredModel) -> String {
    let ctx = if m.capabilities.max_context_tokens >= 1_000_000 {
        format!("{}M", m.capabilities.max_context_tokens / 1_000_000)
    } else if m.capabilities.max_context_tokens >= 1_000 {
        format!("{}K", m.capabilities.max_context_tokens / 1_000)
    } else {
        format!("{}", m.capabilities.max_context_tokens)
    };
    let alias_prefix = if m.is_auto_alias { "★ " } else { "" };
    let short_id = truncate_chars(&m.model_id, 26);
    if let Some(short_tag) = m.probe_short_tag() {
        return format!("{alias_prefix}{short_id} · {ctx} · ✕ {short_tag}");
    }
    let tier_tag = match m.pricing {
        ModelPricingTier::FreeConfirmed => {
            if m.verified_free {
                "✓ Gratis"
            } else {
                "gratis"
            }
        }
        ModelPricingTier::FreeCandidate => {
            if m.is_auto_alias {
                "auto"
            } else {
                "cand."
            }
        }
        ModelPricingTier::PaidOnly => "Solo pago",
    };
    format!("{alias_prefix}{short_id} · {ctx} · {tier_tag}")
}

fn runtime_bridge_stream() -> impl Stream<Item = Message> {
    iced::stream::channel(
        64,
        |mut output: iced::futures::channel::mpsc::Sender<Message>| async move {
            let mut channels = create_channel_pair(64);
            let cmd_tx = channels.command_tx.clone();
            let _ = output.send(Message::RuntimeConnected(cmd_tx.clone())).await;

            match RuntimeEngine::initialize_default() {
                Ok(mut engine) => {
                    let _ = output
                        .send(Message::RuntimeEvent(UiEvent::Ready {
                            app_version: String::from("0.1.0-mvp"),
                        }))
                        .await;
                    engine.emit_initial_state(&channels.event_tx).await;

                    // Trigger non-blocking background refresh for stale caches (>6h).
                    let _ = cmd_tx.try_send(CommandInvocation {
                        id: CommandId::new("models.refresh_stale"),
                        args: serde_json::json!({}),
                    });

                    let event_tx = channels.event_tx.clone();
                    tokio::spawn(async move {
                        while let Some(cmd) = channels.command_rx.recv().await {
                            engine.handle_command(cmd, &event_tx).await;
                        }
                    });

                    while let Some(ev) = channels.event_rx.recv().await {
                        if output.send(Message::RuntimeEvent(ev)).await.is_err() {
                            break;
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
            let zone = if text_focused {
                FocusZone::ChatInput
            } else {
                FocusZone::Global
            };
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
