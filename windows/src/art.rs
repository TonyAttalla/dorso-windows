//! Tray and app icons, drawn in code so there are no image assets to ship.
//! Output is straight-alpha BGRA, top-down (what Windows icons expect).

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Glyph {
    Good,
    Bad,
    Away,
    Paused,
    Calibrating,
    App,
}

type Rgb = (u8, u8, u8);

const WHITE: Rgb = (255, 255, 255);
const GREEN: Rgb = (0x2F, 0xB3, 0x6B);
const ORANGE: Rgb = (0xE8, 0x59, 0x0C);
const GREY: Rgb = (0x7D, 0x84, 0x8F);
const BLUE: Rgb = (0x1C, 0x9B, 0xD6);
const NAVY: Rgb = (0x1A, 0x27, 0x44);
const CYAN: Rgb = (0x3F, 0xD0, 0xE8);

enum Shape {
    Circle { cx: f32, cy: f32, r: f32 },
    Capsule { ax: f32, ay: f32, bx: f32, by: f32, r: f32 },
    RoundRect { x0: f32, y0: f32, x1: f32, y1: f32, r: f32 },
}

impl Shape {
    fn contains(&self, x: f32, y: f32) -> bool {
        match *self {
            Shape::Circle { cx, cy, r } => (x - cx).powi(2) + (y - cy).powi(2) <= r * r,
            Shape::Capsule { ax, ay, bx, by, r } => {
                let (dx, dy) = (bx - ax, by - ay);
                let len2 = dx * dx + dy * dy;
                let t =
                    if len2 > 0.0 { (((x - ax) * dx + (y - ay) * dy) / len2).clamp(0.0, 1.0) } else { 0.0 };
                let (px, py) = (ax + t * dx, ay + t * dy);
                (x - px).powi(2) + (y - py).powi(2) <= r * r
            }
            Shape::RoundRect { x0, y0, x1, y1, r } => {
                let cx = x.clamp(x0 + r, x1 - r);
                let cy = y.clamp(y0 + r, y1 - r);
                x >= x0 && x <= x1 && y >= y0 && y <= y1 && (x - cx).powi(2) + (y - cy).powi(2) <= r * r
            }
        }
    }
}

fn cap(ax: f32, ay: f32, bx: f32, by: f32, r: f32) -> Shape {
    Shape::Capsule { ax, ay, bx, by, r }
}

fn upright(stroke: f32) -> Vec<Shape> {
    vec![
        Shape::Circle { cx: 0.5, cy: 0.25, r: 0.095 },
        cap(0.5, 0.40, 0.5, 0.62, stroke),
        cap(0.5, 0.62, 0.40, 0.82, stroke),
        cap(0.5, 0.62, 0.60, 0.82, stroke),
        cap(0.5, 0.44, 0.36, 0.56, stroke * 0.85),
        cap(0.5, 0.44, 0.64, 0.56, stroke * 0.85),
    ]
}

fn layers(g: Glyph) -> Vec<(Shape, Rgb)> {
    let bg = |c: Rgb| (Shape::Circle { cx: 0.5, cy: 0.5, r: 0.49 }, c);
    let s = 0.06;
    let mut out = Vec::new();
    match g {
        Glyph::Good | Glyph::Calibrating => {
            out.push(bg(if g == Glyph::Good { GREEN } else { BLUE }));
            out.extend(upright(s).into_iter().map(|sh| (sh, WHITE)));
        }
        Glyph::Bad => {
            out.push(bg(ORANGE));
            out.push((Shape::Circle { cx: 0.66, cy: 0.36, r: 0.095 }, WHITE));
            out.push((cap(0.46, 0.64, 0.42, 0.52, s), WHITE));
            out.push((cap(0.42, 0.52, 0.55, 0.45, s), WHITE));
            out.push((cap(0.46, 0.64, 0.38, 0.82, s), WHITE));
            out.push((cap(0.46, 0.64, 0.58, 0.82, s), WHITE));
            out.push((cap(0.50, 0.48, 0.60, 0.62, s * 0.85), WHITE));
        }
        Glyph::Away => {
            out.push(bg(GREY));
            out.push((Shape::Circle { cx: 0.56, cy: 0.24, r: 0.09 }, WHITE));
            out.push((cap(0.54, 0.38, 0.49, 0.60, s), WHITE));
            out.push((cap(0.49, 0.60, 0.37, 0.82, s), WHITE));
            out.push((cap(0.49, 0.60, 0.64, 0.80, s), WHITE));
            out.push((cap(0.53, 0.43, 0.38, 0.52, s * 0.85), WHITE));
            out.push((cap(0.53, 0.43, 0.66, 0.53, s * 0.85), WHITE));
        }
        Glyph::Paused => {
            out.push(bg(GREY));
            out.push((cap(0.40, 0.32, 0.40, 0.68, 0.075), WHITE));
            out.push((cap(0.60, 0.32, 0.60, 0.68, 0.075), WHITE));
        }
        Glyph::App => {
            out.push((Shape::RoundRect { x0: 0.02, y0: 0.02, x1: 0.98, y1: 0.98, r: 0.22 }, NAVY));
            out.extend(upright(s).into_iter().map(|sh| (sh, CYAN)));
        }
    }
    out
}

/// Renders a glyph at `size`×`size` pixels, 4×4 supersampled.
pub fn render(g: Glyph, size: usize) -> Vec<u8> {
    let shapes = layers(g);
    let ss = 4;
    let mut out = vec![0u8; size * size * 4];
    for py in 0..size {
        for px in 0..size {
            let (mut r, mut gg, mut b, mut a) = (0u32, 0u32, 0u32, 0u32);
            for sy in 0..ss {
                for sx in 0..ss {
                    let x = (px as f32 + (sx as f32 + 0.5) / ss as f32) / size as f32;
                    let y = (py as f32 + (sy as f32 + 0.5) / ss as f32) / size as f32;
                    if let Some((_, c)) = shapes.iter().rev().find(|(sh, _)| sh.contains(x, y)) {
                        r += c.0 as u32;
                        gg += c.1 as u32;
                        b += c.2 as u32;
                        a += 1;
                    }
                }
            }
            let o = (py * size + px) * 4;
            if let (Some(bb), Some(g2), Some(rr)) = (b.checked_div(a), gg.checked_div(a), r.checked_div(a)) {
                out[o] = bb as u8;
                out[o + 1] = g2 as u8;
                out[o + 2] = rr as u8;
                out[o + 3] = (a * 255 / (ss * ss) as u32) as u8;
            }
        }
    }
    out
}

/// Builds a multi-resolution .ico file (32-bit BMP entries).
pub fn ico_file(g: Glyph, sizes: &[usize]) -> Vec<u8> {
    let mut dir = Vec::new();
    let mut data = Vec::new();
    let header_len = 6 + 16 * sizes.len();
    for &s in sizes {
        let px = render(g, s);
        let mask_row = s.div_ceil(32) * 4;
        let mut entry = Vec::new();
        // BITMAPINFOHEADER
        entry.extend_from_slice(&40u32.to_le_bytes());
        entry.extend_from_slice(&(s as i32).to_le_bytes());
        entry.extend_from_slice(&((s * 2) as i32).to_le_bytes());
        entry.extend_from_slice(&1u16.to_le_bytes());
        entry.extend_from_slice(&32u16.to_le_bytes());
        entry.extend_from_slice(&0u32.to_le_bytes());
        entry.extend_from_slice(&((s * s * 4 + mask_row * s) as u32).to_le_bytes());
        entry.extend_from_slice(&[0u8; 16]);
        for y in (0..s).rev() {
            entry.extend_from_slice(&px[y * s * 4..(y + 1) * s * 4]);
        }
        entry.extend(std::iter::repeat_n(0u8, mask_row * s));

        let dim = if s >= 256 { 0 } else { s as u8 };
        dir.extend_from_slice(&[dim, dim, 0, 0]);
        dir.extend_from_slice(&1u16.to_le_bytes());
        dir.extend_from_slice(&32u16.to_le_bytes());
        dir.extend_from_slice(&(entry.len() as u32).to_le_bytes());
        dir.extend_from_slice(&((header_len + data.len()) as u32).to_le_bytes());
        data.extend(entry);
    }
    let mut out = Vec::with_capacity(header_len + data.len());
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    out.extend(dir);
    out.extend(data);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_with_transparent_corners_and_opaque_centre() {
        for g in [Glyph::Good, Glyph::Bad, Glyph::Away, Glyph::Paused, Glyph::Calibrating] {
            let img = render(g, 32);
            assert_eq!(img[3], 0, "{g:?} corner should be transparent");
            let c = (16 * 32 + 16) * 4;
            assert_eq!(img[c + 3], 255, "{g:?} centre should be opaque");
        }
    }

    #[test]
    fn ico_header_is_valid() {
        let ico = ico_file(Glyph::App, &[16, 32, 256]);
        assert_eq!(&ico[0..6], &[0, 0, 1, 0, 3, 0]);
        let off = u32::from_le_bytes(ico[6 + 12..6 + 16].try_into().unwrap()) as usize;
        assert_eq!(off, 6 + 48);
        assert_eq!(ico[6 + 32], 0); // 256 encoded as 0
    }

    /// `cargo test -- --ignored write_app_icon` regenerates assets/dorso.ico.
    #[test]
    #[ignore]
    fn write_app_icon() {
        let ico = ico_file(Glyph::App, &[16, 20, 24, 32, 40, 48, 64, 256]);
        std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/assets/dorso.ico"), ico).unwrap();
    }
}

#[cfg(test)]
mod preview {
    /// Dumps raw 64px glyphs to /tmp for eyeballing.
    #[test]
    #[ignore]
    fn dump_glyphs() {
        use super::*;
        for (n, g) in [Glyph::Good, Glyph::Bad, Glyph::Away, Glyph::Paused, Glyph::Calibrating, Glyph::App]
            .iter()
            .enumerate()
        {
            std::fs::write(format!("/tmp/glyph{n}.bgra"), render(*g, 64)).unwrap();
        }
    }
}
