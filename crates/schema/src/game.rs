use serde::{Deserialize, Serialize};

/// The game discriminator used in launcher configuration.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GameId {
    #[default]
    Minecraft,
    Hytale,
    /// Old launchers can recognize that a record belongs to another game and leave it on disk.
    #[serde(other)]
    Unsupported,
}

impl GameId {
    pub const WORKSPACES: [Self; 2] = [Self::Minecraft, Self::Hytale];

    pub const fn name(self) -> &'static str {
        match self {
            Self::Minecraft => "Minecraft",
            Self::Hytale => "Hytale",
            Self::Unsupported => "Unsupported game",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstanceKind {
    Client,
    DedicatedServer,
}
