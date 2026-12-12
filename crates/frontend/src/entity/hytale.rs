use std::sync::Arc;

use bridge::{
    hytale::{HytaleServerId, HytaleServerSummary},
    hytale_character::HytaleAccountState,
};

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

/// Who's signed in to Hytale and how a sign-in is going, as the backend last reported.
#[derive(Default)]
pub struct HytaleAccountEntry {
    pub state: HytaleAccountState,
}
