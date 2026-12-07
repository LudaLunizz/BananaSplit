//! The theme files of `gui/themes/`, checked and built into the page
//! (`gui/theme_check.rs`).

#[path = "../gui/theme_check.rs"]
mod theme_check;

fn main() {
    theme_check::build();
}
