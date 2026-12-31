//! What a plugin kept in a crate of its own builds on: the same things
//! Splice's own plugins use. `use splice_app::api::*`, and see
//! `docs/plugins.md`.
//!
//! It is as steady as the editor is, which is not very: build against one
//! commit of Splice, and move on when you choose to.

pub use crate::ctl::fail;
pub use crate::editor::Editor;
pub use crate::editor::made::{code_file, new_workspace};
pub use crate::editor::plugin::{Call, Command, Held, Job, Make, Mark, Output, Plugin, Tab};
pub use crate::editor::render::{CARD_ASPECT, caps, icon_button, tip};
pub use crate::editor::services::{Asked, Goods, Offer, Order, Owed, Service, find as made_file, place};
pub use crate::editor::vault::{Key, Secret};
pub use crate::eleven::{ElevenLabs, mix};
pub use crate::ffmpeg::render_image;
pub use crate::platform::{note_trashed, said, trash};
pub use crate::session::dirs;
pub use crate::theme::{Theme, mono_font, ui_font};

/// The painter of scenes, and getting what it paints into files.
pub mod scenes {
    pub use crate::scenes::{Painter, encode, save, sheet_of, still_of, straight};
}
