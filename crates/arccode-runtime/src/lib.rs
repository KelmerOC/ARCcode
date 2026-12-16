//! Execution runtime for ARCcode.
//!
//! Coordinates background work and communicates with `arccode-ui` over
//! in-process `tokio::sync::mpsc` channels (`ADR-005`). OS-specific primitives
//! are confined strictly inside [`platform`].

pub mod platform;

use arccode_core::{CommandInvocation, UiEvent};
use tokio::sync::mpsc;

/// Bidirectional in-process channel endpoints connecting UI and runtime.
pub struct RuntimeChannelPair {
    /// Sender used by `arccode-ui` to dispatch commands.
    pub command_tx: mpsc::Sender<CommandInvocation>,
    /// Receiver consumed by `arccode-runtime` to process commands.
    pub command_rx: mpsc::Receiver<CommandInvocation>,
    /// Sender used by `arccode-runtime` to emit UI events.
    pub event_tx: mpsc::Sender<UiEvent>,
    /// Receiver consumed by `arccode-ui` to render state updates.
    pub event_rx: mpsc::Receiver<UiEvent>,
}

/// Allocates a bounded `tokio::sync::mpsc` channel pair for single-process
/// UI ↔ Runtime communication.
pub fn create_channel_pair(capacity: usize) -> RuntimeChannelPair {
    let bounded = capacity.max(1);
    let (command_tx, command_rx) = mpsc::channel(bounded);
    let (event_tx, event_rx) = mpsc::channel(bounded);

    RuntimeChannelPair {
        command_tx,
        command_rx,
        event_tx,
        event_rx,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arccode_core::CommandId;

    #[test]
    fn platform_capabilities_match_host_target() {
        let caps = platform::current_capabilities();
        #[cfg(windows)]
        {
            assert_eq!(caps.kind, platform::PlatformKind::Windows);
            assert_eq!(caps.process_creation_flags, 0x0800_0000);
            assert!(!caps.supports_posix_process_groups);
        }
        #[cfg(unix)]
        {
            assert!(caps.supports_posix_process_groups);
            assert_eq!(caps.process_creation_flags, 0);
        }
    }

    #[tokio::test]
    async fn channel_pair_transports_commands_and_events() {
        let mut channels = create_channel_pair(8);

        let cmd = CommandInvocation {
            id: CommandId::new("system.ping"),
            args: Default::default(),
        };
        channels
            .command_tx
            .send(cmd.clone())
            .await
            .expect("send command");
        let received_cmd = channels.command_rx.recv().await.expect("recv command");
        assert_eq!(received_cmd, cmd);

        let ev = UiEvent::Ready {
            app_version: String::from("0.0.0"),
        };
        channels
            .event_tx
            .send(ev.clone())
            .await
            .expect("send event");
        let received_ev = channels.event_rx.recv().await.expect("recv event");
        assert_eq!(received_ev, ev);
    }
}
