//! All sheets, the line and the dates from one place, drawn into memory.

use backups_depth::{BEHIND, Canvas, Color, Rect, Stage, Tint, fade, leaving};
use cosmic::Theme;

use super::easel::{Easel, LABEL};

/// Between the front sheet and the line, and between the line and its dates.
const GAP: f32 = 22.0;
/// Dates closer than this above one another are left out.
const LABEL_APART: f32 = 22.0;
/// The front line of text starts above the lower end of the sheets.
const LINE_UP: f32 = 16.0;

#[derive(Clone, Copy)]
pub struct Colors {
    back: Color,
    on: Color,
    accent: Color,
    /// The radius of a sheet's corners.
    round: f32,
}

impl Colors {
    pub fn of(theme: &Theme) -> Colors {
        let cosmic = theme.cosmic();
        let bytes = |c: cosmic::iced::Color| -> Color {
            let [r, g, b, _] = c.into_rgba8();
            [r, g, b, 255]
        };
        Colors {
            // A see-through window shows through between the sheets too, and they fade into it.
            back: if theme.transparent {
                [0; 4]
            } else {
                bytes(cosmic.bg_color().into())
            },
            on: bytes(cosmic.on_bg_color().into()),
            accent: bytes(cosmic.accent_color().into()),
            round: cosmic.corner_radii.radius_s[0],
        }
    }

    pub fn see_through(&self) -> bool {
        self.back[3] == 0
    }
}

pub struct View {
    pub stage: Stage,
    pub pixels: (u32, u32),
    pub scale: f32,
    /// The scale the pictures were made for.
    pub picture_scale: f32,
    pub position: f32,
    pub target: usize,
    pub count: usize,
    pub colors: Colors,
}

impl View {
    /// Draws it, and says where the dates are, with the numbers of their sheets.
    pub fn compose(&self, canvas: &mut Canvas, easel: &Easel) -> Vec<(Rect, usize)> {
        let View {
            stage,
            pixels: size,
            scale,
            picture_scale,
            position,
            target,
            count,
            colors:
                Colors {
                    back,
                    on,
                    accent,
                    round,
                },
        } = *self;
        let mut dates = Vec::new();
        canvas.clear(size.0 as usize, size.1 as usize, back);
        let Some(blank) = easel.blank() else {
            return dates;
        };
        let big = |r: Rect| Rect {
            x: r.x * scale,
            y: r.y * scale,
            width: r.width * scale,
            height: r.height * scale,
        };
        let edge = scale / picture_scale;
        // A picture has an edge of one of its own pixels around the sheet.
        let framed = |depth: f32| big(stage.card(depth)).grow(edge * Stage::scale(depth));
        let round = round * scale + 2.0;
        let first = (position.ceil().max(0.0) as usize).min(count);
        let last = (position.floor() as usize + BEHIND + 1).min(count);

        let base = (stage.front.right() + GAP, stage.front.bottom() - LINE_UP);
        let on_line = |depth: f32| {
            let (x, y) = stage.point(base, depth);
            (x * scale, y * scale)
        };
        // The line first: the sheet that leaves passes over it.
        let end = (count.saturating_sub(1)) as f32 - position;
        let mut depth = (-position).max(-1.0);
        while depth < end.min(BEHIND as f32) {
            let next = (depth.floor() + 1.0).min(end);
            let left = 1.0 - fade(depth);
            let thick = 2.0 * scale * Stage::scale(depth);
            canvas.line(on_line(depth), on_line(next), thick, on, 0.45 * left);
            depth = next;
        }

        for n in (first..last).rev() {
            let depth = n as f32 - position;
            let picture = easel.picture(n);
            let sheet = picture.as_ref().map_or(&blank, |p| &p.sheet);
            let tint = Tint::new(back, fade(depth), 1.0);
            let to = framed(depth);
            if n == first {
                canvas.draw(sheet, to, tint);
            } else {
                let front = framed(depth - 1.0);
                canvas.draw_behind(sheet, to, front, round * Stage::scale(depth - 1.0), tint);
            }
        }

        let mut above = f32::INFINITY;
        let mut day = i64::MIN;
        for n in position.floor() as usize..last {
            let depth = n as f32 - position;
            let left = (1.0 - fade(depth)) * leaving(depth.min(0.0));
            let (x, y) = on_line(depth);
            let half = 5.0 * scale * Stage::scale(depth);
            let color = if n == target { accent } else { on };
            canvas.line((x - half, y), (x + half, y), 2.0 * scale, color, left);
            let Some(painted) = easel.picture(n) else {
                continue;
            };
            // A day is written once, at its newest sheet.
            let new = painted.day != day;
            if !new || above - y < LABEL_APART * scale {
                continue;
            }
            day = painted.day;
            above = y;
            // Dates stay readable longer than the sheets.
            let part = (fade(depth) * 0.75).min(0.6);
            let gone = fade(depth) >= 0.97;
            if gone {
                break;
            }
            let label = Rect {
                x: (x + 12.0 * scale).round(),
                y: y - LABEL.1 * scale / 2.0,
                width: LABEL.0 * scale,
                height: LABEL.1 * scale,
            };
            let tint = Tint::new(back, part, leaving(depth.min(0.0)));
            canvas.draw(&painted.label, label.grow(edge), tint);
            dates.push((
                Rect {
                    x: label.x / scale,
                    y: label.y / scale,
                    width: LABEL.0,
                    height: LABEL.1,
                },
                n,
            ));
        }

        // The one that passes the viewer, over everything.
        if first > 0 && (first as f32) > position {
            let n = first - 1;
            let depth = n as f32 - position;
            let picture = easel.picture(n);
            let sheet = picture.as_ref().map_or(&blank, |p| &p.sheet);
            canvas.draw(sheet, framed(depth), Tint::new(back, 0.0, leaving(depth)));
        }
        dates
    }
}
