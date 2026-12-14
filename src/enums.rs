//! Shared enums (src/enum.ts).

use serde::{Deserialize, Serialize};

/// What a tile request may do when the tile is or is not in the cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DownloadMode {
    /// Cache first, download what is missing.
    #[default]
    Enable,
    /// Cache only.
    Disable,
    /// Download every tile again and replace the cached copy.
    Force,
}
