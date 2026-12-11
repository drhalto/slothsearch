//! Apply annotations to the BGRA bitmap used for display, copying, OCR and export.
#[derive(Clone, Copy, PartialEq, Default)]
pub enum Mark {
    #[default]
    Drag,
    Arrow,
    Box,
    Highlight,
    Redact,
}
impl Mark {
    pub fn name(self) -> &'static str {
        match self {
            Self::Drag => "Drag PNG",
            Self::Arrow => "Arrow",
            Self::Box => "Rectangle",
            Self::Highlight => "Highlight",
            Self::Redact => "Redact permanently",
        }
    }
}
pub fn draw(pixels: &mut [u8], width: i32, height: i32, mode: Mark, a: (i32, i32), b: (i32, i32)) {
    let (x, y) = (a.0.min(b.0), a.1.min(b.1));
    let (r, d) = (a.0.max(b.0), a.1.max(b.1));
    let mut put = |i: i32, j: i32, color: [u8; 4]| {
        if i >= 0 && i < width && j >= 0 && j < height {
            let offset = ((j * width + i) * 4) as usize;
            let px = &mut pixels[offset..offset + 4];
            if mode == Mark::Highlight {
                for k in 0..3 {
                    px[k] = ((px[k] as u16 + color[k] as u16) / 2) as u8;
                }
            } else {
                px.copy_from_slice(&color);
            }
        }
    };
    let ink = [72, 82, 255, 255];
    if mode == Mark::Arrow {
        let mut line = |p: (i32, i32), q: (i32, i32)| {
            let (dx, dy) = (q.0 - p.0, q.1 - p.1);
            let steps = dx.abs().max(dy.abs()).max(1);
            for n in 0..=steps {
                for i in -1..=1 {
                    for j in -1..=1 {
                        put(
                            p.0 + (dx as f32 * n as f32 / steps as f32).round() as i32 + i,
                            p.1 + (dy as f32 * n as f32 / steps as f32).round() as i32 + j,
                            ink,
                        );
                    }
                }
            }
        };
        line(a, b);
        let theta = ((a.1 - b.1) as f32).atan2((a.0 - b.0) as f32);
        for angle in [theta - 0.55, theta + 0.55] {
            line(b, (b.0 + (angle.cos() * 16.) as i32, b.1 + (angle.sin() * 16.) as i32));
        }
        return;
    }
    for j in y..=d {
        for i in x..=r {
            match mode {
                Mark::Redact => put(i, j, [0, 0, 0, 255]),
                Mark::Highlight => put(i, j, [0, 224, 255, 255]),
                Mark::Box if i - x < 3 || r - i < 3 || j - y < 3 || d - j < 3 => put(i, j, ink),
                _ => {}
            }
        }
    }
}

#[test]
fn redaction_overwrites_every_channel() {
    let mut pix = [137; 100];
    draw(&mut pix, 5, 5, Mark::Redact, (3, 3), (1, 1));
    assert_eq!(pix[..4], [137; 4]);
    for y in 1..=3 {
        for x in 1..=3 {
            let i = (y * 5 + x) * 4;
            assert_eq!(pix[i..i + 4], [0, 0, 0, 255]);
        }
    }
}
