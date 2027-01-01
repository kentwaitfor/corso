//! What the name of a file tells.

/// Such as "CSV". As in Paseo, a point in the name of a folder counts too.
pub fn file_type(name: &str) -> Option<String> {
    let name = name.split(['#', '?']).next().unwrap_or(name);
    let (_, ending) = name.rsplit_once('.')?;
    Some(ending.to_uppercase()).filter(|ending| !ending.is_empty())
}

/// The media type of a picture that agents can look at, by the name of its file. `None` for all
/// others, also for drawings like SVG.
pub fn picture_type(name: &str) -> Option<&'static str> {
    Some(match file_type(name)?.as_str() {
        "PNG" => "image/png",
        "JPG" | "JPEG" => "image/jpeg",
        "GIF" => "image/gif",
        "WEBP" => "image/webp",
        "BMP" => "image/bmp",
        "HEIC" => "image/heic",
        "HEIF" => "image/heif",
        "AVIF" => "image/avif",
        "TIF" | "TIFF" => "image/tiff",
        _ => return None,
    })
}

const PICTURE_TYPES: [&str; 9] = [
    "image/png",
    "image/jpeg",
    "image/gif",
    "image/webp",
    "image/bmp",
    "image/heic",
    "image/heif",
    "image/avif",
    "image/tiff",
];

/// The same if the device may have told a media type. Then the name does not count.
pub fn picture_type_of(told: Option<&str>, name: &str) -> Option<&'static str> {
    let Some(told) = told.map(str::trim).filter(|told| !told.is_empty()) else {
        return picture_type(name);
    };
    let told = told.split(';').next().unwrap_or_default().trim();
    let told = match &*told.to_lowercase() {
        "image/jpg" => "image/jpeg".to_owned(),
        told => told.to_owned(),
    };
    PICTURE_TYPES.into_iter().find(|known| *known == told)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ending_is_the_type() {
        assert_eq!(file_type("a.tar.gz").as_deref(), Some("GZ"));
        assert_eq!(file_type("a.png?size=2#x.y").as_deref(), Some("PNG"));
        assert_eq!(file_type("Makefile"), None);
        assert_eq!(file_type("odd."), None);
    }

    #[test]
    fn a_drawing_is_no_picture_for_an_agent() {
        assert_eq!(picture_type("Shot.JPG"), Some("image/jpeg"));
        assert_eq!(picture_type("logo.svg"), None);
        assert_eq!(picture_type("png"), None);
    }

    #[test]
    fn what_the_device_tells_goes_before_the_name() {
        assert_eq!(picture_type_of(None, "a.png"), Some("image/png"));
        assert_eq!(picture_type_of(Some(" "), "a.png"), Some("image/png"));
        let told = "Image/JPG; q=1";
        assert_eq!(picture_type_of(Some(told), "a.png"), Some("image/jpeg"));
        assert_eq!(picture_type_of(Some("image/svg+xml"), "a.png"), None);
        assert_eq!(picture_type_of(Some("text/plain"), "a.png"), None);
    }
}
