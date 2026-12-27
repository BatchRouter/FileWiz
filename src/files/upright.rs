//! A camera that was held sideways says so in the photo instead of turning its
//! pixels, so the picture is turned here. The file stays as it is.
use std::io::{BufRead, Seek};

use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageReader};

/// Decodes, makes smaller with `shrink` and then turns, which takes less memory
/// in that order. `true` when width and height changed places.
pub(super) fn decode<R: BufRead + Seek>(
    reader: ImageReader<R>,
    memory: u64,
    shrink: impl FnOnce(DynamicImage) -> DynamicImage,
) -> Option<(DynamicImage, bool)> {
    let mut decoder = reader.into_decoder().ok()?;
    if decoder.total_bytes() > memory {
        return None;
    }
    let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
    let mut image = shrink(DynamicImage::from_decoder(decoder).ok()?);
    image.apply_orientation(orientation);
    Some((image, sideways(orientation)))
}

fn sideways(orientation: Orientation) -> bool {
    use Orientation::{Rotate90, Rotate90FlipH, Rotate270, Rotate270FlipH};
    matches!(
        orientation,
        Rotate90 | Rotate270 | Rotate90FlipH | Rotate270FlipH
    )
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use image::codecs::jpeg::JpegEncoder;
    use image::{ImageFormat, RgbImage};

    use super::*;

    /// A JPEG of 40 by 20 that says how the camera was held.
    fn photo(orientation: u8) -> Vec<u8> {
        let mut bytes = Vec::new();
        RgbImage::new(40, 20)
            .write_with_encoder(JpegEncoder::new(&mut bytes))
            .unwrap();
        let mut exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0".to_vec();
        exif.extend([orientation, 0, 0, 0, 0, 0, 0, 0]);
        let mut part = vec![0xFF, 0xE1, 0, exif.len() as u8 + 2];
        part.extend(exif);
        bytes.splice(2..2, part);
        bytes
    }

    #[test]
    fn a_photo_taken_sideways_stands_upright() {
        for (orientation, size, turned) in [
            (1, (40, 20), false),
            (3, (40, 20), false),
            (6, (20, 40), true),
            (8, (20, 40), true),
        ] {
            let bytes = photo(orientation);
            let reader = ImageReader::with_format(Cursor::new(&bytes[..]), ImageFormat::Jpeg);
            let (image, sideways) = decode(reader, 1 << 20, |image| image).unwrap();
            assert_eq!((image.width(), image.height()), size, "{orientation}");
            assert_eq!(sideways, turned, "{orientation}");
        }
    }
}
