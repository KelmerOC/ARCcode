//! Compile-time extension point contracts without coupling to concrete adapters.

use crate::schema::SCHEMA_VERSION_V1;

/// Contract for an LLM provider backend (e.g., AI Studio, OpenRouter, Ollama).
pub trait ProviderAdapter: Send + Sync {
    /// Stable machine identifier of the provider.
    fn id(&self) -> &str;

    /// Human-readable provider display name.
    fn display_name(&self) -> &str;
}

/// Contract for an external agent CLI integrated into ARCcode.
pub trait ExternalCliAdapter: Send + Sync {
    /// Stable identifier of the CLI adapter (e.g., `"claude"`, `"codex"`).
    fn cli_id(&self) -> &str;

    /// Executable binary name looked up in `PATH`.
    fn binary_name(&self) -> &str;
}

/// Contract for a UI theme pack loaded from versioned JSON.
pub trait ThemePack: Send + Sync {
    /// Stable theme identifier.
    fn id(&self) -> &str;

    /// Human-readable theme name.
    fn display_name(&self) -> &str;

    /// Declared schema version of this theme definition.
    fn schema_version(&self) -> u32 {
        SCHEMA_VERSION_V1
    }
}

/// Contract for an input trigger source (slash command, shortcut, voice, macro).
pub trait InputTrigger: Send + Sync {
    /// Stable trigger identifier.
    fn id(&self) -> &str;

    /// Prefix or activation token recognized by this trigger.
    fn trigger_prefix(&self) -> &str;
}

/// Contract for an extensible UI panel slot inside `arccode-ui`.
pub trait PanelSlot: Send + Sync {
    /// Stable slot identifier.
    fn slot_id(&self) -> &str;

    /// Localization key for the panel header title.
    fn title_key(&self) -> &str;
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DummyExt;

    impl ProviderAdapter for DummyExt {
        fn id(&self) -> &str {
            "dummy-provider"
        }
        fn display_name(&self) -> &str {
            "Dummy Provider"
        }
    }

    impl ExternalCliAdapter for DummyExt {
        fn cli_id(&self) -> &str {
            "dummy-cli"
        }
        fn binary_name(&self) -> &str {
            "dummy"
        }
    }

    impl ThemePack for DummyExt {
        fn id(&self) -> &str {
            "dummy-theme"
        }
        fn display_name(&self) -> &str {
            "Dummy Theme"
        }
    }

    impl InputTrigger for DummyExt {
        fn id(&self) -> &str {
            "dummy-trigger"
        }
        fn trigger_prefix(&self) -> &str {
            "/"
        }
    }

    impl PanelSlot for DummyExt {
        fn slot_id(&self) -> &str {
            "dummy-slot"
        }
        fn title_key(&self) -> &str {
            "panel.dummy"
        }
    }

    #[test]
    fn extension_traits_are_object_safe() {
        let provider: Box<dyn ProviderAdapter> = Box::new(DummyExt);
        let cli: Box<dyn ExternalCliAdapter> = Box::new(DummyExt);
        let theme: Box<dyn ThemePack> = Box::new(DummyExt);
        let trigger: Box<dyn InputTrigger> = Box::new(DummyExt);
        let panel: Box<dyn PanelSlot> = Box::new(DummyExt);

        assert_eq!(provider.id(), "dummy-provider");
        assert_eq!(cli.binary_name(), "dummy");
        assert_eq!(theme.schema_version(), SCHEMA_VERSION_V1);
        assert_eq!(trigger.trigger_prefix(), "/");
        assert_eq!(panel.slot_id(), "dummy-slot");
    }
}
