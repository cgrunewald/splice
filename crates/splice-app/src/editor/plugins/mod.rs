//! The plugins Splice comes with. `plugin` says what one is.

pub mod scene;
pub mod score;
pub mod symbol;

fn rgb(color: u32) -> gpui::Hsla {
    gpui::rgb(color).into()
}
