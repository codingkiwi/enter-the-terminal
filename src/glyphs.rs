//! Box-drawing and block characters drawn as rectangles instead of font
//! glyphs, so lines and solid areas join across cells without seams.

/// Arms of each character in U+2500..=U+257F as "up right down left":
/// 0 = none, 1 = light, 2 = heavy. "----" leaves the character to the font
/// (dashed, double-line and diagonal forms).
#[rustfmt::skip]
const BOX: [&str; 128] = [
    "0101", "0202", "1010", "2020", "----", "----", "----", "----", "----", "----", "----", "----", "0110", "0210", "0120", "0220",
    "0011", "0012", "0021", "0022", "1100", "1200", "2100", "2200", "1001", "1002", "2001", "2002", "1110", "1210", "2110", "1120",
    "2120", "2210", "1220", "2220", "1011", "1012", "2011", "1021", "2021", "2012", "1022", "2022", "0111", "0112", "0211", "0212",
    "0121", "0122", "0221", "0222", "1101", "1102", "1201", "1202", "2101", "2102", "2201", "2202", "1111", "1112", "1211", "1212",
    "2111", "1121", "2121", "2112", "2211", "1122", "1221", "2212", "1222", "2122", "2221", "2222", "----", "----", "----", "----",
    "----", "----", "----", "----", "----", "----", "----", "----", "----", "----", "----", "----", "----", "----", "----", "----",
    "----", "----", "----", "----", "----", "----", "----", "----", "----", "----", "----", "----", "----", "0110", "0011", "1001",
    "1100", "----", "----", "----", "0001", "1000", "0100", "0010", "0002", "2000", "0200", "0020", "0201", "1020", "0102", "2010",
];

fn box_arms(c: char) -> Option<[u8; 4]> {
    let index = (c as u32).checked_sub(0x2500)? as usize;
    let arms = BOX.get(index)?.as_bytes();
    if arms[0] == b'-' {
        return None;
    }
    Some([arms[0] - b'0', arms[1] - b'0', arms[2] - b'0', arms[3] - b'0'])
}

/// True when `draw` handles this character.
pub fn is_builtin(c: char) -> bool {
    matches!(c, '\u{2580}'..='\u{259F}') || box_arms(c).is_some()
}

/// Emits `(x0, y0, x1, y1, coverage)` rectangles for a character in the cell
/// `x0..x1` by `y0..y1`. `light` is the thin line thickness in pixels.
/// Coverage below 1 is used by the shade characters.
pub fn draw(
    c: char,
    [x0, y0, x1, y1]: [f32; 4],
    light: f32,
    mut emit: impl FnMut(f32, f32, f32, f32, f32),
) {
    let (w, h) = (x1 - x0, y1 - y0);

    if let Some([up, right, down, left]) = box_arms(c) {
        let thickness = |weight: u8| match weight {
            0 => 0.0,
            1 => light,
            _ => (light * 2.0).max(light + 1.0),
        };
        let (tu, tr, td, tl) = (thickness(up), thickness(right), thickness(down), thickness(left));
        // Widest stroke on each axis; arms run through it so corners are square.
        let vertical = tu.max(td);
        let horizontal = tl.max(tr);
        let x_start = |t: f32| (x0 + (w - t) / 2.0).round();
        let y_start = |t: f32| (y0 + (h - t) / 2.0).round();
        let x_mid = (x0 + w / 2.0).round();
        let y_mid = (y0 + h / 2.0).round();

        if up > 0 {
            let end = if horizontal > 0.0 { y_start(horizontal) + horizontal } else { y_mid };
            emit(x_start(tu), y0, x_start(tu) + tu, end, 1.0);
        }
        if down > 0 {
            let start = if horizontal > 0.0 { y_start(horizontal) } else { y_mid };
            emit(x_start(td), start, x_start(td) + td, y1, 1.0);
        }
        if left > 0 {
            let end = if vertical > 0.0 { x_start(vertical) + vertical } else { x_mid };
            emit(x0, y_start(tl), end, y_start(tl) + tl, 1.0);
        }
        if right > 0 {
            let start = if vertical > 0.0 { x_start(vertical) } else { x_mid };
            emit(start, y_start(tr), x1, y_start(tr) + tr, 1.0);
        }
        return;
    }

    // Block elements. Edges at eighths of the cell, snapped to pixels.
    let ex = |eighths: u32| (x0 + w * eighths as f32 / 8.0).round();
    let ey = |eighths: u32| (y0 + h * eighths as f32 / 8.0).round();
    let code = c as u32;
    match code {
        0x2580 => emit(x0, y0, x1, ey(4), 1.0),
        0x2581..=0x2588 => emit(x0, ey(8 - (code - 0x2580)), x1, y1, 1.0),
        0x2589..=0x258F => emit(x0, y0, ex(0x2590 - code), y1, 1.0),
        0x2590 => emit(ex(4), y0, x1, y1, 1.0),
        0x2591 => emit(x0, y0, x1, y1, 0.25),
        0x2592 => emit(x0, y0, x1, y1, 0.5),
        0x2593 => emit(x0, y0, x1, y1, 0.75),
        0x2594 => emit(x0, y0, x1, ey(1), 1.0),
        0x2595 => emit(ex(7), y0, x1, y1, 1.0),
        0x2596..=0x259F => {
            // Quadrants as bits: upper-left 1, upper-right 2, lower-left 4, lower-right 8.
            const QUADRANTS: [u8; 10] = [4, 8, 1, 1 | 4 | 8, 1 | 8, 1 | 2 | 4, 1 | 2 | 8, 2, 2 | 4, 2 | 4 | 8];
            let bits = QUADRANTS[(code - 0x2596) as usize];
            let (mx, my) = (ex(4), ey(4));
            if bits & 1 != 0 {
                emit(x0, y0, mx, my, 1.0);
            }
            if bits & 2 != 0 {
                emit(mx, y0, x1, my, 1.0);
            }
            if bits & 4 != 0 {
                emit(x0, my, mx, y1, 1.0);
            }
            if bits & 8 != 0 {
                emit(mx, my, x1, y1, 1.0);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rects(c: char) -> Vec<(f32, f32, f32, f32, f32)> {
        let mut out = Vec::new();
        draw(c, [0.0, 0.0, 10.0, 20.0], 1.0, |x0, y0, x1, y1, a| out.push((x0, y0, x1, y1, a)));
        out
    }

    #[test]
    fn lines_reach_the_cell_edges_so_neighbours_join() {
        let horizontal = rects('─');
        assert!(horizontal.iter().any(|r| r.0 == 0.0));
        assert!(horizontal.iter().any(|r| r.2 == 10.0));
        let vertical = rects('│');
        assert!(vertical.iter().any(|r| r.1 == 0.0));
        assert!(vertical.iter().any(|r| r.3 == 20.0));
    }

    #[test]
    fn corner_only_touches_its_two_edges() {
        // ┌ goes right and down: nothing reaches the top or left edge.
        let corner = rects('┌');
        assert_eq!(corner.len(), 2);
        assert!(corner.iter().all(|r| r.0 > 0.0 && r.1 > 0.0));
        assert!(corner.iter().any(|r| r.2 == 10.0));
        assert!(corner.iter().any(|r| r.3 == 20.0));
    }

    #[test]
    fn blocks_cover_the_expected_part_of_the_cell() {
        assert_eq!(rects('█'), [(0.0, 0.0, 10.0, 20.0, 1.0)]);
        assert_eq!(rects('▀'), [(0.0, 0.0, 10.0, 10.0, 1.0)]);
        assert_eq!(rects('▄'), [(0.0, 10.0, 10.0, 20.0, 1.0)]);
        assert_eq!(rects('▌'), [(0.0, 0.0, 5.0, 20.0, 1.0)]);
        assert_eq!(rects('▐'), [(5.0, 0.0, 10.0, 20.0, 1.0)]);
        assert_eq!(rects('▒'), [(0.0, 0.0, 10.0, 20.0, 0.5)]);
    }

    #[test]
    fn font_keeps_the_characters_we_do_not_draw() {
        for c in ['═', '║', '╔', '┄', '╱', 'a', ' '] {
            assert!(!is_builtin(c), "{c}");
        }
        for c in ['─', '┼', '╭', '╯', '▁', '▟'] {
            assert!(is_builtin(c), "{c}");
        }
    }
}
