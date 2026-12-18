//! The app icon, drawn in code: a green prompt on a dark rounded tile.
//! Shared with the build script, which turns it into the program's icon file.

const BACKGROUND: [f32; 3] = [3.0, 12.0, 7.0];
const GREEN: [f32; 3] = [88.0, 255.0, 138.0];
const DIM: [f32; 3] = [28.0, 110.0, 60.0];

/// The icon as `size` x `size` RGBA pixels, top row first.
pub fn rgba(size: u32) -> Vec<u8> {
    const SUB: u32 = 4;
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            // Average a grid of samples per pixel for smooth edges.
            let (mut color, mut alpha) = ([0.0f32; 3], 0.0f32);
            for sy in 0..SUB {
                for sx in 0..SUB {
                    let u = (x as f32 + (sx as f32 + 0.5) / SUB as f32) / size as f32;
                    let v = (y as f32 + (sy as f32 + 0.5) / SUB as f32) / size as f32;
                    if let Some(sample) = sample(u, v) {
                        for (sum, part) in color.iter_mut().zip(sample) {
                            *sum += part;
                        }
                        alpha += 1.0;
                    }
                }
            }
            let samples = (SUB * SUB) as f32;
            for sum in color {
                pixels.push(if alpha > 0.0 { (sum / alpha).round() as u8 } else { 0 });
            }
            pixels.push((alpha / samples * 255.0).round() as u8);
        }
    }
    pixels
}

/// The colour at a point of the unit square, or `None` outside the tile.
fn sample(u: f32, v: f32) -> Option<[f32; 3]> {
    let tile = rounded_box(u, v, 0.03, 0.97, 0.2);
    if tile > 0.0 {
        return None;
    }
    if tile > -0.055 {
        return Some(DIM);
    }
    // The prompt: a chevron and an underscore.
    let chevron = segment(u, v, [0.26, 0.31], [0.47, 0.5]).min(segment(u, v, [0.47, 0.5], [0.26, 0.69]));
    let underscore = (0.55..=0.78).contains(&u) && (0.63..=0.72).contains(&v);
    if chevron < 0.05 || underscore {
        return Some(GREEN);
    }
    Some(BACKGROUND)
}

/// Signed distance to a rounded square spanning `lo..hi` on both axes.
fn rounded_box(u: f32, v: f32, lo: f32, hi: f32, radius: f32) -> f32 {
    let (centre, half) = ((lo + hi) / 2.0, (hi - lo) / 2.0 - radius);
    let (dx, dy) = ((u - centre).abs() - half, (v - centre).abs() - half);
    let outside = (dx.max(0.0).powi(2) + dy.max(0.0).powi(2)).sqrt();
    outside + dx.max(dy).min(0.0) - radius
}

/// Distance from a point to a line segment.
fn segment(u: f32, v: f32, a: [f32; 2], b: [f32; 2]) -> f32 {
    let (px, py) = (u - a[0], v - a[1]);
    let (bx, by) = (b[0] - a[0], b[1] - a[1]);
    let along = ((px * bx + py * by) / (bx * bx + by * by)).clamp(0.0, 1.0);
    ((px - bx * along).powi(2) + (py - by * along).powi(2)).sqrt()
}

/// The icon as a Windows `.ico` file holding several sizes.
#[allow(dead_code)]
pub fn ico() -> Vec<u8> {
    const SIZES: [u32; 6] = [16, 24, 32, 48, 64, 256];
    let images: Vec<Vec<u8>> = SIZES.iter().map(|size| ico_image(*size)).collect();

    let mut file = Vec::new();
    file.extend([0u16, 1, SIZES.len() as u16].iter().flat_map(|n| n.to_le_bytes()));
    let mut offset = 6 + 16 * SIZES.len();
    for (size, image) in SIZES.iter().zip(&images) {
        // A size byte of 0 means 256.
        file.extend([*size as u8, *size as u8, 0, 0]);
        file.extend([1u16, 32].iter().flat_map(|n| n.to_le_bytes()));
        file.extend((image.len() as u32).to_le_bytes());
        file.extend((offset as u32).to_le_bytes());
        offset += image.len();
    }
    for image in images {
        file.extend(image);
    }
    file
}

/// One size as the bitmap format icon files use: BGRA rows from the bottom
/// up, followed by an (empty) one-bit mask.
fn ico_image(size: u32) -> Vec<u8> {
    let pixels = rgba(size);
    let mut image = Vec::new();
    image.extend(40u32.to_le_bytes());
    image.extend((size as i32).to_le_bytes());
    image.extend((size as i32 * 2).to_le_bytes());
    image.extend(1u16.to_le_bytes());
    image.extend(32u16.to_le_bytes());
    image.extend([0u8; 24]);
    for row in (0..size as usize).rev() {
        for px in pixels[row * size as usize * 4..][..size as usize * 4].chunks_exact(4) {
            image.extend([px[2], px[1], px[0], px[3]]);
        }
    }
    let mask_row = (size as usize).div_ceil(32) * 4;
    image.resize(image.len() + mask_row * size as usize, 0);
    image
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_clear_corners_and_a_solid_middle() {
        let size = 32;
        let pixels = rgba(size);
        assert_eq!(pixels.len(), (size * size * 4) as usize);
        let alpha = |x: u32, y: u32| pixels[((y * size + x) * 4 + 3) as usize];
        assert_eq!(alpha(0, 0), 0);
        assert_eq!(alpha(size - 1, size - 1), 0);
        assert_eq!(alpha(size / 2, size / 2), 255);
    }

    #[test]
    fn ico_file_lists_every_size_with_matching_offsets() {
        let file = ico();
        assert_eq!(&file[..6], [0, 0, 1, 0, 6, 0]);
        let mut expected = 6 + 16 * 6;
        for entry in file[6..6 + 16 * 6].chunks_exact(16) {
            let length = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
            let offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
            assert_eq!(offset, expected);
            // Each image starts with a 40-byte bitmap header.
            assert_eq!(file[offset], 40);
            expected += length;
        }
        assert_eq!(file.len(), expected);
    }
}
