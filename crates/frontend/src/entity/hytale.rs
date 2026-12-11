use std::sync::Arc;

use bridge::hytale::{HytaleServerId, HytaleServerSummary};

/// Every Hytale server, as the backend last reported them, sorted by name.
#[derive(Default)]
pub struct HytaleServerEntries {
    pub servers: Arc<[HytaleServerSummary]>,
}

impl HytaleServerEntries {
    pub fn get(&self, id: HytaleServerId) -> Option<&HytaleServerSummary> {
        self.servers.iter().find(|server| server.id == id)
    }
}
