//! Pixel operations for the overlay, kept platform-independent so they can be
//! unit-tested anywhere. All buffers are tightly packed 32-bit BGRA, top-down.

/// In-place box blur, `passes` times (3 passes ≈ Gaussian). `tmp` is scratch
/// space reused between frames to avoid allocations.
pub fn box_blur(buf: &mut [u8], w: usize, h: usize, radius: usize, passes: usize, tmp: &mut Vec<u8>) {
    if radius == 0 || w == 0 || h == 0 || buf.len() < w * h * 4 {
        return;
    }
    tmp.resize(w * h * 4, 0);
    for _ in 0..passes {
        blur_h(buf, tmp, w, h, radius);
        blur_v(tmp, buf, w, h, radius);
    }
}

fn blur_h(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let div = (2 * r + 1) as u32;
    let half = div / 2;
    for y in 0..h {
        let row = y * w * 4;
        let px = |x: usize, c: usize| src[row + x * 4 + c] as u32;
        let mut sum = [0u32; 4];
        for i in -(r as isize)..=(r as isize) {
            let x = i.clamp(0, w as isize - 1) as usize;
            for (c, s) in sum.iter_mut().enumerate() {
                *s += px(x, c);
            }
        }
        for x in 0..w {
            for c in 0..4 {
                dst[row + x * 4 + c] = ((sum[c] + half) / div) as u8;
            }
            let out = (x as isize - r as isize).max(0) as usize;
            let inn = (x + r + 1).min(w - 1);
            for (c, s) in sum.iter_mut().enumerate() {
                *s = *s + px(inn, c) - px(out, c);
            }
        }
    }
}

fn blur_v(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    let div = (2 * r + 1) as u32;
    let half = div / 2;
    let stride = w * 4;
    let mut sums = vec![0u32; stride];
    for i in -(r as isize)..=(r as isize) {
        let y = i.clamp(0, h as isize - 1) as usize;
        for (k, s) in sums.iter_mut().enumerate() {
            *s += src[y * stride + k] as u32;
        }
    }
    for y in 0..h {
        let out_row = (y as isize - r as isize).max(0) as usize * stride;
        let in_row = (y + r + 1).min(h - 1) * stride;
        let row = y * stride;
        for k in 0..stride {
            dst[row + k] = ((sums[k] + half) / div) as u8;
            sums[k] = sums[k] + src[in_row + k] as u32 - src[out_row + k] as u32;
        }
    }
}

/// Bilinear upscale (or downscale) of `src` (sw×sh) into `dst` (dw×dh).
/// The output alpha is forced to 255.
pub fn resize_bilinear(src: &[u8], sw: usize, sh: usize, dst: &mut [u8], dw: usize, dh: usize) {
    if sw == 0 || sh == 0 || dw == 0 || dh == 0 || dst.len() < dw * dh * 4 || src.len() < sw * sh * 4 {
        return;
    }
    // 16.16 fixed point source coordinates of each destination pixel centre.
    let map = |d: usize, dn: usize, sn: usize| -> (usize, usize, u32) {
        let pos = ((d as i64 * 2 + 1) * sn as i64 * 65536) / (dn as i64 * 2) - 32768;
        let pos = pos.clamp(0, (sn as i64 - 1) * 65536);
        let i0 = (pos >> 16) as usize;
        let f = ((pos & 0xFFFF) >> 8) as u32; // 0..255
        (i0, (i0 + 1).min(sn - 1), f)
    };
    let xs: Vec<(usize, usize, u32)> = (0..dw).map(|x| map(x, dw, sw)).collect();
    for y in 0..dh {
        let (y0, y1, fy) = map(y, dh, sh);
        let r0 = &src[y0 * sw * 4..(y0 + 1) * sw * 4];
        let r1 = &src[y1 * sw * 4..(y1 + 1) * sw * 4];
        let out = &mut dst[y * dw * 4..(y + 1) * dw * 4];
        let wy1 = fy;
        let wy0 = 256 - fy;
        for (x, &(x0, x1, fx)) in xs.iter().enumerate() {
            let wx1 = fx;
            let wx0 = 256 - fx;
            let o = x * 4;
            for c in 0..3 {
                let top = r0[x0 * 4 + c] as u32 * wx0 + r0[x1 * 4 + c] as u32 * wx1;
                let bot = r1[x0 * 4 + c] as u32 * wx0 + r1[x1 * 4 + c] as u32 * wx1;
                out[o + c] = ((top * wy0 + bot * wy1 + 32768) >> 16) as u8;
            }
            out[o + 3] = 255;
        }
    }
}

/// Fills `dst` with an opaque colour.
pub fn fill_solid(dst: &mut [u8], (r, g, b): (u8, u8, u8)) {
    for px in dst.chunks_exact_mut(4) {
        px[0] = b;
        px[1] = g;
        px[2] = r;
        px[3] = 255;
    }
}

/// Premultiplied-alpha edge glow: strongest at the screen edges, fading out
/// over ~22% of the shorter side.
pub fn fill_glow(dst: &mut [u8], w: usize, h: usize, (r, g, b): (u8, u8, u8)) {
    if w == 0 || h == 0 || dst.len() < w * h * 4 {
        return;
    }
    let band = (w.min(h) as f32 * 0.22).max(1.0);
    let max_alpha = 0.95f32;
    for y in 0..h {
        let dy = y.min(h - 1 - y) as f32;
        for x in 0..w {
            let dx = x.min(w - 1 - x) as f32;
            let d = dx.min(dy);
            let t = (1.0 - d / band).max(0.0);
            let a = max_alpha * t * t;
            let o = (y * w + x) * 4;
            dst[o] = (b as f32 * a + 0.5) as u8;
            dst[o + 1] = (g as f32 * a + 0.5) as u8;
            dst[o + 2] = (r as f32 * a + 0.5) as u8;
            dst[o + 3] = (255.0 * a + 0.5) as u8;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_keeps_flat_image_flat() {
        let (w, h) = (17, 9);
        let mut buf = vec![0u8; w * h * 4];
        fill_solid(&mut buf, (10, 200, 30));
        let before = buf.clone();
        let mut tmp = Vec::new();
        box_blur(&mut buf, w, h, 3, 3, &mut tmp);
        assert_eq!(buf, before);
    }

    #[test]
    fn blur_spreads_a_point() {
        let (w, h) = (11, 11);
        let mut buf = vec![0u8; w * h * 4];
        let c = (5 * w + 5) * 4;
        buf[c..c + 4].copy_from_slice(&[255, 255, 255, 255]);
        let mut tmp = Vec::new();
        box_blur(&mut buf, w, h, 1, 1, &mut tmp);
        let n = (5 * w + 6) * 4;
        assert!(buf[n] > 0 && buf[n] < 255);
        assert!(buf[c] < 255);
    }

    #[test]
    fn resize_identity_and_gradient() {
        let (w, h) = (4, 3);
        let mut src = vec![0u8; w * h * 4];
        for (i, p) in src.chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(&[i as u8 * 10, 0, 0, 255]);
        }
        let mut dst = vec![0u8; w * h * 4];
        resize_bilinear(&src, w, h, &mut dst, w, h);
        assert_eq!(dst, src);

        // Upscale a 2-px horizontal ramp; values must be monotonic.
        let src = [0u8, 0, 0, 255, 200, 0, 0, 255];
        let mut dst = vec![0u8; 8 * 4];
        resize_bilinear(&src, 2, 1, &mut dst, 8, 1);
        let bs: Vec<u8> = dst.chunks(4).map(|p| p[0]).collect();
        assert!(bs.windows(2).all(|w| w[0] <= w[1]), "{bs:?}");
        assert_eq!(bs[0], 0);
        assert_eq!(bs[7], 200);
    }

    #[test]
    fn glow_is_strong_at_edges_clear_in_middle() {
        let (w, h) = (100, 60);
        let mut buf = vec![0u8; w * h * 4];
        fill_glow(&mut buf, w, h, (255, 0, 0));
        let a = |x: usize, y: usize| buf[(y * w + x) * 4 + 3];
        assert!(a(0, 30) > 200);
        assert_eq!(a(50, 30), 0);
        // premultiplied: red channel never exceeds alpha
        assert!(buf.chunks(4).all(|p| p[2] <= p[3]));
    }
}
