//! What a PNG says of itself in its first bytes.

const START: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
/// How much of a file [`size_of`] needs.
pub(crate) const HEADER: usize = 24;

/// The width and height of a picture, without looking at the rest of it.
pub(crate) fn size_of(png: &[u8]) -> Option<(u32, u32)> {
    let header = png.get(..HEADER)?;
    if !header.starts_with(START) || &header[12..16] != b"IHDR" {
        return None;
    }
    let number = |at: usize| Some(u32::from_be_bytes(header[at..at + 4].try_into().ok()?));
    let (width, height) = (number(16)?, number(20)?);
    (width > 0 && height > 0).then_some((width, height))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The start of a PNG of this size.
    pub fn header(width: u32, height: u32) -> Vec<u8> {
        let mut png = START.to_vec();
        png.extend(13_u32.to_be_bytes());
        png.extend(b"IHDR");
        png.extend(width.to_be_bytes());
        png.extend(height.to_be_bytes());
        png
    }

    #[test]
    fn only_a_png_has_a_size() {
        assert_eq!(size_of(&header(1920, 1080)), Some((1920, 1080)));
        assert_eq!(size_of(&header(0, 1080)), None);
        assert_eq!(size_of(&header(1, 1)[..20]), None);
        assert_eq!(size_of(&[0; 40]), None);
    }
}
