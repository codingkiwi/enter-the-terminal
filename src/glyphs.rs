//! Box-drawing and block characters drawn as rectangles instead of font
//! glyphs, so lines and solid areas join across cells without seams.

/// Arms of each character in U+2500..=U+257F as "up right down left":
/// 0 = none, 1 = light, 2 = heavy. "----" marks the dashed, double-line and
/// diagonal forms, which `draw_special` handles (as it does the rounded corners).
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

/// True when `draw` handles this character: all box-drawing and block elements.
pub fn is_builtin(c: char) -> bool {
    matches!(c, '\u{2500}'..='\u{259F}')
}

/// Arms of the double-line characters U+2550..=U+256C as "up right down
/// left": 0 = none, 1 = single, 2 = double.
#[rustfmt::skip]
const DOUBLE: [&[u8; 4]; 29] = [
    b"0202", b"2020", b"0210", b"0120", b"0220", b"0012", b"0021", b"0022", b"1200", b"2100",
    b"2200", b"1002", b"2001", b"2002", b"1210", b"2120", b"2220", b"1012", b"2021", b"2022",
    b"0212", b"0121", b"0222", b"1202", b"2101", b"2202", b"1212", b"2121", b"2222",
];

type Emit<'a> = &'a mut dyn FnMut(f32, f32, f32, f32, f32);

/// Draws the dashed, double-line, rounded and diagonal characters. Returns
/// false for any other character.
fn draw_special(c: char, cell: [f32; 4], light: f32, emit: Emit) -> bool {
    let code = c as u32;
    match code {
        0x2504..=0x250B => {
            let i = code - 0x2504;
            dashes(cell, light, if i < 4 { 3 } else { 4 }, i % 4 >= 2, i % 2 == 1, emit);
        }
        0x254C..=0x254F => {
            let i = code - 0x254C;
            dashes(cell, light, 2, i >= 2, i % 2 == 1, emit);
        }
        0x2550..=0x256C => double_lines(DOUBLE[(code - 0x2550) as usize], cell, light, emit),
        0x256D..=0x2570 => {
            // Which way the corner opens: right or left, down or up.
            const TURNS: [(f32, f32); 4] = [(1.0, 1.0), (-1.0, 1.0), (-1.0, -1.0), (1.0, -1.0)];
            let (dx, dy) = TURNS[(code - 0x256D) as usize];
            rounded_corner(cell, light, dx, dy, emit);
        }
        0x2571..=0x2573 => diagonals(cell, light, code != 0x2572, code != 0x2571, emit),
        _ => return false,
    }
    true
}

fn heavy(light: f32) -> f32 {
    (light * 2.0).max(light + 1.0)
}

/// A line broken into `count` dashes. Gaps are split between the two ends
/// of each dash, so the pattern continues evenly into the next cell.
fn dashes([x0, y0, x1, y1]: [f32; 4], light: f32, count: u32, vertical: bool, thick: bool, emit: Emit) {
    let t = if thick { heavy(light) } else { light };
    let (start, length) = if vertical { (y0, y1 - y0) } else { (x0, x1 - x0) };
    let slot = length / count as f32;
    let gap = (slot * 0.35).round().max(1.0);
    for i in 0..count {
        let a = (start + slot * i as f32 + gap / 2.0).round();
        let b = (start + slot * (i + 1) as f32 - gap / 2.0).round().max(a + 1.0);
        if vertical {
            let x = (x0 + (x1 - x0 - t) / 2.0).round();
            emit(x, a, x + t, b, 1.0);
        } else {
            let y = (y0 + (y1 - y0 - t) / 2.0).round();
            emit(a, y, b, y + t, 1.0);
        }
    }
}

/// Double lines, and their joins with single lines. The shape is built as a
/// pixel mask: each double arm is a thick band with its middle hollowed
/// out, then single arms are added on top.
fn double_lines(arms: &[u8; 4], [x0, y0, x1, y1]: [f32; 4], light: f32, emit: Emit) {
    let (w, h) = ((x1 - x0).round() as i32, (y1 - y0).round() as i32);
    if w <= 0 || h <= 0 {
        return;
    }
    let t = (light.round() as i32).max(1);
    // Across the middle of each axis: outer line, hollow, outer line, each
    // `t` thick. The hollow sits where a single line would.
    let bands = |length: i32| {
        let mid = ((length - t) as f32 / 2.0).round() as i32;
        [mid - t, mid, mid + t, mid + 2 * t]
    };
    let (bx, by) = (bands(w), bands(h));
    let weight = |arm: usize| arms[arm] - b'0';

    // How far an arm reaches in from its edge: up to the hollow, across the
    // hollow, or across both lines.
    #[derive(Clone, Copy)]
    enum Reach {
        Near,
        Mid,
        Far,
    }
    let mut mask = vec![false; (w * h) as usize];
    let mut paint = |arm: usize, reach: Reach, wide: bool, value: bool| {
        // Arms 0 and 2 run along y, 1 and 3 along x; 0 and 3 start at the low edge.
        let (along, across, length) = if arm % 2 == 0 { (by, bx, h) } else { (bx, by, w) };
        let (a, b) = match (arm == 0 || arm == 3, reach) {
            (true, Reach::Near) => (0, along[1]),
            (true, Reach::Mid) => (0, along[2]),
            (true, Reach::Far) => (0, along[3]),
            (false, Reach::Near) => (along[2], length),
            (false, Reach::Mid) => (along[1], length),
            (false, Reach::Far) => (along[0], length),
        };
        let (c, d) = if wide { (across[0], across[3]) } else { (across[1], across[2]) };
        for i in a.max(0)..b.min(length) {
            for j in c.max(0)..d.min(if arm % 2 == 0 { w } else { h }) {
                let (x, y) = if arm % 2 == 0 { (j, i) } else { (i, j) };
                mask[(y * w + x) as usize] = value;
            }
        }
    };

    let neighbours = |arm: usize| (weight((arm + 1) % 4), weight((arm + 3) % 4), weight((arm + 2) % 4));
    // Bands first, then every hollow, then the single lines.
    for arm in (0..4).filter(|arm| weight(*arm) == 2) {
        let (side_a, side_b, _) = neighbours(arm);
        let turns = side_a == 2 || side_b == 2;
        paint(arm, if turns { Reach::Far } else { Reach::Mid }, true, true);
    }
    for arm in (0..4).filter(|arm| weight(*arm) == 2) {
        let (side_a, side_b, opposite) = neighbours(arm);
        let open = side_a == 2 || side_b == 2 || opposite == 2;
        paint(arm, if open { Reach::Mid } else { Reach::Near }, false, false);
    }
    for arm in (0..4).filter(|arm| weight(*arm) == 1) {
        let (side_a, side_b, opposite) = neighbours(arm);
        let doubles = (side_a == 2) as u8 + (side_b == 2) as u8;
        let reach = match (doubles, opposite == 1) {
            // A single line that carries on the other side runs straight through.
            (0, _) | (_, true) => Reach::Mid,
            // Meeting a double line that passes by: stop at its near side.
            (2, false) => Reach::Near,
            // Forming a corner with a double line: reach its outer side.
            (_, false) => Reach::Far,
        };
        paint(arm, reach, false, true);
    }

    // Emit the mask as rectangles: runs along each row, with identical
    // neighbouring rows merged.
    let row_runs = |y: i32| {
        let mut runs = Vec::new();
        let mut x = 0;
        while x < w {
            if mask[(y * w + x) as usize] {
                let start = x;
                while x < w && mask[(y * w + x) as usize] {
                    x += 1;
                }
                runs.push((start, x));
            } else {
                x += 1;
            }
        }
        runs
    };
    let mut y = 0;
    while y < h {
        let runs = row_runs(y);
        let top = y;
        y += 1;
        while y < h && row_runs(y) == runs {
            y += 1;
        }
        for (a, b) in runs {
            emit(x0 + a as f32, y0 + top as f32, x0 + b as f32, y0 + y as f32, 1.0);
        }
    }
}

/// A quarter-circle joining a vertical and a horizontal line. `dx` and `dy`
/// say which way the corner opens. The arc is drawn pixel by pixel with
/// soft edges; any length left over is straight.
fn rounded_corner([x0, y0, x1, y1]: [f32; 4], t: f32, dx: f32, dy: f32, emit: Emit) {
    // Centre lines, matching where straight lines are drawn.
    let cx = (x0 + (x1 - x0 - t) / 2.0).round() + t / 2.0;
    let cy = (y0 + (y1 - y0 - t) / 2.0).round() + t / 2.0;
    let rx = if dx > 0.0 { x1 - cx } else { cx - x0 };
    let ry = if dy > 0.0 { y1 - cy } else { cy - y0 };
    let r = rx.min(ry);
    let (ax, ay) = (cx + dx * r, cy + dy * r);

    if ry > r {
        let (a, b) = if dy > 0.0 { (ay, y1) } else { (y0, ay) };
        emit(cx - t / 2.0, a, cx + t / 2.0, b, 1.0);
    }
    if rx > r {
        let (a, b) = if dx > 0.0 { (ax, x1) } else { (x0, ax) };
        emit(a, cy - t / 2.0, b, cy + t / 2.0, 1.0);
    }
    let (left, right) = ((cx.min(ax) - t).floor().max(x0), cx.max(ax).ceil().min(x1));
    let (top, bottom) = ((cy.min(ay) - t).floor().max(y0), cy.max(ay).ceil().min(y1));
    let mut py = top;
    while py < bottom {
        let mut px = left;
        while px < right {
            let (sx, sy) = (px + 0.5 - ax, py + 0.5 - ay);
            // Only the quarter of the circle that faces the corner.
            if sx * dx <= 0.0 && sy * dy <= 0.0 {
                let distance = ((sx * sx + sy * sy).sqrt() - r).abs();
                let coverage = (t / 2.0 + 0.5 - distance).clamp(0.0, 1.0);
                if coverage > 0.03 {
                    emit(px, py, px + 1.0, py + 1.0, coverage);
                }
            }
            px += 1.0;
        }
        py += 1.0;
    }
}

/// Corner-to-corner lines, drawn pixel by pixel with soft edges.
fn diagonals([x0, y0, x1, y1]: [f32; 4], t: f32, rising: bool, falling: bool, emit: Emit) {
    let (w, h) = (x1 - x0, y1 - y0);
    let length = (w * w + h * h).sqrt();
    let mut py = y0;
    while py < y1 {
        let mut px = x0;
        while px < x1 {
            let (sx, sy) = (px + 0.5 - x0, py + 0.5 - y0);
            // Distance to the line from bottom-left to top-right, and to its mirror.
            let to_rising = (h * sx + w * sy - w * h).abs() / length;
            let to_falling = (h * sx - w * sy).abs() / length;
            let distance = match (rising, falling) {
                (true, true) => to_rising.min(to_falling),
                (true, false) => to_rising,
                _ => to_falling,
            };
            let coverage = (t / 2.0 + 0.5 - distance).clamp(0.0, 1.0);
            if coverage > 0.03 {
                emit(px, py, px + 1.0, py + 1.0, coverage);
            }
            px += 1.0;
        }
        py += 1.0;
    }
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

    if draw_special(c, [x0, y0, x1, y1], light, &mut emit) {
        return;
    }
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
    fn font_keeps_everything_but_line_and_block_characters() {
        for c in ['a', ' ', '\u{24FF}', '\u{25A0}'] {
            assert!(!is_builtin(c), "{c}");
        }
        for c in ['─', '┼', '╭', '╯', '▁', '▟', '═', '║', '╔', '┄', '╱'] {
            assert!(is_builtin(c), "{c}");
        }
    }

    /// Whether each pixel of a 10 by 20 cell is at least half covered.
    fn pixels(c: char) -> Vec<Vec<bool>> {
        let mut grid = vec![vec![false; 10]; 20];
        for (x0, y0, x1, y1, coverage) in rects(c) {
            for y in y0 as usize..y1 as usize {
                for x in x0 as usize..x1 as usize {
                    grid[y][x] = coverage >= 0.5;
                }
            }
        }
        grid
    }

    fn picture(c: char) -> String {
        pixels(c)
            .iter()
            .map(|row| row.iter().map(|on| if *on { '#' } else { '.' }).collect::<String>())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn double_lines_are_two_lines_with_a_gap() {
        let rows = pixels('═');
        let filled: Vec<usize> = (0..20).filter(|y| rows[*y].iter().all(|on| *on)).collect();
        let empty = (0..20).filter(|y| rows[*y].iter().all(|on| !*on)).count();
        assert_eq!(filled, [9, 11], "\n{}", picture('═'));
        assert_eq!(empty, 18);

        let rows = pixels('║');
        assert!(rows.iter().all(|row| row[4] && !row[5] && row[6]), "\n{}", picture('║'));
    }

    #[test]
    fn double_corner_turns_both_lines() {
        let rows = pixels('╔');
        let art = picture('╔');
        // Nothing reaches the top or left edge.
        assert!(rows[0].iter().all(|on| !*on), "\n{art}");
        assert!(rows.iter().all(|row| !row[0]), "\n{art}");
        // Two lines leave by the right edge and two by the bottom.
        let right: Vec<usize> = (0..20).filter(|y| rows[*y][9]).collect();
        let bottom: Vec<usize> = (0..10).filter(|x| rows[19][*x]).collect();
        assert_eq!(right, [9, 11], "\n{art}");
        assert_eq!(bottom, [4, 6], "\n{art}");
        // The outer line turns at the outer corner, the inner at the inner.
        assert!(rows[9][4] && rows[11][6] && !rows[10][5], "\n{art}");
    }

    #[test]
    fn single_lines_meet_double_lines_correctly() {
        // A single line crossing a double one runs straight through.
        let rows = pixels('╪');
        assert!(rows.iter().all(|row| row[5]), "\n{}", picture('╪'));
        // A single line hanging from a double one leaves the gap open above it.
        let rows = pixels('╤');
        let art = picture('╤');
        assert!(rows[10].iter().all(|on| !*on), "\n{art}");
        assert!(rows[9].iter().all(|on| *on) && rows[11].iter().all(|on| *on), "\n{art}");
        assert!((12..20).all(|y| rows[y][5]) && !rows[5][5], "\n{art}");
        // A single line closing off a double one reaches its far side.
        let rows = pixels('╒');
        let art = picture('╒');
        assert!((9..20).all(|y| rows[y][5]) && !rows[8][5], "\n{art}");
        assert!(rows[9][9] && rows[11][9] && !rows[10][9] && !rows[9][4], "\n{art}");
    }

    #[test]
    fn rounded_corner_joins_its_two_edges() {
        let rows = pixels('╭');
        let art = picture('╭');
        // Leaves by the bottom at the centre column and by the right at the centre row.
        assert!(rows[19][5] && rows[10][9], "\n{art}");
        // Cuts the corner: the point where square lines would meet is empty.
        assert!(!rows[10][5] && !rows[0][0], "\n{art}");
        let rows = pixels('╯');
        assert!(rows[0][5] && rows[10][0] && !rows[10][5], "\n{}", picture('╯'));
    }

    #[test]
    fn dashed_lines_have_the_right_number_of_dashes() {
        assert_eq!(rects('┄').len(), 3);
        assert_eq!(rects('┈').len(), 4);
        assert_eq!(rects('╎').len(), 2);
        // Dashes stay inside the cell and leave gaps at both ends.
        let dashes = rects('┆');
        assert!(dashes.iter().all(|r| r.1 > 0.0 && r.3 < 20.0 && r.0 == 5.0 && r.2 == 6.0));
    }

    #[test]
    fn diagonal_runs_corner_to_corner() {
        let rows = pixels('╲');
        assert!(rows[0][0] && rows[19][9] && !rows[0][9] && !rows[19][0], "\n{}", picture('╲'));
        let rows = pixels('╳');
        assert!(rows[0][0] && rows[19][9] && rows[0][9] && rows[19][0]);
    }
}
