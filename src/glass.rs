//! The look of the coffee button: clear glass that bends the colours behind it at its edges.

pub const HEIGHT: i32 = 46;

/// A pill in a `w` by `h` picture, with room for its shadow. Pixels are red, green, blue and coverage, and the
/// colours are already multiplied by the coverage. `scale` is the number of pixels for each unit of size.
pub fn pill(w: usize, h: usize, scale: f32, dark: bool, hot: bool, pressed: bool) -> Vec<[u8; 4]> {
    const EDGE: f32 = 4.0;
    let wide = w as f32 / scale;
    let r = h as f32 / scale / 2.0 - EDGE - 1.0;
    let mid = EDGE - 1.0 + r;
    // The distance to the edge, below zero inside, and the way to it.
    let edge = |x: f32, y: f32| {
        let (dx, dy) = (x - x.clamp(EDGE + r, (wide - EDGE - r).max(EDGE + r)), y - mid);
        let l = dx.hypot(dy) + 1e-6;
        (l - r, dx / l, dy / l)
    };
    let bell = |v: f32| (-v * v).exp();
    // Rust and amber lights behind the glass: place, spread, strength and colour.
    let lights = [
        ([0.02, 0.7, 0.30, 1.2, 0.95], [0.98, 0.36, 0.10]), ([0.42, -1.0, 0.30, 0.9, 0.85], [1.0, 0.72, 0.20]),
        ([0.70, 1.1, 0.26, 0.9, 0.70], [1.0, 0.52, 0.30]), ([1.0, -0.2, 0.20, 1.3, 0.85], [0.93, 0.30, 0.16]),
    ];
    let behind = |x: f32, y: f32, c: usize| {
        let (u, v) = ((x - EDGE) / (wide - 2.0 * EDGE), (y - mid) / r);
        lights.iter().fold(if dark { [0.115, 0.115, 0.13] } else { [0.99, 0.985, 0.98] }[c], |under, ([cx, cy, sx, sy, a], color)| {
            let a = (a * if dark { 0.62 } else { 0.60 } * if hot { 1.25 } else { 1.0 } * bell((u - cx) / sx) * bell((v - cy) / sy)).min(1.0);
            under + (color[c] - under) * a
        })
    };
    let pick = |on_dark: f32, on_light: f32| if dark { on_dark } else { on_light };
    (0..w * h).map(|i| {
        let (x, y) = (((i % w) as f32 + 0.5) / scale, ((i / w) as f32 + 0.5) / scale);
        let (d, nx, ny) = edge(x, y);
        let shadow = (1.0 - edge(x, y - 1.2).0 / 5.0).clamp(0.0, 1.0).powi(3) * if pressed { 0.0 } else { pick(0.60, 0.20) };
        let cover = (0.5 - d * scale).clamp(0.0, 1.0);
        let alpha = cover + (1.0 - cover) * shadow;
        let near = (1.0 + d / 12.0).clamp(0.0, 1.0);
        let light = nx * -0.45 + ny * -0.89;
        let rim = bell((d + 1.1) / 0.75) * (0.16 + 0.84 * light.abs().powf(2.2) * if light > 0.0 { 1.0 } else { 0.6 }) * pick(0.75, 1.0);
        let above = (-(y - mid) / r).clamp(0.0, 1.0).powf(1.5) * (-d / 5.0).clamp(0.0, 1.0) * pick(0.10, 0.28);
        let channel = |c: usize| {
            // Each colour bends a little differently, as in real glass.
            let bend = near.powf(2.5) * [15.0, 18.0, 21.0][c];
            let mut v = behind(x - nx * bend, y - ny * bend, c);
            for (to, a) in [(1.0, near * near * pick(0.10, 0.30)), (1.0, above), (1.0, rim), (0.0, bell((d + 3.2) / 1.3) * (-light).max(0.0) * pick(0.16, 0.05)), (0.0, if pressed { 0.08 } else { 0.0 })] {
                v += (to - v) * a.clamp(0.0, 1.0);
            }
            (v * cover * 255.0 + 0.5) as u8
        };
        [channel(0), channel(1), channel(2), (alpha * 255.0 + 0.5) as u8]
    }).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn is_clear_around_and_solid_inside() {
        let (w, h) = (240, 69);
        for dark in [false, true] {
            let p = super::pill(w, h, 1.5, dark, false, false);
            assert_eq!((p.len(), p[0][3], p[h / 2 * w + w / 2][3]), (w * h, 0, 255));
            assert!(p.iter().all(|c| c[0] <= c[3] && c[1] <= c[3] && c[2] <= c[3]));
        }
    }
}
