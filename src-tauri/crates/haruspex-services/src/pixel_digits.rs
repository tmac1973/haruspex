//! Numbers drawn on a picture with a tiny pixel font: the tiles of a
//! contact sheet (video frames, PDF pages), with no font file to load.

use image::{Rgb, RgbImage};

/// A 3×5 pixel font for the digits, one row per byte, high bits left.
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b001, 0b001, 0b001],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

/// Draw `n` in white on a black box with its top-left corner at `x0`,
/// `y0`, each font pixel `scale` pixels square: a picture's number on a
/// contact sheet, so a model can say which one it means.
pub fn draw_number(img: &mut RgbImage, x0: u32, y0: u32, n: usize, scale: u32) {
    let text = n.to_string();
    let w = text.len() as u32 * 4 * scale + scale;
    let h = 7 * scale;
    for y in y0..(y0 + h).min(img.height()) {
        for x in x0..(x0 + w).min(img.width()) {
            img.put_pixel(x, y, Rgb([0, 0, 0]));
        }
    }
    for (i, ch) in text.bytes().enumerate() {
        let glyph = DIGITS[(ch - b'0') as usize];
        for (row, bits) in glyph.iter().enumerate() {
            for col in 0..3 {
                if bits & (0b100 >> col) == 0 {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        let x = x0 + scale + i as u32 * 4 * scale + col * scale + dx;
                        let y = y0 + scale + row as u32 * scale + dy;
                        if x < img.width() && y < img.height() {
                            img.put_pixel(x, y, Rgb([255, 255, 255]));
                        }
                    }
                }
            }
        }
    }
}
