//! What the user draws on a picture, and how it gets into the picture's file.
//!
//! The distances and shapes are those of T3 Code's `ImageAnnotationOverlay.tsx`. Everything is
//! measured in the picture's own pixels, so that it stays in place when the picture is scaled.

use std::sync::Arc;

use image::{
    ExtendedColorType, ImageEncoder,
    codecs::{jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder},
};
use resvg::{
    tiny_skia::{
        ColorU8, LineCap, LineJoin, Paint, PathBuilder, Pixmap, PixmapMut, PremultipliedColorU8, Stroke, Transform,
    },
    usvg,
};

use crate::{
    attachment::{File, LARGEST_IMAGE},
    raster::{self, Photo, Pixels, Space},
    theme::Color,
};

pub type Place = (f32, f32);

/// A line is made of pieces with this many curves, so that only the last one changes while it gets
/// longer.
const PIECE: usize = 100;
/// How good a saved JPEG looks, from 0 to 100.
const QUALITY: u8 = 92;
/// What is tried in turn when a picture is too large for agents.
const LOWER_QUALITIES: [u8; 4] = [QUALITY, 85, 78, 68];
const SMALLER: [f32; 3] = [1., 0.75, 0.55];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl Area {
    fn contains(&self, (x, y): Place) -> bool {
        (self.left..=self.right).contains(&x) && (self.top..=self.bottom).contains(&y)
    }
}

/// A part of a path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Move(Place),
    Line(Place),
    Curve { control: Place, to: Place },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ink {
    pub color: Color,
    pub width: f32,
}

/// Something that was drawn.
#[derive(Clone, Debug)]
pub enum Mark {
    Line(Line),
    Arrow(Arrow),
    Label(Label),
}

impl Mark {
    /// Whether a point is on what can be seen of it.
    fn is_on(&self, at: Place) -> bool {
        match self {
            Self::Line(line) => (0..line.pieces()).any(|piece| is_near(line.piece(piece), at, line.ink.width / 2.)),
            Self::Arrow(arrow) => is_near(arrow.steps(), at, arrow.ink.width / 2.),
            Self::Label(label) => label.area.contains(at),
        }
    }
}

/// The mark that a click at a place removes. Lines and labels are easy to hit, because everything
/// around them counts, too. Arrows have to be hit themselves.
pub fn hit<'a>(
    marks: impl DoubleEndedIterator<Item = &'a Mark> + ExactSizeIterator + Clone,
    at: Place,
) -> Option<usize> {
    let mut all = marks.enumerate().rev();
    match all.clone().find(|(_, mark)| mark.is_on(at)) {
        Some((index, Mark::Arrow(_))) => Some(index),
        _ => all
            .find(|(_, mark)| match mark {
                Mark::Line(line) => line.area().contains(at),
                Mark::Label(label) => label.area.contains(at),
                Mark::Arrow(_) => false,
            })
            .map(|(index, _)| index),
    }
}

/// A line that follows the pointer.
#[derive(Clone, Debug)]
pub struct Line {
    pub ink: Ink,
    points: Vec<Place>,
}

impl Line {
    pub fn new(start: Place, ink: Ink) -> Self {
        Self { ink, points: vec![start] }
    }

    pub fn push(&mut self, point: Place) {
        self.points.push(point);
    }

    /// Whether the pointer has not moved yet.
    pub fn is_empty(&self) -> bool {
        self.points.len() < 2
    }

    /// Curves go from the middle between two points to the next such middle.
    fn curves(&self) -> usize {
        self.points.len().saturating_sub(2)
    }

    pub fn pieces(&self) -> usize {
        if self.is_empty() { 0 } else { self.curves() / PIECE + 1 }
    }

    /// All pieces but the last one stay as they are when the line gets longer.
    pub fn piece(&self, index: usize) -> impl Iterator<Item = Step> {
        let points = &self.points;
        let middle = |index: usize| {
            let (one, other) = (points[index], points[index + 1]);
            ((one.0 + other.0) / 2., (one.1 + other.1) / 2.)
        };
        let first = index * PIECE;
        let start = if first == 0 { points[0] } else { middle(first) };
        let curves = first + 1..=((index + 1) * PIECE).min(self.curves());
        let end = (index + 1 == self.pieces()).then(|| Step::Line(points[points.len() - 1]));
        let curves = curves.map(move |index| Step::Curve { control: points[index], to: middle(index) });
        std::iter::once(Step::Move(start)).chain(curves).chain(end)
    }

    fn area(&self) -> Area {
        let start = self.points[0];
        let none = Area { left: start.0, top: start.1, right: start.0, bottom: start.1 };
        let area = self.points.iter().fold(none, |area, point| Area {
            left: area.left.min(point.0),
            top: area.top.min(point.1),
            right: area.right.max(point.0),
            bottom: area.bottom.max(point.1),
        });
        let around = self.ink.width + 3.;
        Area {
            left: area.left - around,
            top: area.top - around,
            right: area.right + around,
            bottom: area.bottom + around,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Arrow {
    pub ink: Ink,
    from: Place,
    tip: Place,
    /// The ends of the two short lines at the tip.
    head: [Place; 2],
}

impl Arrow {
    /// The arrow ends at the picture's edge. Very short ones are none at all.
    pub fn new(from: Place, to: Place, ink: Ink, picture: (f32, f32)) -> Option<Self> {
        let (x, y) = (to.0 - from.0, to.1 - from.1);
        let room = |way: f32, from: f32, side: f32| {
            if way == 0. { 1. } else { ((if way > 0. { side } else { 0. }) - from) / way }
        };
        let part = room(x, from.0, picture.0).min(room(y, from.1, picture.1)).min(1.);
        let length = x.hypot(y) * part;
        if length < ink.width || length <= 0. {
            return None;
        }
        let tip = (from.0 + x * part, from.1 + y * part);
        let angle = y.atan2(x);
        let size = (ink.width * 4.5).min(length * 0.65);
        let end = |angle: f32| (tip.0 - size * angle.cos(), tip.1 - size * angle.sin());
        let spread = std::f32::consts::PI / 7.;
        Some(Self { ink, from, tip, head: [end(angle - spread), end(angle + spread)] })
    }

    pub fn steps(&self) -> impl Iterator<Item = Step> + use<> {
        let [left, right] = self.head;
        [Step::Move(self.from), Step::Line(self.tip), Step::Move(left), Step::Line(self.tip), Step::Line(right)]
            .into_iter()
    }
}

/// The colors of a label's letters and of the line around them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LabelColors {
    pub text: Color,
    pub outline: Color,
}

/// A line of text.
#[derive(Clone)]
pub struct Label {
    /// The text with its start at 0, 0.
    drawing: Arc<usvg::Tree>,
    /// Where it starts, on the line that its letters stand on.
    at: Place,
    scale: f32,
    area: Area,
}

impl std::fmt::Debug for Label {
    fn fmt(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(formatter, "Label({:?})", self.area)
    }
}

impl Label {
    /// Puts text below a place, or as close to it as the picture's edges allow. Text that is too
    /// long gets smaller. `None` if there is nothing to see.
    pub fn new(
        text: &str,
        (x, y): Place,
        size: f32,
        LabelColors { text: color, outline }: LabelColors,
        family: &str,
        picture: (f32, f32),
    ) -> Option<Self> {
        let text: String = text.trim().chars().filter(|char| !char.is_control()).collect();
        if text.is_empty() {
            return None;
        }
        // This gives text that is written from right to left its order.
        let (open, close) = if is_right_to_left(&text) { ("\u{2067}", "\u{2069}") } else { ("", "") };
        let escaped = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;");
        let line = size / 7.;
        let svg = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="1" height="1"><text xml:space="preserve" font-family="{}, sans-serif" font-weight="600" font-size="{size}" fill="{}" stroke="{}" stroke-width="{line}" stroke-linecap="round" stroke-linejoin="round" paint-order="stroke">{open}{}{close}</text></svg>"#,
            escaped(&quoted(family)),
            css(color),
            css(outline),
            escaped(&text),
        );
        let drawing = raster::parse(svg.as_bytes()).ok()?;
        let letters = drawing.root().children().iter().find_map(|node| match node {
            usvg::Node::Text(text) => Some(text.flattened().abs_bounding_box()),
            _ => None,
        })?;
        if letters.width() <= 0. && letters.height() <= 0. {
            return None;
        }

        let around = line + 2.;
        let scale = (picture.0 / (letters.width() + around)).min(picture.1 / (letters.height() + around)).min(1.);
        let pad = line * scale / 2.;
        let left = pad - letters.left() * scale;
        let right = pad + letters.right() * scale;
        let top = pad - letters.top() * scale;
        let bottom = pad + letters.bottom() * scale;
        let x = x.min(picture.0 - right).max(left);
        let y = (y + top).min(picture.1 - bottom).max(top);
        let area = Area { left: x - left, top: y - top, right: x + right, bottom: y + bottom };
        Some(Self { drawing: drawing.into(), at: (x, y), scale, area })
    }

    fn draw(&self, scale: f32, origin: Place, canvas: &mut PixmapMut) {
        let transform = Transform::from_scale(self.scale, self.scale)
            .post_translate(self.at.0, self.at.1)
            .post_scale(scale, scale)
            .post_translate(-origin.0, -origin.1);
        resvg::render(&self.drawing, transform, canvas);
    }

    /// Draws the label for a picture that shows at a scale and at a place on the screen, in
    /// physical pixels. Returns where on the screen it belongs, too.
    pub fn pixels(&self, scale: f32, origin: Place) -> Option<(Pixels, Place)> {
        let (left, top) =
            ((origin.0 + self.area.left * scale).floor() - 1., (origin.1 + self.area.top * scale).floor() - 1.);
        let width = (origin.0 + self.area.right * scale - left).ceil() as u32 + 1;
        let height = (origin.1 + self.area.bottom * scale - top).ceil() as u32 + 1;
        let mut pixmap = Pixmap::new(width, height)?;
        self.draw(scale, (left - origin.0, top - origin.1), &mut pixmap.as_mut());
        Some((Pixels::from_rgba(width, height, pixmap.take_demultiplied()), (left, top)))
    }
}

/// A family's name as CSS has it.
fn quoted(family: &str) -> String {
    format!("'{}'", family.replace(['\'', '\\'], ""))
}

fn css(color: Color) -> String {
    let channel = |channel: f64| (channel.clamp(0., 1.) * 255.).round() as u8;
    format!("rgba({}, {}, {}, {})", channel(color.red), channel(color.green), channel(color.blue), color.alpha)
}

/// Whether most words are. Of as many, the first one counts.
fn is_right_to_left(text: &str) -> bool {
    let is_rtl = |letter: char| {
        matches!(letter, '\u{590}'..='\u{8ff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}'
            | '\u{10800}'..='\u{10fff}' | '\u{1e800}'..='\u{1efff}')
    };
    let words = text.split_whitespace().filter_map(|word| word.chars().find(|char| char.is_alphabetic()));
    let ways: Vec<bool> = words.map(is_rtl).collect();
    let count = ways.iter().filter(|is_rtl| **is_rtl).count();
    match (2 * count).cmp(&ways.len()) {
        std::cmp::Ordering::Greater => true,
        std::cmp::Ordering::Less => false,
        std::cmp::Ordering::Equal => ways.first().copied().unwrap_or_default(),
    }
}

/// Whether a place is at most this far from a path.
fn is_near(steps: impl Iterator<Item = Step>, at: Place, distance: f32) -> bool {
    /// Curves between two positions of a pointer are short, so a few straight lines are enough.
    const PARTS: usize = 8;
    let mut from = (0., 0.);
    for step in steps {
        let is_on = match step {
            Step::Move(_) => false,
            Step::Line(to) => distance_to((from, to), at) <= distance,
            Step::Curve { control, to } => {
                let point = |part: usize| {
                    let t = part as f32 / PARTS as f32;
                    let on = |a: f32, b: f32, c: f32| (1. - t) * (1. - t) * a + 2. * t * (1. - t) * b + t * t * c;
                    (on(from.0, control.0, to.0), on(from.1, control.1, to.1))
                };
                (0..PARTS).any(|part| distance_to((point(part), point(part + 1)), at) <= distance)
            }
        };
        if is_on {
            return true;
        }
        from = match step {
            Step::Move(to) | Step::Line(to) | Step::Curve { to, .. } => to,
        };
    }
    false
}

fn distance_to((from, to): (Place, Place), at: Place) -> f32 {
    let way = (to.0 - from.0, to.1 - from.1);
    let length = way.0 * way.0 + way.1 * way.1;
    let along = (at.0 - from.0) * way.0 + (at.1 - from.1) * way.1;
    let part = if length > 0. { (along / length).clamp(0., 1.) } else { 0. };
    (at.0 - from.0 - part * way.0).hypot(at.1 - from.1 - part * way.1)
}

#[derive(Debug, thiserror::Error)]
#[error("The drawing could not be saved")]
pub struct Failed;

/// Draws marks into a picture's file. Returns the new file, and what it looks like in a space on
/// the screen. This can take a while.
pub fn flatten(file: &File, marks: &[Mark], space: Space) -> Result<(File, Pixels), Failed> {
    let mut photo = Photo::read(&file.bytes).map_err(|_| Failed)?;
    draw(&mut photo, marks).ok_or(Failed)?;
    let file = encode(file, &photo, LARGEST_IMAGE).ok_or(Failed)?;
    Ok((file, photo.fit(space).map_err(|_| Failed)?))
}

fn draw(photo: &mut Photo, marks: &[Mark]) -> Option<()> {
    if photo.has_alpha {
        for pixel in photo.rgba.as_chunks_mut::<4>().0 {
            let [red, green, blue, alpha] = *pixel;
            let color = ColorU8::from_rgba(red, green, blue, alpha).premultiply();
            *pixel = [color.red(), color.green(), color.blue(), alpha];
        }
    }
    let mut canvas = PixmapMut::from_bytes(&mut photo.rgba, photo.width, photo.height)?;
    for mark in marks {
        match mark {
            Mark::Line(line) => (0..line.pieces()).for_each(|piece| stroke(&mut canvas, line.piece(piece), line.ink)),
            Mark::Arrow(arrow) => stroke(&mut canvas, arrow.steps(), arrow.ink),
            Mark::Label(label) => label.draw(1., (0., 0.), &mut canvas),
        }
    }
    if photo.has_alpha {
        for pixel in photo.rgba.as_chunks_mut::<4>().0 {
            let [red, green, blue, alpha] = *pixel;
            let color = PremultipliedColorU8::from_rgba(red, green, blue, alpha)?.demultiply();
            *pixel = [color.red(), color.green(), color.blue(), alpha];
        }
    }
    Some(())
}

/// Writes a picture in the format that its file had, or as PNG if that was none to write. Agents
/// don't look at files with more than `most` bytes, so those get worse or smaller.
fn encode(file: &File, photo: &Photo, most: usize) -> Option<File> {
    let mut bytes = Vec::new();
    let name = match file.mime_type {
        "image/jpeg" => {
            bytes = jpeg(photo, QUALITY)?;
            file.name.to_string()
        }
        "image/webp" => {
            written(WebPEncoder::new_lossless(&mut bytes), photo, true)?;
            file.name.to_string()
        }
        _ => {
            written(PngEncoder::new(&mut bytes), photo, true)?;
            renamed(&file.name, "png")
        }
    };
    if bytes.len() <= most {
        return File::new(&name, bytes).ok();
    }
    for scale in SMALLER {
        let photo = photo.shrunk(scale).ok()?;
        for quality in LOWER_QUALITIES {
            let bytes = jpeg(&photo, quality)?;
            if bytes.len() <= most {
                return File::new(&renamed(&file.name, "jpg"), bytes).ok();
            }
        }
    }
    None
}

fn jpeg(photo: &Photo, quality: u8) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    written(JpegEncoder::new_with_quality(&mut bytes, quality), photo, false)?;
    Some(bytes)
}

/// Without transparency, a picture needs no fourth channel, and JPEG has none at all.
fn written<E: ImageEncoder>(mut encoder: E, photo: &Photo, keeps_alpha: bool) -> Option<()> {
    if let Some(profile) = &photo.profile {
        encoder.set_icc_profile(profile.clone()).ok()?;
    }
    let (width, height) = (photo.width, photo.height);
    if photo.has_alpha && keeps_alpha {
        return encoder.write_image(&photo.rgba, width, height, ExtendedColorType::Rgba8).ok();
    }
    let on_white = |channel: u8, alpha: u8| {
        let (channel, alpha) = (u32::from(channel), u32::from(alpha));
        ((channel * alpha + 255 * (255 - alpha) + 127) / 255) as u8
    };
    let pixels = photo.rgba.as_chunks::<4>().0.iter();
    let rgb: Vec<u8> =
        pixels.flat_map(|&[red, green, blue, alpha]| [red, green, blue].map(|c| on_white(c, alpha))).collect();
    encoder.write_image(&rgb, width, height, ExtendedColorType::Rgb8).ok()
}

fn renamed(name: &str, ending: &str) -> String {
    let stem = name.rfind('.').filter(|dot| *dot > 0).map_or(name, |dot| &name[..dot]);
    format!("{stem}.{ending}")
}

fn stroke(canvas: &mut PixmapMut, steps: impl Iterator<Item = Step>, Ink { color, width }: Ink) {
    let mut path = PathBuilder::new();
    for step in steps {
        match step {
            Step::Move((x, y)) => path.move_to(x, y),
            Step::Line((x, y)) => path.line_to(x, y),
            Step::Curve { control, to } => path.quad_to(control.0, control.1, to.0, to.1),
        }
    }
    let Some(path) = path.finish() else { return };
    let channel = |channel: f64| (channel.clamp(0., 1.) * 255.).round() as u8;
    let mut paint = Paint::default();
    paint.set_color_rgba8(channel(color.red), channel(color.green), channel(color.blue), channel(color.alpha));
    let stroke = Stroke { width, line_cap: LineCap::Round, line_join: LineJoin::Round, ..Stroke::default() };
    canvas.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
}

#[cfg(test)]
mod tests {
    use image::{ImageFormat, Rgba, RgbaImage};

    use super::*;
    use crate::raster::Fit;

    const RED: Color = Color::hex(0xff0000);
    const INK: Ink = Ink { color: RED, width: 4. };
    const SPACE: Space = Space { width: 50, height: 50, fit: Fit::Contain };

    fn line(points: &[Place]) -> Line {
        let mut line = Line::new(points[0], INK);
        points[1..].iter().for_each(|point| line.push(*point));
        line
    }

    fn label(text: &str, at: Place, picture: (f32, f32)) -> Option<Label> {
        Label::new(text, at, 20., LabelColors { text: RED, outline: Color::BLACK }, "Liberation Sans", picture)
    }

    fn picture(name: &str, format: ImageFormat, color: [u8; 4]) -> File {
        let mut image = image::DynamicImage::from(RgbaImage::from_pixel(100, 60, Rgba(color)));
        if format == ImageFormat::Jpeg {
            image = image.into_rgb8().into();
        }
        let mut file = std::io::Cursor::new(Vec::new());
        image.write_to(&mut file, format).unwrap();
        File::new(name, file.into_inner()).unwrap()
    }

    #[test]
    fn lines_are_curves_between_the_middles() {
        assert!(line(&[(1., 1.)]).is_empty());
        let steps = |line: &Line, piece| line.piece(piece).collect::<Vec<_>>();
        let straight = line(&[(0., 0.), (4., 0.)]);
        assert_eq!((straight.pieces(), steps(&straight, 0)), (1, vec![Step::Move((0., 0.)), Step::Line((4., 0.))]));
        let bent = line(&[(0., 0.), (4., 0.), (4., 4.)]);
        let curve = Step::Curve { control: (4., 0.), to: (4., 2.) };
        assert_eq!(steps(&bent, 0), [Step::Move((0., 0.)), curve, Step::Line((4., 4.))]);
    }

    #[test]
    fn long_lines_go_on_where_their_last_piece_ended() {
        let points: Vec<Place> = (0..250).map(|x| (x as f32, 0.)).collect();
        let long = line(&points);
        assert_eq!(long.pieces(), 3);
        let count = |index| long.piece(index).count();
        assert_eq!([count(0), count(1), count(2)], [101, 101, 50]);
        for index in 1..3 {
            let Some(Step::Curve { to, .. }) = long.piece(index - 1).last() else { panic!("no curve") };
            assert_eq!(long.piece(index).next(), Some(Step::Move(to)));
        }
        // Nothing changes about what is complete.
        let shorter = line(&points[..230]);
        assert!(shorter.piece(1).eq(long.piece(1)));
    }

    #[test]
    fn arrows_stop_at_the_edge() {
        let arrow = |to| Arrow::new((50., 50.), to, INK, (100., 100.));
        assert_eq!(arrow((150., 50.)).unwrap().tip, (100., 50.));
        assert_eq!(arrow((50., -50.)).unwrap().tip, (50., 0.));
        assert!(arrow((52., 50.)).is_none() && arrow((50., 50.)).is_none());
        let [left, right] = arrow((90., 50.)).unwrap().head;
        assert!((left.0 - right.0).abs() < 0.01 && (left.1 + right.1 - 100.).abs() < 0.01);
        assert!((left.0 - 90.).hypot(left.1 - 50.) - 18. < 0.01);
    }

    #[test]
    fn clicks_hit_what_is_on_top() {
        let arrow = Mark::Arrow(Arrow::new((0., 0.), (100., 100.), INK, (200., 200.)).unwrap());
        let around = Mark::Line(line(&[(0., 0.), (0., 100.), (100., 100.), (100., 0.)]));
        let marks = [around.clone(), arrow.clone()];
        assert_eq!(hit(marks.iter(), (50., 50.)), Some(1));
        // The arrow is not close enough, but this is inside of the line.
        assert_eq!(hit(marks.iter(), (50., 20.)), Some(0));
        assert_eq!(hit(marks.iter(), (150., 20.)), None);
        // Arrows alone have to be hit themselves.
        assert_eq!(hit([arrow.clone()].iter(), (50., 20.)), None);
        let across = Mark::Line(line(&[(0., 50.), (100., 50.)]));
        assert_eq!(hit([arrow, across].iter(), (50., 50.)), Some(1));
    }

    #[test]
    fn labels_stay_in_the_picture() {
        let size = (400., 300.);
        let middle = label("Hello", (100., 100.), size).unwrap();
        assert!((middle.area.left - 100.).abs() < 4. && (middle.area.top - 100.).abs() < 0.01, "{middle:?}");
        assert_eq!(middle.scale, 1.);
        let corner = label("Hello", (399., 299.), size).unwrap();
        assert!((corner.area.right - 400.).abs() < 0.01 && (corner.area.bottom - 300.).abs() < 0.01, "{corner:?}");
        let long = label(&"Hello ".repeat(40), (100., 100.), size).unwrap();
        assert!(long.scale < 0.5 && long.area.left >= -0.01 && long.area.right <= 400.01, "{long:?}");
        assert!(label("  ", (0., 0.), size).is_none());
        assert!(label("<&\"'>", (0., 0.), size).is_some());
    }

    #[test]
    fn labels_show_where_they_are_saved() {
        let text = label("Hi", (20., 10.), (100., 60.)).unwrap();
        let (pixels, (left, top)) = text.pixels(2., (7.5, 3.)).unwrap();
        assert_eq!((left.fract(), top.fract()), (0., 0.));
        let seen = |pixel: usize| {
            let (x, y) = (pixel % pixels.width as usize, pixel / pixels.width as usize);
            (x as f32 + left - 7.5, y as f32 + top - 3.)
        };
        let shown = pixels.bgra.as_chunks::<4>().0.iter().enumerate().filter(|(_, pixel)| pixel[3] > 128);
        let places: Vec<_> = shown.map(|(index, _)| seen(index)).collect();
        assert!(!places.is_empty());
        let Area { left, top, right, bottom } = text.area;
        let area = Area { left: left * 2. - 1., top: top * 2. - 1., right: right * 2. + 1., bottom: bottom * 2. + 1. };
        assert!(places.iter().all(|place| area.contains(*place)));
    }

    #[test]
    fn most_words_decide_where_text_starts() {
        assert!(!is_right_to_left("Hello") && !is_right_to_left("123") && !is_right_to_left("Hello big שלום"));
        assert!(is_right_to_left("שלום") && is_right_to_left("OK שלום עולם") && is_right_to_left("שלום OK"));
        // The full stop is at the left end.
        let edge = |text: &str| label(text, (50., 50.), (400., 300.)).unwrap().pixels(4., (0., 0.)).unwrap().0;
        let low = |pixels: Pixels, is_left: bool| {
            let (width, height) = (pixels.width as usize, pixels.height as usize);
            let column = if is_left { 6 } else { width - 9 };
            let solid = |y: usize| pixels.bgra[(y * width + column) * 4 + 3] > 128;
            !(0..height / 3).any(solid) && (height / 3..height).any(solid)
        };
        assert!(low(edge("שלום."), true) && low(edge("HH."), false));
    }

    #[test]
    fn marks_get_into_the_file() {
        let across = [Mark::Line(line(&[(10., 30.), (90., 30.)]))];
        let flat = |file: &File| {
            let (file, pixels) = flatten(file, &across, SPACE).unwrap();
            assert_eq!((pixels.width, pixels.height, pixels.natural), (50, 30, (100, 60)));
            let photo = Photo::read(&file.bytes).unwrap();
            let at = |x: usize, y: usize| photo.rgba.as_chunks::<4>().0[y * 100 + x];
            (file, at(50, 30), at(50, 10))
        };
        let (file, on, beside) = flat(&picture("a.b.png", ImageFormat::Png, [10, 20, 200, 255]));
        assert_eq!((&*file.name, file.mime_type), ("a.b.png", "image/png"));
        assert_eq!((on, beside), ([255, 0, 0, 255], [10, 20, 200, 255]));
        // Animations become their first frame.
        let (file, ..) = flat(&picture("moving.gif", ImageFormat::Gif, [10, 20, 200, 255]));
        assert_eq!((&*file.name, file.mime_type), ("moving.png", "image/png"));
        let (file, on, beside) = flat(&picture("a.webp", ImageFormat::WebP, [0, 200, 0, 51]));
        assert_eq!((&*file.name, file.mime_type), ("a.webp", "image/webp"));
        assert_eq!((on, beside), ([255, 0, 0, 255], [0, 200, 0, 51]));
        let (file, on, _) = flat(&picture("a.jpeg", ImageFormat::Jpeg, [0, 0, 0, 255]));
        assert_eq!((&*file.name, file.mime_type), ("a.jpeg", "image/jpeg"));
        assert!(on[0] > 200 && on[1] < 60, "{on:?}");
        let broken = File { bytes: picture("a.png", ImageFormat::Png, [0; 4]).bytes.slice(..40), ..file };
        assert!(flatten(&broken, &across, SPACE).is_err());
    }

    #[test]
    fn large_pictures_get_small_enough_for_agents() {
        // Noise can't be made smaller without losing some of it.
        let mut seed = 1_u32;
        let mut noise = || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 24) as u8
        };
        let (width, height) = (200, 200);
        let rgba = (0..width * height).flat_map(|_| [noise(), noise(), noise(), 255]).collect();
        let photo = Photo { width, height, rgba, has_alpha: false, profile: None };
        let png = picture("noise.png", ImageFormat::Png, [0; 4]);
        let encoded = |most| {
            let file = encode(&png, &photo, most)?;
            assert!(file.bytes.len() <= most);
            Some((file.name.to_string(), file.mime_type, Photo::read(&file.bytes).unwrap().width))
        };
        assert_eq!(encoded(200_000), Some(("noise.png".into(), "image/png", 200)));
        assert_eq!(encoded(80_000), Some(("noise.jpg".into(), "image/jpeg", 200)));
        assert_eq!(encoded(25_000), Some(("noise.jpg".into(), "image/jpeg", 150)));
        assert_eq!(encoded(1000), None);
    }
}
