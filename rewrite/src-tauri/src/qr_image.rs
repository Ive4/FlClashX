use std::{
    fs::File,
    io::{Cursor, Read},
    path::Path,
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use flclash_contracts::model::{AppError, ErrorCode};
use image::{ExtendedColorType, GrayImage, ImageEncoder, ImageReader, Limits, Luma, codecs::png::PngEncoder};
use qrcodegen::{QrCode, QrCodeEcc};

const MAX_BYTES: u64 = 20 * 1024 * 1024;
const MAX_EDGE: u32 = 4096;

pub(crate) fn encode_link(url: &str) -> Result<String, AppError> {
    let qr = QrCode::encode_text(url, QrCodeEcc::Low).map_err(|_| AppError {
        field: Some("subscriptionQrSize".into()),
        ..AppError::new(ErrorCode::ValidationFailed)
    })?;
    let quiet_zone = 4;
    let module_pixels = 4;
    let edge = (qr.size() as u32 + quiet_zone * 2) * module_pixels;
    let image = GrayImage::from_fn(edge, edge, |x, y| {
        let column = (x / module_pixels) as i32 - quiet_zone as i32;
        let row = (y / module_pixels) as i32 - quiet_zone as i32;
        Luma([if qr.get_module(column, row) { 0 } else { 255 }])
    });
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(image.as_raw(), edge, edge, ExtendedColorType::L8)
        .map_err(|_| AppError::new(ErrorCode::ValidationFailed))?;
    Ok(STANDARD.encode(png))
}

pub(crate) fn read(path: &Path) -> Result<String, AppError> {
    let invalid = || AppError {
        field: Some("qrImage".into()),
        ..AppError::new(ErrorCode::ValidationFailed)
    };
    let file = File::open(path).map_err(|_| invalid())?;
    if !file
        .metadata()
        .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_BYTES)
    {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid());
    }
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| invalid())?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_EDGE);
    limits.max_image_height = Some(MAX_EDGE);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| invalid())?.into_luma_alpha8();
    let mut prepared = rqrr::PreparedImage::prepare_from_greyscale(
        image.width() as usize,
        image.height() as usize,
        |x, y| {
            let [luma, alpha] = image.get_pixel(x as u32, y as u32).0;
            255 - ((255 - u16::from(luma)) * u16::from(alpha) / 255) as u8
        },
    );
    let mut codes = prepared
        .detect_grids()
        .into_iter()
        .filter_map(|grid| grid.decode().ok().map(|(_, text)| text))
        .filter(|text| !text.trim().is_empty());
    let content = codes.next().ok_or_else(invalid)?;
    if codes.any(|other| other != content) {
        return Err(invalid());
    }
    Ok(content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exported_png_round_trips_through_the_subscription_image_importer() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("subscription.png");
        for suffix in ["a%2Bb%2F%E9%9B%AA".to_owned(), "a1b9".repeat(500)] {
            let link = format!("https://qa-user:p%40ss@example.invalid/a?token={suffix}");
            let image = encode_link(&link).unwrap();
            assert!(image.len() < 131_072);
            std::fs::write(&path, STANDARD.decode(&image).unwrap()).unwrap();
            assert_eq!(read(&path).unwrap(), link);
        }
    }

    #[test]
    fn oversized_payload_can_fall_back_to_copying_the_link() {
        let oversized = format!("https://qa.example.invalid/?q={}", "a".repeat(4_000));
        let error = encode_link(&oversized).unwrap_err();
        assert_eq!(error.code, ErrorCode::ValidationFailed);
        assert_eq!(error.field.as_deref(), Some("subscriptionQrSize"));
    }
}
