//! The Orvyn agent stack: what every agent can do (its capabilities) and the sessions that use them
//! (holder chat, Copilot, mail and marketplace jobs). Every agent runs all of it; there's nothing to
//! install.
//!
//! It's versioned and released on its own. It's built on orvyn-core, which never depends on it: core
//! owns wallets, the wallet policy, the database and each agent's saved settings, and reaches the
//! stack through `orvyn_core::capabilities::Stack`. So a change here can't loosen a wallet rule.
//!
//! Every service that runs agents or lists capabilities calls `install()` once, when it starts.

pub mod capabilities;
pub mod exits;
pub mod prices;
pub mod sessions;

use std::sync::Arc;

use async_trait::async_trait;
use orvyn_core::capabilities::{install_stack, ChatEvent, Plugin, Stack};
use orvyn_core::db::Agent;
use orvyn_core::Result;
use tokio::sync::mpsc::UnboundedSender;

/// The stack's own version (crates/stack/Cargo.toml).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

struct OrvynStack;

#[async_trait]
impl Stack for OrvynStack {
    fn version(&self) -> &'static str {
        VERSION
    }
    fn capabilities(&self) -> Vec<Arc<dyn Plugin>> {
        capabilities::all()
    }
    async fn copilot(&self, agent: Arc<Agent>) -> Result<()> {
        sessions::autopilot::run_autopilot_session(agent).await.map(drop)
    }
    async fn chat(&self, agent: Arc<Agent>, account_id: &str, message: &str, events: UnboundedSender<ChatEvent>) -> Result<()> {
        sessions::chat::stream_chat(agent, account_id, message, events).await
    }
}

/// Make this stack the one orvyn-core uses. Calling it again does nothing.
pub fn install() {
    install_stack(Arc::new(OrvynStack));
}
