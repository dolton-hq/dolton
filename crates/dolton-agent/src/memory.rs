//! Where the notes are on disk: `<workspace>/memory/` holds the notes that the agents of
//! the team share (`/drive/notes`), and `agents/<name>/memory/` the notes of one agent
//! (`/drive/me`). The drive reads and writes them (`crate::drive`).

/// The folder of the notes, under the folder of the workspace or of an agent.
pub const MEMORY_DIR: &str = "memory";
