//! The icons for the tray. Windows shrinks a big picture without smoothing, so it has to get one of the right size.

/// Pictures of different sizes: first the small ones as plain pixels, then the big ones as PNG.
const PROGRAM: &[u8] = include_bytes!("../assets/capscribe.ico");
/// The same with red bars. Only the small pictures.
const RECORDING: &[u8] = include_bytes!("../assets/recording.ico");

/// The smallest picture that is not smaller than `size`: its side and its pixels as RGBA, from the top.
pub fn picture(size: u32, recording: bool) -> (u32, Vec<u8>) {
    let file = if recording { RECORDING } else { PROGRAM };
    let entries = file[6..].chunks_exact(16).take(number(&file[4..6]));
    let plain = entries.map(|entry| &file[number(&entry[12..16])..]).take_while(|picture| !picture.starts_with(b"\x89PNG"));
    let side = |picture: &[u8]| number(&picture[4..8]);
    let found = plain.clone().find(|picture| side(picture) >= size as usize).or_else(|| plain.last()).unwrap();
    let side = side(found);
    // After the header come the rows from the bottom, in BGRA.
    let rows = found[number(&found[..4])..].chunks_exact(side * 4).take(side);
    let pixels = rows.rev().flatten().copied().collect::<Vec<_>>();
    (side as u32, pixels.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], p[3]]).collect())
}

fn number(bytes: &[u8]) -> usize {
    bytes.iter().rev().fold(0, |number, &byte| number << 8 | usize::from(byte))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn has_the_sizes_of_the_tray() {
        // At 100, 125, 150, 175, 200 and 250 percent, then between two sizes and above all.
        for (wanted, side) in [(16, 16), (20, 20), (24, 24), (28, 28), (32, 32), (40, 40), (36, 40), (100, 64)] {
            for (recording, bars) in [(false, [0x4a, 0xde, 0x80, 255]), (true, [0xf8, 0x71, 0x71, 255])] {
                let (found, pixels) = picture(wanted, recording);
                assert_eq!((found, pixels.len()), (side, (side * side * 4) as usize));
                let pixel = |x: u32, y: u32| &pixels[((y * side + x) * 4) as usize..][..4];
                assert_eq!(pixel(0, 0)[3], 0); // the corner is transparent
                assert_eq!(pixel(side / 2, side * 7 / 16), bars);
                assert_eq!(pixel(side / 2, side - 2 - side / 32), [0x35, 0x66, 0xb5, 255]); // the side of the key is below
            }
        }
    }
}
