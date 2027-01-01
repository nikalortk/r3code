//! Files that go out with a prompt.

use std::{path::Path, sync::Arc};

use hyper::body::Bytes;
use image::ImageFormat;
use serde::Serialize;

/// How many files a prompt can have.
pub const MOST: usize = 100;
/// Agents take larger images as files.
pub(crate) const LARGEST_IMAGE: usize = 10 << 20;
const LARGEST_FILE: u64 = 50 << 20;
/// What all images of a prompt may take up together.
const MOST_IMAGE_BYTES: usize = 80 << 20;
const LONGEST_NAME: usize = 255;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// Something the model looks at.
    Image,
    /// Anything else. The agent finds it on its computer.
    File,
}

/// Why a file can't go out.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("Couldn't read {0}")]
    Unreadable(String),
    #[error("{0} is a folder. Only files can be attached.")]
    Folder(String),
    #[error("{0} is empty")]
    Empty(String),
    #[error("{0} is larger than 50 MB")]
    TooLarge(String),
    #[error("A prompt can have at most {MOST} attachments")]
    TooMany,
    #[error("All images of a prompt together can have at most 80 MB")]
    TooManyImages,
}

/// A file with everything in it.
#[derive(Clone, PartialEq, Eq)]
pub struct File {
    pub kind: Kind,
    pub name: Arc<str>,
    pub mime_type: &'static str,
    pub bytes: Bytes,
}

impl std::fmt::Debug for File {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}, {} bytes)", self.name, self.mime_type, self.bytes.len())
    }
}

impl File {
    /// Reads a file from this computer. This can take a while.
    pub fn read(path: &Path) -> Result<Self, Error> {
        let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned();
        let Ok(about) = path.metadata() else { return Err(Error::Unreadable(name)) };
        if about.is_dir() {
            return Err(Error::Folder(name));
        }
        // Checked first, because nobody wants to wait for a file that is too large.
        if about.len() > LARGEST_FILE {
            return Err(Error::TooLarge(name));
        }
        let Ok(bytes) = std::fs::read(path) else { return Err(Error::Unreadable(name)) };
        Self::new(&name, bytes)
    }

    pub fn new(name: &str, bytes: impl Into<Bytes>) -> Result<Self, Error> {
        let bytes = bytes.into();
        if bytes.is_empty() {
            return Err(Error::Empty(name.to_owned()));
        }
        if bytes.len() as u64 > LARGEST_FILE {
            return Err(Error::TooLarge(name.to_owned()));
        }
        // What is in a file counts more than what it is called.
        let image = match image::guess_format(&bytes) {
            Ok(ImageFormat::Png) => Some("image/png"),
            Ok(ImageFormat::Jpeg) => Some("image/jpeg"),
            Ok(ImageFormat::Gif) => Some("image/gif"),
            Ok(ImageFormat::WebP) => Some("image/webp"),
            _ => None,
        };
        let is_image = image.is_some() && bytes.len() <= LARGEST_IMAGE;
        Ok(Self {
            kind: if is_image { Kind::Image } else { Kind::File },
            mime_type: image.unwrap_or_else(|| mime_type(name)),
            name: shortened(name).into(),
            bytes,
        })
    }

    pub fn is_image(&self) -> bool {
        self.kind == Kind::Image
    }
}

/// Checks whether `file` can join the others of a prompt.
pub fn check<'a>(others: impl IntoIterator<Item = &'a File>, file: &File) -> Result<(), Error> {
    let (mut count, mut images) = (1, if file.is_image() { file.bytes.len() } else { 0 });
    for other in others {
        count += 1;
        images += if other.is_image() { other.bytes.len() } else { 0 };
    }
    if count > MOST {
        return Err(Error::TooMany);
    }
    if file.is_image() && images > MOST_IMAGE_BYTES { Err(Error::TooManyImages) } else { Ok(()) }
}

/// Cuts a name that is too long for the server, but keeps its ending.
fn shortened(name: &str) -> String {
    if name.encode_utf16().count() <= LONGEST_NAME {
        return name.to_owned();
    }
    let ending = name.rfind('.').map_or("", |dot| &name[dot..]);
    let ending = if ending.len() <= 16 { ending } else { "" };
    let mut units = LONGEST_NAME - ending.encode_utf16().count();
    let start: String = name
        .chars()
        .take_while(|char| {
            let fits = char.len_utf16() <= units;
            units = units.saturating_sub(char.len_utf16());
            fits
        })
        .collect();
    start + ending
}

fn mime_type(name: &str) -> &'static str {
    let ending = name.rsplit_once('.').map(|(_, ending)| ending.to_ascii_lowercase()).unwrap_or_default();
    match &*ending {
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "css" => "text/css",
        "csv" => "text/csv",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "gz" | "tgz" => "application/gzip",
        "heic" => "image/heic",
        "htm" | "html" => "text/html",
        "ico" => "image/x-icon",
        "js" | "mjs" => "text/javascript",
        "json" => "application/json",
        "log" | "txt" => "text/plain",
        "m4a" => "audio/mp4",
        "markdown" | "md" => "text/markdown",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        "mp4" => "video/mp4",
        "odt" => "application/vnd.oasis.opendocument.text",
        "ogg" => "audio/ogg",
        "pdf" => "application/pdf",
        "ppt" => "application/vnd.ms-powerpoint",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "rtf" => "application/rtf",
        "svg" => "image/svg+xml",
        "tar" => "application/x-tar",
        "tif" | "tiff" => "image/tiff",
        "wav" => "audio/wav",
        "webm" => "video/webm",
        "xls" => "application/vnd.ms-excel",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "xml" => "text/xml",
        "yaml" | "yml" => "application/yaml",
        "zip" => "application/zip",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

    #[test]
    fn files_are_what_is_in_them() {
        let file = |name: &str, bytes: &[u8]| {
            let file = File::new(name, bytes.to_vec()).unwrap();
            (file.kind, file.mime_type)
        };
        assert_eq!(file("photo.txt", &PNG), (Kind::Image, "image/png"));
        assert_eq!(file("photo.png", b"no photo"), (Kind::File, "application/octet-stream"));
        // Drawings are text, which models can't look at.
        assert_eq!(file("logo.SVG", b"<svg/>"), (Kind::File, "image/svg+xml"));
        assert_eq!(file("Report.pdf", b"%PDF-1.7"), (Kind::File, "application/pdf"));
        assert_eq!(file("Makefile", b"all:"), (Kind::File, "application/octet-stream"));
        let mut large = PNG.to_vec();
        large.resize(LARGEST_IMAGE + 1, 0);
        assert_eq!(file("large.png", &large), (Kind::File, "image/png"));
    }

    #[test]
    fn some_files_stay_here() {
        assert_eq!(File::new("a.txt", Vec::new()), Err(Error::Empty("a.txt".into())));
        let folder = std::env::temp_dir();
        assert!(matches!(File::read(&folder), Err(Error::Folder(_))));
        assert_eq!(File::read(&folder.join("not-there-9f2c")), Err(Error::Unreadable("not-there-9f2c".into())));
        let mut bytes = PNG.to_vec();
        bytes.resize(LARGEST_IMAGE, 0);
        let image = File::new("a.png", bytes).unwrap();
        let (seven, eight) = (vec![image.clone(); 7], vec![image.clone(); 8]);
        assert_eq!((check(&seven, &image), check(&eight, &image)), (Ok(()), Err(Error::TooManyImages)));
        let text = File::new("a.txt", b"a".to_vec()).unwrap();
        assert_eq!(check(&eight, &text), Ok(()));
        assert_eq!(check(&vec![text.clone(); MOST], &text), Err(Error::TooMany));
    }

    #[test]
    fn long_names_keep_their_ending() {
        assert_eq!(shortened("a.png"), "a.png");
        let short = shortened(&("é".repeat(300) + ".png"));
        assert_eq!((short.encode_utf16().count(), short.ends_with("é.png")), (255, true));
        assert_eq!(shortened(&"😀".repeat(200)).encode_utf16().count(), 254);
    }
}
