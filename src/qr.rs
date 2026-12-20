// Decoding lifted from hushphone (https://github.com/katzenpost/hushphone, src/qr.rs),
// AGPL-3.0-only; drawing in text is sloth's.
//! QR codes: a voucher drawn as text in the terminal, and a voucher read from a picture of one.

/// `text` as a QR code in lines of half blocks, two modules a character high, dark on light with
/// a quiet zone of two modules: what a phone's camera reads off the terminal.
pub fn lines(text: &str) -> Vec<String> {
    let Ok(qr) = qrcodegen::QrCode::encode_text(text, qrcodegen::QrCodeEcc::Medium) else { return Vec::new() };
    let quiet = 2;
    let n = qr.size() + 2 * quiet;
    let dark = |x: i32, y: i32| qr.get_module(x - quiet, y - quiet);
    (0..n)
        .step_by(2)
        .map(|y| {
            (0..n)
                .map(|x| match (dark(x, y), dark(x, y + 1)) {
                    // Light is drawn, dark left as the background, so set a light background
                    // behind it: the drawing is foreground on white.
                    (false, false) => '█',
                    (false, true) => '▀',
                    (true, false) => '▄',
                    (true, true) => ' ',
                })
                .collect()
        })
        .collect()
}

/// The text of the first QR code in a `w` by `h` greyscale image, whose pixels `luma` gives;
/// light on dark codes are read too.
pub fn decode(w: usize, h: usize, luma: impl Fn(usize, usize) -> u8) -> Option<String> {
    let read = |invert: u8| {
        let mut img = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| luma(x, y) ^ invert);
        img.detect_grids().into_iter().find_map(|g| g.decode().ok().map(|(_, text)| text))
    };
    read(0).or_else(|| read(0xff))
}

/// The text of the QR code in the picture in `bytes`, if it holds one.
pub fn decode_picture(bytes: &[u8]) -> Option<String> {
    let mut r = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(256 * 1024 * 1024);
    r.limits(limits);
    let img = r.decode().ok()?.into_luma8();
    decode(img.width() as usize, img.height() as usize, |x, y| img.get_pixel(x as u32, y as u32)[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_t_deck_join_screen() {
        // pigeonhole_reticulous's lcd-sim, dark mode: esp-idf/test/lcd-sim/screens/07-join-voucher.png
        let png = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/t-deck-voucher.png")).unwrap();
        assert_eq!(decode_picture(&png).as_deref(), Some("cvV8Q1uGC31DYm4pNGXfCg8ihJA1Pj7sYkyK/eBIP28="));
        assert_eq!(decode_picture(b"not a picture"), None);
    }

    /// What is drawn reads back: each character's top and bottom halves as modules, the drawn
    /// (light) parts light.
    #[test]
    fn the_text_drawing_reads_back() {
        let code = "rYftB9lL3klTpijbh2cDQf148H1y6jsCcGTsBVG/CJo=";
        let rows = lines(code);
        let w = rows[0].chars().count();
        assert!(rows.iter().all(|r| r.chars().count() == w));
        let scale = 4;
        let light = |x: usize, y: usize| {
            let c = rows.get(y / 2).and_then(|r| r.chars().nth(x)).unwrap_or('█');
            match c {
                '█' => true,
                '▀' => y.is_multiple_of(2),
                '▄' => !y.is_multiple_of(2),
                _ => false,
            }
        };
        let (pw, ph) = (w * scale, rows.len() * 2 * scale);
        let got = decode(pw, ph, |x, y| if light(x / scale, y / scale) { 255 } else { 0 });
        assert_eq!(got.as_deref(), Some(code));
    }
}
