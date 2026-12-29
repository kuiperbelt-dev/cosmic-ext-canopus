//! Drawing cards into memory. Pixels are RGBA bytes, multiplied by their alpha.

use crate::Rect;

pub type Color = [u8; 4];

/// A picture with smaller copies, each half as wide and high as the one before, so that a distant card does not shimmer.
/// A picture without its largest copies is still drawn at the size of the whole.
#[derive(Clone, Debug)]
pub struct Picture {
    width: u32,
    height: u32,
    levels: Vec<Level>,
}

#[derive(Clone, Debug)]
struct Level {
    /// How many times it was halved.
    halved: u32,
    width: usize,
    height: usize,
    pixels: Vec<u32>,
}

const COPIES: u32 = 2;
/// The two channels of a pixel that are worked on at once.
const PAIR: u32 = 0x00ff_00ff;

/// `a` with `part` of 256 of the way to `b`.
#[inline(always)]
fn mix(a: u32, b: u32, part: u32) -> u32 {
    let rest = 256 - part;
    let low = ((a & PAIR) * rest + (b & PAIR) * part + 0x0080_0080) >> 8 & PAIR;
    let high = ((a >> 8 & PAIR) * rest + (b >> 8 & PAIR) * part + 0x0080_0080) & !PAIR;
    low | high
}

/// `over` on top of `under`, of which it hides `alpha` of 255.
#[inline(always)]
fn cover(under: u32, over: u32, alpha: u32) -> u32 {
    if alpha == 255 {
        return over;
    }
    // 0..=255 to 0..=256, so that nothing on top leaves what is below as it is.
    let rest = 255 - alpha;
    let rest = rest + (rest >> 7);
    let low = ((under & PAIR) * rest + 0x0080_0080) >> 8 & PAIR;
    let high = ((under >> 8 & PAIR) * rest + 0x0080_0080) & !PAIR;
    over.wrapping_add(low | high)
}

fn packed(color: Color) -> u32 {
    u32::from_le_bytes(color)
}

impl Picture {
    /// From rows of pixels. `None` when their number does not fit the size.
    pub fn new(width: u32, height: u32, bytes: &[u8]) -> Option<Picture> {
        let (w, h) = (width as usize, height as usize);
        if w == 0 || h == 0 || bytes.len() != w * h * 4 {
            return None;
        }
        let pixels = bytes
            .chunks_exact(4)
            .map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]]))
            .collect();
        let mut levels = vec![Level {
            halved: 0,
            width: w,
            height: h,
            pixels,
        }];
        for _ in 0..COPIES {
            levels.push(levels[levels.len() - 1].half());
        }
        Some(Picture {
            width,
            height,
            levels,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn bytes(&self) -> usize {
        self.levels.iter().map(|l| l.pixels.len() * 4).sum()
    }

    pub fn is_whole(&self) -> bool {
        self.levels[0].halved == 0
    }

    /// Gives up the full-size copy.
    pub fn without_full_size(&self) -> Picture {
        Picture {
            width: self.width,
            height: self.height,
            levels: self
                .levels
                .iter()
                .filter(|l| l.halved > 0)
                .cloned()
                .collect(),
        }
    }

    /// The smallest copy that is not smaller than the picture is drawn, or the largest there is.
    fn level(&self, scale: f32) -> &Level {
        self.levels
            .iter()
            .rev()
            .find(|l| 1.0 / (1u32 << l.halved) as f32 >= scale * 0.9)
            .unwrap_or(&self.levels[0])
    }
}

impl Level {
    fn half(&self) -> Level {
        let (w, h) = (self.width.div_ceil(2), self.height.div_ceil(2));
        let at = |x: usize, y: usize| {
            self.pixels[y.min(self.height - 1) * self.width + x.min(self.width - 1)]
        };
        let mut pixels = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let (x, y) = (x * 2, y * 2);
                let four = [at(x, y), at(x + 1, y), at(x, y + 1), at(x + 1, y + 1)];
                let sum = |shift: u32| {
                    ((four.iter().map(|p| p >> shift & 0xff).sum::<u32>() + 2) / 4) << shift
                };
                pixels.push(sum(0) | sum(8) | sum(16) | sum(24));
            }
        }
        Level {
            halved: self.halved + 1,
            width: w,
            height: h,
            pixels,
        }
    }
}

/// How a picture is changed on the way to the screen: `part` of 256 toward `color`, then `opacity` of 256.
#[derive(Clone, Copy, Debug)]
pub struct Tint {
    pub color: Color,
    pub part: u32,
    pub opacity: u32,
}

impl Tint {
    pub fn new(color: Color, part: f32, opacity: f32) -> Tint {
        let of_256 = |v: f32| (v.clamp(0.0, 1.0) * 256.0).round() as u32;
        Tint {
            color,
            part: of_256(part),
            opacity: of_256(opacity),
        }
    }
}

pub struct Canvas {
    width: usize,
    height: usize,
    pixels: Vec<u32>,
}

/// The whole pixels from `from` to `to`, within 0 and `end`.
fn span(from: f32, to: f32, end: usize) -> std::ops::Range<usize> {
    let from = (from.floor().max(0.0) as usize).min(end);
    let to = (to.ceil().max(0.0) as usize).min(end);
    from..to.max(from)
}

impl Canvas {
    pub fn new(width: usize, height: usize, color: Color) -> Canvas {
        Canvas {
            width,
            height,
            pixels: vec![packed(color); width * height],
        }
    }

    /// One color all over, for the next picture in the same memory.
    pub fn clear(&mut self, width: usize, height: usize, color: Color) {
        (self.width, self.height) = (width, height);
        self.pixels.clear();
        self.pixels.resize(width * height, packed(color));
    }

    /// Writes the pixels as blue, green, red, alpha, the order shared-memory buffers of Wayland have. `to` holds four
    /// bytes for each pixel; what does not fit is left out.
    pub fn write_bgra(&self, to: &mut [u8]) {
        for (pixel, to) in self.pixels.iter().zip(to.chunks_exact_mut(4)) {
            let swapped = pixel & 0xff00_ff00 | (pixel & 0xff) << 16 | pixel >> 16 & 0xff;
            to.copy_from_slice(&swapped.to_le_bytes());
        }
    }

    /// Red, green, blue, alpha, with the colors no longer multiplied by it.
    pub fn into_straight_bytes(self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.pixels.len() * 4);
        for pixel in &self.pixels {
            let [r, g, b, a] = pixel.to_le_bytes();
            let straight = |c: u8| match a {
                0 | 255 => c,
                _ => ((u32::from(c) * 255 + u32::from(a) / 2) / u32::from(a)).min(255) as u8,
            };
            bytes.extend([straight(r), straight(g), straight(b), a]);
        }
        bytes
    }

    pub fn pixel(&self, x: usize, y: usize) -> Color {
        self.pixels[y * self.width + x].to_le_bytes()
    }

    /// Draws all of `picture` into `to`.
    pub fn draw(&mut self, picture: &Picture, to: Rect, tint: Tint) {
        let (columns, rows) = (
            span(to.x, to.right(), self.width),
            span(to.y, to.bottom(), self.height),
        );
        self.part(picture, to, tint, columns, rows);
    }

    /// Draws what looks out at the top and the right of `front`, a card that is drawn later. `round` is as far as that
    /// card's corners let something through.
    pub fn draw_behind(
        &mut self,
        picture: &Picture,
        to: Rect,
        front: Rect,
        round: f32,
        tint: Tint,
    ) {
        let columns = span(to.x, to.right(), self.width);
        let rows = span(to.y, to.bottom(), self.height);
        let seam = span(to.y, (front.y + round).min(to.bottom()), self.height);
        let side = span((front.right() - round).max(to.x), to.right(), self.width);
        self.part(picture, to, tint, columns, seam.clone());
        self.part(picture, to, tint, side, seam.end..rows.end.max(seam.end));
    }

    fn part(
        &mut self,
        picture: &Picture,
        to: Rect,
        tint: Tint,
        columns: std::ops::Range<usize>,
        rows: std::ops::Range<usize>,
    ) {
        if columns.is_empty() || to.width <= 0.0 || to.height <= 0.0 || tint.opacity == 0 {
            return;
        }
        let level = picture.level(to.width / picture.width as f32);
        // A halved copy of an odd size reaches half a pixel past the picture.
        let shrunk = (1u32 << level.halved) as f32;
        let step_x = picture.width as f32 / shrunk / to.width;
        let step_y = picture.height as f32 / shrunk / to.height;
        let color = packed(tint.color);
        let last_x = level.width as i64 * 256 - 256;
        let step = (step_x as f64 * 65536.0).round() as i64;
        let start = ((columns.start as f64 + 0.5 - to.x as f64) * step_x as f64 - 0.5) * 65536.0;
        for y in rows {
            let v = ((y as f32 + 0.5 - to.y) * step_y - 0.5).clamp(0.0, level.height as f32 - 1.0);
            let (top, down) = (v as usize, (v.fract() * 256.0) as u32);
            let below = (top + 1).min(level.height - 1);
            let upper = &level.pixels[top * level.width..][..level.width];
            let lower = &level.pixels[below * level.width..][..level.width];
            let line = &mut self.pixels[y * self.width..][columns.clone()];
            let mut u = start.round() as i64;
            for pixel in line {
                let at = (u >> 8).clamp(0, last_x);
                u += step;
                let (left, across) = ((at >> 8) as usize, (at & 255) as u32);
                let right = (left + 1).min(level.width - 1);
                let mut p = mix(
                    mix(upper[left], upper[right], across),
                    mix(lower[left], lower[right], across),
                    down,
                );
                // A card that fades into nothing still hides what is behind it.
                let mut alpha = p >> 24;
                if tint.part > 0 {
                    let toward = if alpha == 255 {
                        color
                    } else {
                        mix(0, color, alpha + (alpha >> 7))
                    };
                    p = mix(p, toward, tint.part);
                }
                if tint.opacity < 256 {
                    p = mix(0, p, tint.opacity);
                    alpha = p >> 24;
                }
                *pixel = cover(*pixel, p, alpha);
            }
        }
    }

    /// A line with soft edges.
    pub fn line(
        &mut self,
        from: (f32, f32),
        to: (f32, f32),
        thick: f32,
        color: Color,
        opacity: f32,
    ) {
        let half = thick / 2.0;
        let (dx, dy) = (to.0 - from.0, to.1 - from.1);
        let long = dx * dx + dy * dy;
        let rows = span(
            from.1.min(to.1) - half - 1.0,
            from.1.max(to.1) + half + 1.0,
            self.height,
        );
        for y in rows {
            let middle = y as f32 + 0.5;
            // The part of the line this row can touch, so that a long slanted line costs no more than its length.
            let (mut a, mut b) = (0.0f32, 1.0f32);
            if dy.abs() > 0.01 {
                let reach = half + 1.5;
                let (p, q) = (
                    (middle - reach - from.1) / dy,
                    (middle + reach - from.1) / dy,
                );
                (a, b) = (p.min(q).clamp(0.0, 1.0), p.max(q).clamp(0.0, 1.0));
            }
            let (p, q) = (from.0 + dx * a, from.0 + dx * b);
            for x in span(p.min(q) - half - 1.5, p.max(q) + half + 1.5, self.width) {
                let (px, py) = (x as f32 + 0.5 - from.0, middle - from.1);
                let along = if long > 0.0 {
                    ((px * dx + py * dy) / long).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let away = (px - dx * along).hypot(py - dy * along);
                let part = (half + 0.5 - away).clamp(0.0, 1.0) * opacity;
                if part > 0.0 {
                    let pixel = &mut self.pixels[y * self.width + x];
                    let over = mix(0, packed(color), (part * 256.0).round() as u32);
                    *pixel = cover(*pixel, over, over >> 24);
                }
            }
        }
    }
}
