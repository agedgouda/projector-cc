//! The course is the photo itself (golf-client/assets/hole.webp, made by
//! scripts/make-photo.py). Hole v1's walls, tee and cup in golf-core were
//! measured from the same photo, so the ball plays on exactly what you see.
//!
//! In the browser, the page decodes the WebP and hands the pixels over (see
//! web/index.html), so the WASM needs no image decoder. Native builds embed a
//! PNG copy instead.

use crate::{P, View};
use macroquad::prelude::*;

/// Photo pixels per world unit.
const PX_PER_UNIT: f32 = 2.0;
/// World position of the photo crop's top-left corner (the crop starts at
/// photo pixel 400, 0).
const PHOTO_ORIGIN: P = (200.0, 0.0);
/// Thickness of the walls in the photo, in world units, so the view keeps
/// them on screen.
pub const WALL_THICKNESS: f32 = 20.0;

pub struct Course {
    photo: Texture2D,
}

impl Course {
    pub fn new() -> Self {
        let photo = load_photo();
        photo.set_filter(FilterMode::Linear);
        Self { photo }
    }

    pub fn draw(&self, view: &View) {
        let at = view.at(PHOTO_ORIGIN);
        let size = vec2(
            self.photo.width() / PX_PER_UNIT * view.scale,
            self.photo.height() / PX_PER_UNIT * view.scale,
        );
        draw_texture_ex(
            &self.photo,
            at.x,
            at.y,
            WHITE,
            DrawTextureParams {
                dest_size: Some(size),
                ..Default::default()
            },
        );
    }
}

#[cfg(target_arch = "wasm32")]
fn load_photo() -> Texture2D {
    // Provided by the page's "hole_photo" plugin (web/index.html).
    #[link(wasm_import_module = "env")]
    unsafe extern "C" {
        fn hole_photo_width() -> u32;
        fn hole_photo_height() -> u32;
        fn hole_photo_read(dst: *mut u8);
    }
    // SAFETY: the page's plugin returns the decoded photo's size and copies
    // exactly width * height * 4 RGBA bytes into `dst`.
    unsafe {
        let (w, h) = (hole_photo_width(), hole_photo_height());
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        hole_photo_read(rgba.as_mut_ptr());
        Texture2D::from_rgba8(w as u16, h as u16, &rgba)
    }
}

/// Lets miniquad's loader match the page's plugin to this code.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn hole_photo_crate_version() -> u32 {
    1
}

#[cfg(not(target_arch = "wasm32"))]
fn load_photo() -> Texture2D {
    Texture2D::from_file_with_format(include_bytes!("../assets/hole.png"), Some(ImageFormat::Png))
}

#[cfg(test)]
mod tests {
    use super::*;
    use golf_core as golf;

    /// The physics walls were measured from the photo: they must lie inside
    /// the cropped image, with the wall thickness on screen too.
    #[test]
    fn course_lies_inside_the_photo() {
        let (w, h) = (1520.0 / PX_PER_UNIT, 1856.0 / PX_PER_UNIT);
        let hole = golf::hole(golf::LATEST_HOLE).unwrap();
        for v in hole.outline {
            let (x, y) = (v.x as f32, v.y as f32);
            assert!(
                x - WALL_THICKNESS >= PHOTO_ORIGIN.0 && x + WALL_THICKNESS <= PHOTO_ORIGIN.0 + w
            );
            assert!(
                y - WALL_THICKNESS >= PHOTO_ORIGIN.1 && y + WALL_THICKNESS <= PHOTO_ORIGIN.1 + h
            );
        }
    }
}
