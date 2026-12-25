//! Per-episode cover art (Sprint 5): a deterministic 600×600 PNG generated
//! in pure Rust (no image-crate dependency) — mood gradient (§4.5 presets),
//! accent bar, decorative rings, and large "EP n" numerals so phone players
//! show something meaningful per episode. Title text rendering is future
//! polish (a font crate decision); the MP3 track tag carries the title.

pub const COVER_SIZE: usize = 600;

/// (top, bottom, accent) RGB per mood preset.
pub fn mood_palette(mood: &str) -> ([u8; 3], [u8; 3], [u8; 3]) {
    match mood {
        "horror_dark" => ([0x2e, 0x10, 0x3a], [0x05, 0x05, 0x08], [0xa8, 0x55, 0xf7]),
        "adventure_pulse" => ([0x06, 0x4d, 0x2e], [0x04, 0x2f, 0x2e], [0x34, 0xd3, 0x99]),
        "scifi_synth" => ([0x1e, 0x1b, 0x4b], [0x02, 0x06, 0x23], [0x81, 0x8c, 0xf8]),
        "mystery_noir" => ([0x1c, 0x19, 0x17], [0x0a, 0x0a, 0x0a], [0xd6, 0xd3, 0xd1]),
        "study_lofi" => ([0x7c, 0x2d, 0x12], [0x45, 0x1a, 0x03], [0xfb, 0x92, 0x3c]),
        _ => ([0x1e, 0x29, 0x3b], [0x0f, 0x17, 0x2a], [0xf5, 0x9e, 0x0b]),
    }
}

#[derive(Debug, Clone, Copy)]
pub struct CoverSpec<'a> {
    pub title: &'a str,
    pub episode_number: u32,
    pub total_episodes: u32,
    pub mood: &'a str,
}

/// 5x7 block glyphs (rows as 5-bit masks, MSB = leftmost pixel).
fn glyph(c: char) -> [u8; 7] {
    match c {
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111,
        ],
        '3' => [
            0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        '/' => [
            0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000,
        ],
        '-' => [
            0b00000, 0b00000, 0b00000, 0b01110, 0b00000, 0b00000, 0b00000,
        ],
        _ => [0; 7],
    }
}

fn draw_text(pixels: &mut [u8], text: &str, center_x: i32, top_y: i32, scale: i32, color: [u8; 3]) {
    let size = COVER_SIZE as i32;
    let char_w = 6 * scale;
    let total_w = text.chars().count() as i32 * char_w - scale;
    let mut x0 = center_x - total_w / 2;
    for ch in text.chars() {
        let g = glyph(ch);
        for (row, bits) in g.iter().enumerate() {
            for col in 0..5 {
                if bits & (0b10000 >> col) == 0 {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        let x = x0 + col * scale + dx;
                        let y = top_y + row as i32 * scale + dy;
                        if x >= 0 && x < size && y >= 0 && y < size {
                            let idx = ((y as usize) * COVER_SIZE + x as usize) * 3;
                            pixels[idx..idx + 3].copy_from_slice(&color);
                        }
                    }
                }
            }
        }
        x0 += char_w;
    }
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let (mut a, mut b) = (1u32, 0u32);
    for &x in data {
        a = (a + x as u32) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn png_chunk(tag: &[u8; 4], data: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(tag);
    out.extend_from_slice(data);
    let mut crc_data = Vec::with_capacity(4 + data.len());
    crc_data.extend_from_slice(tag);
    crc_data.extend_from_slice(data);
    out.extend_from_slice(&crc32(&crc_data).to_be_bytes());
}

/// Encode RGB pixels (no per-row filter bytes in `pixels`) as PNG with
/// stored (uncompressed) zlib blocks — simple and dependency-free.
fn encode_png(pixels: &[u8], size: usize) -> Vec<u8> {
    // raw scanlines with filter byte 0
    let stride = size * 3;
    let mut raw = Vec::with_capacity((stride + 1) * size);
    for row in pixels.chunks(stride) {
        raw.push(0);
        raw.extend_from_slice(row);
    }
    // zlib: header + stored blocks + adler32
    let mut idat = Vec::with_capacity(raw.len() + 64);
    idat.extend_from_slice(&[0x78, 0x01]);
    let mut chunks = raw.chunks(65535).peekable();
    while let Some(block) = chunks.next() {
        let last = chunks.peek().is_none();
        idat.push(if last { 0x01 } else { 0x00 });
        let len = block.len() as u16;
        idat.extend_from_slice(&len.to_le_bytes());
        idat.extend_from_slice(&(!len).to_le_bytes());
        idat.extend_from_slice(block);
    }
    if raw.is_empty() {
        idat.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
    }
    idat.extend_from_slice(&adler32(&raw).to_be_bytes());

    let mut out = Vec::with_capacity(idat.len() + 64);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&(size as u32).to_be_bytes());
    ihdr.extend_from_slice(&(size as u32).to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit RGB, deflate, no interlace
    png_chunk(b"IHDR", &ihdr, &mut out);
    png_chunk(b"IDAT", &idat, &mut out);
    png_chunk(b"IEND", &[], &mut out);
    out
}

/// Render one episode cover to PNG bytes (deterministic for a given spec).
pub fn generate_cover_png(spec: &CoverSpec<'_>) -> Vec<u8> {
    let (top, bottom, accent) = mood_palette(spec.mood);
    let size = COVER_SIZE;
    let mut pixels = vec![0u8; size * size * 3];
    for y in 0..size {
        let t = y as f64 / (size - 1) as f64;
        let mix = |a: u8, b: u8| (a as f64 + (b as f64 - a as f64) * t).round() as u8;
        let (r, g, b) = (
            mix(top[0], bottom[0]),
            mix(top[1], bottom[1]),
            mix(top[2], bottom[2]),
        );
        for x in 0..size {
            let i = (y * size + x) * 3;
            pixels[i] = r;
            pixels[i + 1] = g;
            pixels[i + 2] = b;
        }
    }
    let set_px = |pixels: &mut Vec<u8>, x: i32, y: i32, c: [u8; 3]| {
        if x >= 0 && y >= 0 && (x as usize) < size && (y as usize) < size {
            let i = ((y as usize) * size + x as usize) * 3;
            pixels[i..i + 3].copy_from_slice(&c);
        }
    };
    // accent bar top + thin line near bottom
    for x in 0..size as i32 {
        for y in 0..14 {
            set_px(&mut pixels, x, y, accent);
        }
        for y in 578..584 {
            set_px(&mut pixels, x, y, accent);
        }
    }
    // decorative rings (dimmed accent), positions vary slightly by title length
    let seed = (spec.title.len() % 37) as i32;
    let dim = [
        ((accent[0] as u16 + top[0] as u16) / 2) as u8,
        ((accent[1] as u16 + top[1] as u16) / 2) as u8,
        ((accent[2] as u16 + top[2] as u16) / 2) as u8,
    ];
    for (cx, cy, r) in [(470 + seed, 150, 70), (120 - seed / 2, 470, 54)] {
        for deg in 0..360 {
            let rad = (deg as f64).to_radians();
            let x = cx + (rad.cos() * r as f64) as i32;
            let y = cy + (rad.sin() * r as f64) as i32;
            set_px(&mut pixels, x, y, dim);
            set_px(&mut pixels, x, y + 1, dim);
        }
    }
    // big "EP n" numerals, shadowed
    let label = format!("EP {}", spec.episode_number);
    let sub = format!("/{}", spec.total_episodes.max(spec.episode_number));
    draw_text(&mut pixels, &label, 300, 214, 13, [0, 0, 0]);
    draw_text(&mut pixels, &label, 297, 211, 13, [255, 255, 255]);
    draw_text(&mut pixels, &sub, 300, 330, 6, accent);
    encode_png(&pixels, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(ep: u32) -> CoverSpec<'static> {
        CoverSpec {
            title: "Chapter 1",
            episode_number: ep,
            total_episodes: 40,
            mood: "neutral_warm",
        }
    }

    #[test]
    fn png_structure_and_determinism() {
        let a = generate_cover_png(&spec(3));
        let b = generate_cover_png(&spec(3));
        assert_eq!(a, b, "same spec -> same bytes");
        assert!(a.starts_with(b"\x89PNG\r\n\x1a\n"), "png signature");
        // IHDR width/height at bytes 16..24
        let w = u32::from_be_bytes(a[16..20].try_into().unwrap());
        let h = u32::from_be_bytes(a[20..24].try_into().unwrap());
        assert_eq!((w, h), (600, 600));
        assert!(a.windows(4).any(|w| w == b"IEND"), "IEND present");
        assert!(a.len() > 10_000, "non-trivial image: {} bytes", a.len());
    }

    #[test]
    fn episode_number_and_mood_change_pixels() {
        let a = generate_cover_png(&spec(3));
        let b = generate_cover_png(&spec(4));
        assert_ne!(a, b);
        let horror = generate_cover_png(&CoverSpec {
            mood: "horror_dark",
            ..spec(3)
        });
        assert_ne!(a, horror);
    }

    #[test]
    fn palettes_cover_all_moods() {
        for mood in [
            "neutral_warm",
            "horror_dark",
            "adventure_pulse",
            "scifi_synth",
            "mystery_noir",
            "study_lofi",
            "unknown_mood",
        ] {
            let png = generate_cover_png(&CoverSpec { mood, ..spec(1) });
            assert!(png.starts_with(b"\x89PNG"), "{mood}");
        }
    }
}
