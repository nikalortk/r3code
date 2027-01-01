//! Decodes images and draws vector graphics at the size they show in, so that the graphics card
//! never holds or scales more pixels than the screen displays.

use std::{
    io::Cursor,
    sync::{Arc, OnceLock},
};

use fast_image_resize::{
    FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer,
    images::{Image, ImageRef},
};
use image::{DynamicImage, ImageDecoder, ImageReader, metadata::Orientation};
use resvg::{
    tiny_skia::{Pixmap, Transform},
    usvg::{self, fontdb},
};

use crate::color_scheme;

/// Larger drawings are scaled down.
const MAX_SIDE: f32 = 8192.;

#[derive(Debug, thiserror::Error)]
#[error("The image can't be read")]
pub struct Unreadable;

/// An image that is ready for the graphics card.
#[derive(Clone, PartialEq, Eq)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    /// Four bytes for each pixel: blue, green, red and straight alpha.
    pub bgra: Vec<u8>,
    /// The original's width and height.
    pub natural: (u32, u32),
    /// The same image for a dark background, if it looks different there.
    pub dark: Option<Box<Pixels>>,
}

impl Pixels {
    /// Takes red, green, blue and straight alpha.
    pub(crate) fn from_rgba(width: u32, height: u32, mut pixels: Vec<u8>) -> Self {
        swap_red_and_blue(&mut pixels);
        Self { width, height, bgra: pixels, natural: (width, height), dark: None }
    }

    /// The same image from right to left.
    pub fn mirrored(&self) -> Self {
        let (pixels, _) = self.bgra.as_chunks::<4>();
        let rows = pixels.chunks_exact(self.width.max(1) as usize);
        Self {
            bgra: rows.flat_map(|row| row.iter().rev().flatten().copied()).collect(),
            dark: self.dark.as_ref().map(|dark| Box::new(dark.mirrored())),
            ..*self
        }
    }
}

impl std::fmt::Debug for Pixels {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(formatter, "Pixels({}x{} of {:?})", self.width, self.height, self.natural)
    }
}

/// How an image fills the space it is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Fit {
    /// Entirely visible. Photos are never enlarged.
    Contain,
    /// Covers the space. What sticks out of it on two sides is cut off.
    Cover,
    /// Entirely visible, and as large as possible.
    Icon,
}

/// The space an image has, in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Space {
    pub width: u32,
    pub height: u32,
    pub fit: Fit,
}

impl Space {
    fn scale(self, (width, height): (f32, f32)) -> f32 {
        let (x, y) = (self.width as f32 / width, self.height as f32 / height);
        match self.fit {
            Fit::Contain | Fit::Icon => x.min(y),
            Fit::Cover => x.max(y),
        }
    }

    /// Cuts off what does not show.
    fn cut(self, image: Pixels) -> Pixels {
        if self.fit != Fit::Cover {
            return image;
        }
        let scale = self.scale((image.width as f32, image.height as f32));
        let shown = |space: u32, side: u32| scaled(space as f32, 1. / scale).min(side);
        let (width, height) = (shown(self.width, image.width), shown(self.height, image.height));
        let (left, top) = ((image.width - width) / 2, (image.height - height) / 2);
        let rows = image.bgra.chunks_exact(image.width as usize * 4).skip(top as usize).take(height as usize);
        let bgra = rows.flat_map(|row| &row[left as usize * 4..][..width as usize * 4]).copied().collect();
        Pixels { width, height, bgra, ..image }
    }
}

/// Decodes a PNG, JPEG, GIF, WebP, BMP, ICO or SVG file. Animations show their first frame.
pub fn decode(file: &[u8], space: Space) -> Result<Pixels, Unreadable> {
    if is_svg(file) {
        let draw = |svg: &[u8]| draw(svg, |size| space.scale(size)).map(|image| space.cut(image));
        let Some([light, dark]) = color_scheme::variants(file) else { return draw(file) };
        return Ok(Pixels { dark: Some(Box::new(draw(dark.as_bytes())?)), ..draw(light.as_bytes())? });
    }
    Photo::read(file)?.fit(space)
}

/// An image with all of its pixels.
pub(crate) struct Photo {
    pub width: u32,
    pub height: u32,
    /// Four bytes for each pixel: red, green, blue and straight alpha.
    pub rgba: Vec<u8>,
    pub has_alpha: bool,
    /// What the colors mean, if the file says so.
    pub profile: Option<Vec<u8>>,
}

impl Photo {
    /// Decodes a file that is no drawing, the right way up.
    pub fn read(file: &[u8]) -> Result<Self, Unreadable> {
        let reader = ImageReader::new(Cursor::new(file)).with_guessed_format().map_err(|_| Unreadable)?;
        let mut decoder = reader.into_decoder().map_err(|_| Unreadable)?;
        let orientation = decoder.orientation().unwrap_or(Orientation::NoTransforms);
        let has_alpha = decoder.color_type().has_alpha();
        // Others are not about the red, green and blue that come out here.
        let profile = decoder.icc_profile().ok().flatten().filter(|profile| profile.get(16..20) == Some(b"RGB "));
        let mut image = DynamicImage::from_decoder(decoder).map_err(|_| Unreadable)?;
        image.apply_orientation(orientation);
        let (width, height) = (image.width(), image.height());
        Ok(Self { width, height, rgba: image.into_rgba8().into_raw(), has_alpha, profile })
    }

    /// Makes it ready for a space on the screen.
    pub fn fit(self, space: Space) -> Result<Pixels, Unreadable> {
        let natural = (self.width, self.height);
        let scale = space.scale((natural.0 as f32, natural.1 as f32));
        let photo = if scale < 1. { self.shrunk(scale)? } else { self };
        let pixels = Pixels { natural, ..Pixels::from_rgba(photo.width, photo.height, photo.rgba) };
        Ok(space.cut(pixels))
    }

    pub fn shrunk(&self, scale: f32) -> Result<Self, Unreadable> {
        let source = ImageRef::new(self.width, self.height, &self.rgba, PixelType::U8x4).map_err(|_| Unreadable)?;
        let (width, height) = (scaled(self.width as f32, scale), scaled(self.height as f32, scale));
        let mut resized = Image::new(width, height, PixelType::U8x4);
        let options =
            ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Hamming)).use_alpha(self.has_alpha);
        Resizer::new().resize(&source, &mut resized, &options).map_err(|_| Unreadable)?;
        let (has_alpha, profile) = (self.has_alpha, self.profile.clone());
        Ok(Self { width, height, rgba: resized.into_vec(), has_alpha, profile })
    }
}

/// Draws an SVG file at a multiple of its own size.
pub fn draw(svg: &[u8], scale: impl FnOnce((f32, f32)) -> f32) -> Result<Pixels, Unreadable> {
    let tree = parse(svg)?;
    let size = (tree.size().width(), tree.size().height());
    let scale = scale(size).min(MAX_SIDE / size.0.max(size.1));
    let (width, height) = (scaled(size.0, scale), scaled(size.1, scale));
    let mut pixmap = Pixmap::new(width, height).ok_or(Unreadable)?;
    let transform = Transform::from_scale(width as f32 / size.0, height as f32 / size.1);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    let mut bgra = pixmap.take_demultiplied();
    swap_red_and_blue(&mut bgra);
    let natural = (size.0.ceil() as u32, size.1.ceil() as u32);
    Ok(Pixels { width, height, bgra, natural, dark: None })
}

/// Finds the fonts that text in drawings is set in, which takes a moment the first time.
pub fn load_fonts() {
    fonts();
}

fn fonts() -> Arc<fontdb::Database> {
    static FONTS: OnceLock<Arc<fontdb::Database>> = OnceLock::new();
    FONTS
        .get_or_init(|| {
            let mut fonts = fontdb::Database::new();
            fonts.load_system_fonts();
            fonts.into()
        })
        .clone()
}

pub(crate) fn parse(svg: &[u8]) -> Result<usvg::Tree, Unreadable> {
    let mut options = usvg::Options::default();
    if memchr::memmem::find(svg, b"<text").is_some() {
        options.fontdb = fonts();
    }
    usvg::Tree::from_data(svg, &options).map_err(|_| Unreadable)
}

fn scaled(side: f32, scale: f32) -> u32 {
    ((side * scale).round() as u32).max(1)
}

fn swap_red_and_blue(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
}

fn is_svg(file: &[u8]) -> bool {
    let start = &file[..file.len().min(1024)];
    let start = start.strip_prefix(b"\xef\xbb\xbf").unwrap_or(start).trim_ascii_start();
    start.starts_with(b"<") && memchr::memmem::find(start, b"<svg").is_some()
}

#[cfg(test)]
mod tests {
    use image::{ImageFormat, RgbaImage};

    use super::*;

    fn png(width: u32, height: u32, color: [u8; 4]) -> Vec<u8> {
        let mut file = Vec::new();
        let image = RgbaImage::from_pixel(width, height, image::Rgba(color));
        image.write_to(&mut Cursor::new(&mut file), ImageFormat::Png).unwrap();
        file
    }

    const fn space(width: u32, height: u32, fit: Fit) -> Space {
        Space { width, height, fit }
    }

    #[test]
    fn mirrored_images_keep_their_rows() {
        let image = |pixels: [u8; 4]| Pixels {
            width: 2,
            height: 2,
            bgra: pixels.into_iter().flat_map(|pixel| [pixel, 0, 1, 255]).collect(),
            natural: (2, 2),
            dark: None,
        };
        assert_eq!(image([1, 2, 3, 4]).mirrored(), image([2, 1, 4, 3]));
    }

    #[test]
    fn large_images_shrink_to_their_space_and_small_ones_stay() {
        let large = decode(&png(400, 200, [10, 20, 30, 255]), space(100, 100, Fit::Contain)).unwrap();
        assert_eq!((large.width, large.height, large.natural), (100, 50, (400, 200)));
        assert_eq!(large.bgra[..4], [30, 20, 10, 255]);
        assert_eq!(large.bgra.len(), 100 * 50 * 4);
        let small = decode(&png(4, 2, [1, 2, 3, 128]), space(100, 100, Fit::Contain)).unwrap();
        assert_eq!((small.width, small.height, small.bgra[..4].to_vec()), (4, 2, vec![3, 2, 1, 128]));
    }

    #[test]
    fn drawings_can_look_different_on_a_dark_background() {
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 2 2"><style>path { fill: #0d0e10 } @media (prefers-color-scheme: dark) { path { fill: #fff } }</style><path d="M0 0h2v2h-2z"/></svg>"##;
        let icon = decode(svg, space(2, 2, Fit::Icon)).unwrap();
        assert_eq!(icon.bgra[..4], [0x10, 0x0e, 0x0d, 255]);
        assert_eq!(icon.dark.unwrap().bgra[..4], [255; 4]);
    }

    #[test]
    fn covering_images_show_their_middle() {
        let size = |file: &[u8], space| {
            let image = decode(file, space).unwrap();
            assert_eq!(image.bgra.len(), (image.width * image.height * 4) as usize);
            (image.width, image.height)
        };
        assert_eq!(size(&png(400, 200, [0; 4]), space(100, 100, Fit::Cover)), (100, 100));
        assert_eq!(size(&png(30, 90, [0; 4]), space(100, 100, Fit::Cover)), (30, 30), "small images are not enlarged");
        let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 4 1"><path fill="#00f" d="M1 0h2v1h-2z"/></svg>"##;
        let image = decode(svg, space(20, 10, Fit::Cover)).unwrap();
        assert_eq!((image.width, image.height, image.natural), (20, 10, (4, 1)));
        assert!(image.bgra.as_chunks::<4>().0.iter().all(|pixel| *pixel == [255, 0, 0, 255]));
    }

    #[test]
    fn drawings_fill_an_icon() {
        let svg = br##"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 8 4"><rect width="8" height="4" fill="#ff8000"/></svg>"##;
        let icon = decode(svg, space(20, 20, Fit::Icon)).unwrap();
        assert_eq!((icon.width, icon.height, icon.natural), (20, 10, (8, 4)));
        assert_eq!(icon.bgra[..4], [0, 0x80, 0xff, 255]);
    }

    #[test]
    fn broken_files_are_reported() {
        let space = space(20, 20, Fit::Contain);
        for file in [&b""[..], b"<svg", b"not an image", &png(4, 4, [0; 4])[..20]] {
            assert!(decode(file, space).is_err());
        }
    }
}
