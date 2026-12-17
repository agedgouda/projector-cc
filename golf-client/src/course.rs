//! What each hole looks like.
//!
//! Hole v1 (and v4, the same with a more forgiving cup) is the photo itself (golf-client/assets/hole.webp, made by
//! scripts/make-photo.py). Its walls, tee and cup in golf-core were measured
//! from the same photo, so the ball plays on exactly what you see. In the
//! browser, the page decodes the WebP and hands the pixels over (see
//! web/index.html), so the WASM needs no image decoder. Native builds embed a
//! PNG copy instead.
//!
//! Hole v3, the windmill, is a photo of its own (hole2.webp, made by
//! scripts/make-hole2.py, measured the same way), taken without its sails;
//! the sails are cut from a second photo (sail.webp) and turned in the game.
//!
//! Hole v2, the older windmill that old links still play, is laid out from
//! pieces of hole 1's photo, with the windmill drawn over that.

use crate::{P, View, pt};
use golf_core::{Hole, Windmill};
use macroquad::prelude::*;

/// Photo pixels per world unit.
const PX_PER_UNIT: f32 = 2.0;
/// World position of the photo crop's top-left corner (the crop starts at
/// photo pixel 400, 0).
const PHOTO_ORIGIN: P = (200.0, 0.0);
/// The part of the windmill photo drawn again over the ball: the mill over
/// the tunnel, from the back of the roof to the top of the arch (photo
/// pixels x, y, width, height).
const MILL_OVER_TUNNEL: (f32, f32, f32, f32) = (940.0, 828.0, 60.0, 332.0);

/// The sails picture (sail.webp): one sail pointing straight down, its hub
/// at (SAIL_HUB_X, 0), then the hub cap beside it. Photo pixels.
mod sail {
    pub const SAIL: (f32, f32, f32, f32) = (0.0, 0.0, 70.0, 305.0);
    pub const SAIL_HUB_X: f32 = 40.0;
    pub const HUB: (f32, f32, f32, f32) = (70.0, 0.0, 48.0, 48.0);
}
/// Thickness of the walls in the photo, in world units, so the view keeps
/// them on screen.
pub const WALL_THICKNESS: f32 = 20.0;

const BRICK: Color = Color::new(0.60, 0.33, 0.22, 1.0);
const BRICK_TOP: Color = Color::new(0.72, 0.43, 0.30, 1.0);
const HOUSE_WALL: Color = Color::new(0.93, 0.89, 0.80, 1.0);
const ROOF: Color = Color::new(0.66, 0.20, 0.17, 1.0);
const ROOF_DARK: Color = Color::new(0.50, 0.14, 0.12, 1.0);
const SAIL_FRAME: Color = Color::new(0.32, 0.20, 0.12, 1.0);
const SAIL: Color = Color::new(0.97, 0.95, 0.88, 1.0);
const SHADOW: Color = Color::new(0.0, 0.0, 0.0, 0.25);

/// Pieces of the photo, in photo pixels (x, y, width, height).
mod piece {
    /// Plain turf from the lower lane, clear of the logo and the tee plate.
    pub const TURF: (f32, f32, f32, f32) = (380.0, 980.0, 350.0, 550.0);
    /// Brick edging running down the page, turf side on the right; starts
    /// and ends at a joint.
    pub const EDGE_DOWN: (f32, f32, f32, f32) = (295.0, 330.0, 52.0, 840.0);
    /// Brick edging running across, from the top wall.
    pub const EDGE_ACROSS: (f32, f32, f32, f32) = (500.0, 116.0, 560.0, 52.0);
    /// The tee plate, centred on hole 1's tee.
    pub const TEE: (f32, f32, f32, f32) = (498.0, 1568.0, 107.0, 142.0);
    /// The flag and cup; the cup's centre is 28, 130 into it.
    pub const CUP: (f32, f32, f32, f32) = (948.0, 358.0, 110.0, 160.0);
    pub const CUP_CENTRE: (f32, f32) = (28.0, 130.0);
    /// The whole left side, garden above and walkway below, up to the edging.
    pub const SIDE: (f32, f32, f32, f32) = (0.0, 0.0, 290.0, 1856.0);
    /// The flower bed above the top wall.
    pub const FLOWERS: (f32, f32, f32, f32) = (440.0, 0.0, 600.0, 118.0);
}

/// The windmill hole's house: the blocks either side of the tunnel, as in
/// golf-core's hole v2 walls, and the mill building over the tunnel.
const MILL_BLOCKS: [(P, P); 2] = [
    ((380.0, 400.0), (482.0, 480.0)),
    ((518.0, 400.0), (620.0, 480.0)),
];
const MILL_BUILDING: (P, P) = ((446.0, 388.0), (554.0, 478.0));

pub struct Scenery {
    photo: Texture2D,
    mill_photo: Texture2D,
    sails: Texture2D,
    final_photo: Texture2D,
}

impl Scenery {
    pub fn new() -> Self {
        let [photo, mill_photo, sails, final_photo] = [0, 1, 2, 3].map(|i| {
            let t = load_photo(i);
            t.set_filter(FilterMode::Linear);
            t
        });
        Self {
            photo,
            mill_photo,
            sails,
            final_photo,
        }
    }

    /// Everything under the ball.
    pub fn draw_ground(&self, view: &View, hole: &Hole) {
        match hole.version {
            // v4 and v6 are v1 with other cups; v7 is v3 with another.
            1 | 4 | 6 => self.draw_photo(view),
            3 | 7 => draw_whole(view, &self.mill_photo, (0.0, 0.0)),
            // The page gives the photo for the course: v5's or v8's logo.
            5 | 8 | 9 => draw_whole(view, &self.final_photo, (0.0, 0.0)),
            _ => self.draw_from_pieces(view, hole),
        }
    }

    /// Everything over the ball: the windmill, which the ball rolls under
    /// through the tunnel.
    pub fn draw_over(&self, view: &View, hole: &Hole, tick: u32) {
        let Some(w) = &hole.windmill else { return };
        if matches!(hole.version, 3 | 7) {
            let (x, y, sw, sh) = MILL_OVER_TUNNEL;
            let at = (x / PX_PER_UNIT, y / PX_PER_UNIT);
            let size = (sw / PX_PER_UNIT, sh / PX_PER_UNIT);
            blit(
                view,
                &self.mill_photo,
                MILL_OVER_TUNNEL,
                at,
                size,
                (false, false),
            );
            self.draw_sails(view, w, tick);
        } else {
            draw_windmill(view, w, tick);
        }
    }

    /// The photo's sails, one copy per blade at golf-core's angle for it, so
    /// each crosses the ground line where its blade does. Turning the sail
    /// (which points down) by -a points it along (sin a, cos a).
    fn draw_sails(&self, view: &View, w: &Windmill, tick: u32) {
        let s = view.scale / PX_PER_UNIT;
        let hub = view.at((w.hub_x as f32, (w.ground_y - w.hub_height) as f32));
        let (_, _, sw, sh) = sail::SAIL;
        for k in 0..w.blades {
            let a = w.blade_angle(tick, k) as f32;
            draw_texture_ex(
                &self.sails,
                hub.x - sail::SAIL_HUB_X * s,
                hub.y,
                WHITE,
                DrawTextureParams {
                    dest_size: Some(vec2(sw * s, sh * s)),
                    source: Some(Rect::new(sail::SAIL.0, sail::SAIL.1, sw, sh)),
                    rotation: -a,
                    pivot: Some(hub),
                    ..Default::default()
                },
            );
        }
        let (hx, hy, hw, hh) = sail::HUB;
        draw_texture_ex(
            &self.sails,
            hub.x - hw / 2.0 * s,
            hub.y - hh / 2.0 * s,
            WHITE,
            DrawTextureParams {
                dest_size: Some(vec2(hw * s, hh * s)),
                source: Some(Rect::new(hx, hy, hw, hh)),
                ..Default::default()
            },
        );
    }

    /// Draw part of hole 1's photo (`src`, photo pixels) over a world rectangle.
    fn blit(&self, view: &View, src: (f32, f32, f32, f32), at: P, size: P, flip: (bool, bool)) {
        blit(view, &self.photo, src, at, size, flip);
    }

    /// Fill a world rectangle with a piece of the photo at its own scale,
    /// mirroring every other copy so the joins don't show.
    fn tile(&self, view: &View, src: (f32, f32, f32, f32), (lo, hi): (P, P)) {
        let (tw, th) = (src.2 / PX_PER_UNIT, src.3 / PX_PER_UNIT);
        let mut y = lo.1;
        let mut row = 0;
        while y < hi.1 {
            let h = th.min(hi.1 - y);
            let flip_y = row % 2 == 1;
            let mut x = lo.0;
            let mut col = 0;
            while x < hi.0 {
                let w = tw.min(hi.0 - x);
                let flip_x = col % 2 == 1;
                // A cut-off copy shows the part of the piece that would be
                // nearest this edge after flipping.
                let sx = if flip_x {
                    src.0 + src.2 - w * PX_PER_UNIT
                } else {
                    src.0
                };
                let sy = if flip_y {
                    src.1 + src.3 - h * PX_PER_UNIT
                } else {
                    src.1
                };
                let part = (sx, sy, w * PX_PER_UNIT, h * PX_PER_UNIT);
                self.blit(view, part, (x, y), (w, h), (flip_x, flip_y));
                x += tw;
                col += 1;
            }
            y += th;
            row += 1;
        }
    }

    /// A hole in hole 1's surroundings: garden and walkway down both sides,
    /// flowers across the top, brick edging round turf, the tee plate and
    /// the flag. Fits holes whose outline is a rectangle, as v2's is.
    fn draw_from_pieces(&self, view: &View, hole: &Hole) {
        let (mut lo, mut hi) = ((f32::MAX, f32::MAX), (f32::MIN, f32::MIN));
        for &v in hole.outline {
            let p = pt(v);
            lo = (lo.0.min(p.0), lo.1.min(p.1));
            hi = (hi.0.max(p.0), hi.1.max(p.1));
        }
        let t = WALL_THICKNESS;
        let (left, right, top, bottom) = (lo.0 - t, hi.0 + t, lo.1 - t, hi.1 + t);

        // Surroundings, over the same area the photo covers on hole 1.
        let side_w = piece::SIDE.2 / PX_PER_UNIT;
        let side_h = piece::SIDE.3 / PX_PER_UNIT;
        let photo_top = PHOTO_ORIGIN.1;
        self.blit(
            view,
            piece::SIDE,
            (left - side_w, photo_top),
            (side_w, side_h),
            (false, false),
        );
        self.blit(
            view,
            piece::SIDE,
            (right, photo_top),
            (side_w, side_h),
            (true, false),
        );
        self.blit(
            view,
            piece::SIDE,
            (right + side_w, photo_top),
            (side_w, side_h),
            (false, false),
        );
        self.blit(
            view,
            piece::SIDE,
            (left - 2.0 * side_w, photo_top),
            (side_w, side_h),
            (true, false),
        );
        self.blit(
            view,
            piece::FLOWERS,
            (left, photo_top),
            (right - left, top - photo_top),
            (false, false),
        );

        self.tile(view, piece::TURF, (lo, hi));

        // Edging: down the sides (the right side mirrored so the turf face
        // is inward), across the top and bottom.
        let down_h = piece::EDGE_DOWN.3 / PX_PER_UNIT;
        let mut y = top;
        let mut flip = false;
        while y < bottom {
            let h = down_h.min(bottom - y);
            let mut src = piece::EDGE_DOWN;
            src.3 = h * PX_PER_UNIT;
            if flip {
                src.1 += piece::EDGE_DOWN.3 - src.3;
            }
            self.blit(view, src, (left, y), (t, h), (false, flip));
            self.blit(view, src, (hi.0, y), (t, h), (true, flip));
            y += down_h;
            flip = !flip;
        }
        self.blit(
            view,
            piece::EDGE_ACROSS,
            (left, top),
            (right - left, t),
            (false, false),
        );
        self.blit(
            view,
            piece::EDGE_ACROSS,
            (left, hi.1),
            (right - left, t),
            (false, true),
        );

        let tee = pt(hole.tee);
        let (tw, th) = (piece::TEE.2 / PX_PER_UNIT, piece::TEE.3 / PX_PER_UNIT);
        self.blit(
            view,
            piece::TEE,
            (tee.0 - tw / 2.0, tee.1 - th / 2.0),
            (tw, th),
            (false, false),
        );

        let cup = pt(hole.cup);
        let at = (
            cup.0 - piece::CUP_CENTRE.0 / PX_PER_UNIT,
            cup.1 - piece::CUP_CENTRE.1 / PX_PER_UNIT,
        );
        let size = (piece::CUP.2 / PX_PER_UNIT, piece::CUP.3 / PX_PER_UNIT);
        self.blit(view, piece::CUP, at, size, (false, false));
    }

    fn draw_photo(&self, view: &View) {
        draw_whole(view, &self.photo, PHOTO_ORIGIN);
    }
}

/// Draw part of a photo (`src`, photo pixels) over a world rectangle.
fn blit(
    view: &View,
    photo: &Texture2D,
    src: (f32, f32, f32, f32),
    at: P,
    size: P,
    flip: (bool, bool),
) {
    let p = view.at(at);
    draw_texture_ex(
        photo,
        p.x,
        p.y,
        WHITE,
        DrawTextureParams {
            dest_size: Some(vec2(size.0 * view.scale, size.1 * view.scale)),
            source: Some(Rect::new(src.0, src.1, src.2, src.3)),
            flip_x: flip.0,
            flip_y: flip.1,
            ..Default::default()
        },
    );
}

/// Draw a whole photo with its top-left corner at world point `origin`.
fn draw_whole(view: &View, photo: &Texture2D, origin: P) {
    let at = view.at(origin);
    let size = vec2(
        photo.width() / PX_PER_UNIT * view.scale,
        photo.height() / PX_PER_UNIT * view.scale,
    );
    draw_texture_ex(
        photo,
        at.x,
        at.y,
        WHITE,
        DrawTextureParams {
            dest_size: Some(size),
            ..Default::default()
        },
    );
}

fn rect(view: &View, (a, b): (P, P), color: Color) {
    let p = view.at(a);
    draw_rectangle(
        p.x,
        p.y,
        (b.0 - a.0) * view.scale,
        (b.1 - a.1) * view.scale,
        color,
    );
}

/// The house and sails. The sails are drawn as seen from the front, hub
/// above the ground line, so a blade's tip crosses the ground line exactly
/// where golf-core puts its wall (`Windmill::blade_on_ground`).
fn draw_windmill(view: &View, w: &Windmill, tick: u32) {
    for block in MILL_BLOCKS {
        rect(view, block, BRICK);
        let ((x0, y0), (x1, _)) = block;
        rect(view, ((x0, y0), (x1, y0 + 6.0)), BRICK_TOP);
    }
    let ((x0, y0), (x1, y1)) = MILL_BUILDING;
    rect(view, ((x0 + 4.0, y0 + 6.0), (x1 + 4.0, y1 + 6.0)), SHADOW);
    rect(view, MILL_BUILDING, HOUSE_WALL);
    // Roof: two slopes either side of a ridge, seen from above.
    let mid = (x0 + x1) / 2.0;
    rect(view, ((x0 - 6.0, y0 - 6.0), (mid, y1 - 20.0)), ROOF);
    rect(view, ((mid, y0 - 6.0), (x1 + 6.0, y1 - 20.0)), ROOF_DARK);

    let s = view.scale;
    let hub = view.at((w.hub_x as f32, (w.ground_y - w.hub_height) as f32));
    let len = w.blade_length as f32 * s;
    let half = w.blade_half_width as f32 * s;
    for k in 0..w.blades {
        let a = w.blade_angle(tick, k) as f32;
        let dir = vec2(a.sin(), a.cos());
        let side = vec2(-dir.y, dir.x);
        let tip = hub + dir * len;
        let base = hub + dir * (len * 0.25);
        // Sail cloth as wide as the blade golf-core collides with, on a
        // wooden frame: stock down the middle, edges and a tip bar.
        let (b0, b1, t0, t1) = (
            base - side * half,
            base + side * half,
            tip - side * half,
            tip + side * half,
        );
        draw_triangle(b0, b1, t1, SAIL);
        draw_triangle(b0, t1, t0, SAIL);
        for (p, q) in [(hub, tip), (b0, t0), (b1, t1), (t0, t1), (b0, b1)] {
            draw_line(p.x, p.y, q.x, q.y, 1.4 * s, SAIL_FRAME);
        }
    }
    draw_circle(hub.x, hub.y, 4.5 * s, SAIL_FRAME);
}

/// Picture `i`: 0 is hole 1's photo, 1 the windmill photo, 2 its sails, 3
/// the final hole's photo, for the course being played (v5's on course 4,
/// v8's smaller logo on later ones).
#[cfg(target_arch = "wasm32")]
fn load_photo(i: u32) -> Texture2D {
    // Provided by the page's "hole_photo" plugin (web/index.html).
    #[link(wasm_import_module = "env")]
    unsafe extern "C" {
        fn hole_photo_width(i: u32) -> u32;
        fn hole_photo_height(i: u32) -> u32;
        fn hole_photo_read(i: u32, dst: *mut u8);
    }
    // SAFETY: the page's plugin returns picture i's size and copies exactly
    // width * height * 4 RGBA bytes of it into `dst`.
    unsafe {
        let (w, h) = (hole_photo_width(i), hole_photo_height(i));
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        hole_photo_read(i, rgba.as_mut_ptr());
        Texture2D::from_rgba8(w as u16, h as u16, &rgba)
    }
}

/// Lets miniquad's loader match the page's plugin to this code.
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn hole_photo_crate_version() -> u32 {
    3
}

#[cfg(not(target_arch = "wasm32"))]
fn load_photo(i: u32) -> Texture2D {
    let png: &[u8] = match i {
        0 => include_bytes!("../assets/hole.png"),
        1 => include_bytes!("../assets/hole2.png"),
        2 => include_bytes!("../assets/sail.png"),
        // Native builds play only the latest course: v8's photo.
        _ => include_bytes!("../assets/final2.png"),
    };
    Texture2D::from_file_with_format(png, Some(ImageFormat::Png))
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
        let hole = golf::hole(1).unwrap();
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

    #[test]
    fn windmill_lies_inside_its_photo() {
        // hole2.webp is 1952 by 2083 photo pixels, its corner at the origin.
        let (w, h) = (1952.0 / PX_PER_UNIT, 2083.0 / PX_PER_UNIT);
        let hole = golf::hole(3).unwrap();
        for v in hole.outline {
            let (x, y) = (v.x as f32, v.y as f32);
            assert!(x - WALL_THICKNESS >= 0.0 && x + WALL_THICKNESS <= w);
            assert!(y - WALL_THICKNESS >= 0.0 && y + WALL_THICKNESS <= h);
        }
    }

    #[test]
    fn final_hole_lies_inside_its_photo() {
        // final.webp is 2048 by 2048 photo pixels, its corner at the origin.
        let side = 2048.0 / PX_PER_UNIT;
        for v in golf::hole(5).unwrap().outline {
            let (x, y) = (v.x as f32, v.y as f32);
            assert!(x - WALL_THICKNESS >= 0.0 && x + WALL_THICKNESS <= side);
            assert!(y - WALL_THICKNESS >= 0.0 && y + WALL_THICKNESS <= side);
        }
    }

    /// The part drawn over the ball covers the tunnel, from the roof's back
    /// edge to the arch, between its walls.
    #[test]
    fn mill_covers_the_tunnel() {
        let (x, y, w, h) = MILL_OVER_TUNNEL;
        let (x0, y0) = (x / PX_PER_UNIT, y / PX_PER_UNIT);
        let (x1, y1) = (x0 + w / PX_PER_UNIT, y0 + h / PX_PER_UNIT);
        assert!(x0 <= 470.0 && x1 >= 500.0);
        assert!(y0 <= 414.0 && y1 >= 570.0);
    }

    /// The sails turn about golf-core's hub, which is the photo's.
    #[test]
    fn sails_turn_about_the_photo_hub() {
        let w = golf::hole(3).unwrap().windmill.as_ref().unwrap();
        assert_eq!(w.hub_x * 2.0, 972.0);
        assert_eq!((w.ground_y - w.hub_height) * 2.0, 1005.0);
    }
}
