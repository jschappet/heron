use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, imageops::FilterType};
use std::{io, path::Path};
use tempfile::NamedTempFile;

const EDGE: u32 = 1024;
// Bound decoded memory even when many phones submit compressed photos together.
static DECODERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

pub(super) fn full_name(filename: &str) -> Option<String> {
    let (stem, ext) = filename.rsplit_once('.')?;
    Some(format!("{stem}_full.{ext}"))
}

pub(super) fn stage(dir: &Path) -> io::Result<NamedTempFile> {
    let mut builder = tempfile::Builder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o666));
    }
    builder.tempfile_in(dir)
}

pub(super) struct Prepared {
    pub source: NamedTempFile,
    pub preview: Option<NamedTempFile>,
    pub extension: String,
    pub mime: String,
}

fn supported(format: ImageFormat) -> bool {
    matches!(
        format,
        ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Gif
    )
}

fn prepare(source: NamedTempFile, extension: String, mime: String) -> image::ImageResult<Prepared> {
    let mut reader =
        ImageReader::new(std::io::BufReader::new(source.reopen()?)).with_guessed_format()?;
    let Some(format) = reader.format().filter(|f| supported(*f)) else {
        if mime.starts_with("image/")
            || ImageFormat::from_extension(&extension).is_some_and(supported)
        {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "Invalid image").into());
        }
        return Ok(Prepared {
            source,
            preview: None,
            extension,
            mime,
        });
    };
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(32768);
    limits.max_image_height = Some(32768);
    limits.max_alloc = Some(256 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    if decoder.total_bytes() > 256 * 1024 * 1024 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "Image too large").into());
    }
    let orientation = decoder.orientation()?;
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    if image.width().max(image.height()) > EDGE {
        image = image.resize(EDGE, EDGE, FilterType::Triangle);
    }
    let mut preview = stage(source.path().parent().unwrap())?;
    // Re-encode even small previews to omit camera metadata such as GPS.
    image.write_to(preview.as_file_mut(), format)?;
    let extension = if ImageFormat::from_extension(&extension) == Some(format) {
        extension.to_ascii_lowercase()
    } else {
        format.extensions_str()[0].to_owned()
    };
    Ok(Prepared {
        source,
        preview: Some(preview),
        extension,
        mime: format.to_mime_type().into(),
    })
}

pub(super) async fn process(
    source: NamedTempFile,
    extension: String,
    mime: String,
) -> Result<Prepared, actix_web::Error> {
    use actix_web::error::{ErrorBadRequest, ErrorInternalServerError};
    let permit = DECODERS.acquire().await.map_err(ErrorInternalServerError)?;
    actix_web::web::block(move || {
        let _permit = permit;
        prepare(source, extension, mime)
    })
    .await
    .map_err(ErrorInternalServerError)?
    .map_err(|err| match err {
        image::ImageError::IoError(ref e)
            if e.kind() != io::ErrorKind::InvalidData
                && e.kind() != io::ErrorKind::UnexpectedEof =>
        {
            ErrorInternalServerError("Could not store image")
        }
        _ => ErrorBadRequest(
            "Choose a valid JPEG, PNG, WebP or GIF photo within the image size limits.",
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn encoded(format: ImageFormat, width: u32, height: u32) -> Vec<u8> {
        let mut bytes = io::Cursor::new(Vec::new());
        DynamicImage::new_rgb8(width, height)
            .write_to(&mut bytes, format)
            .unwrap();
        bytes.into_inner()
    }

    fn prepare_bytes(bytes: &[u8], ext: &str, mime: &str) -> image::ImageResult<Prepared> {
        let mut source = NamedTempFile::new().unwrap();
        source.write_all(bytes).unwrap();
        prepare(source, ext.into(), mime.into())
    }

    #[test]
    fn preserve_small_images_and_fit_portraits_without_cropping() {
        for (format, w, h, expected) in [
            (ImageFormat::Png, 384, 1536, (256, 1024)),
            (ImageFormat::WebP, 63, 38, (63, 38)),
            (ImageFormat::Gif, 24, 32, (24, 32)),
            (ImageFormat::Jpeg, 1024, 1024, (1024, 1024)),
        ] {
            let bytes = encoded(format, w, h);
            let result = prepare_bytes(&bytes, "bin", "application/octet-stream").unwrap();
            assert_eq!(result.mime, format.to_mime_type());
            assert_eq!(std::fs::read(result.source.path()).unwrap(), bytes);
            let preview = result.preview.unwrap();
            let decoded = image::load_from_memory(&std::fs::read(preview.path()).unwrap()).unwrap();
            assert_eq!((decoded.width(), decoded.height()), expected);
        }
    }

    #[test]
    fn rotate_phone_preview_and_keep_original_exif() {
        let mut bytes = encoded(ImageFormat::Jpeg, 80, 40);
        // APP1 segment with a single little-endian TIFF orientation tag (6 = rotate 90).
        let exif=b"\xff\xe1\x00\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        bytes.splice(2..2, exif.iter().copied());
        let result = prepare_bytes(&bytes, "jpg", "image/jpeg").unwrap();
        assert_eq!(std::fs::read(result.source.path()).unwrap(), bytes);
        let preview = std::fs::read(result.preview.unwrap().path()).unwrap();
        assert!(!preview.windows(4).any(|w| w == b"Exif"));
        let image = image::load_from_memory(&preview).unwrap();
        assert_eq!((image.width(), image.height()), (40, 80));
    }

    #[test]
    fn invalid_photos_fail_and_documents_stay_single_files() {
        assert!(prepare_bytes(b"broken", "png", "image/png").is_err());
        assert!(
            prepare_bytes(b"%PDF-1.7", "pdf", "application/pdf")
                .unwrap()
                .preview
                .is_none()
        );
    }
}
