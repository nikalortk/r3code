//! Characters of terminals that have to meet their neighbors: lines, blocks and the arrows of
//! prompts. Fonts leave gaps there, so these are drawn from edge to edge.

use gpui::{Bounds, ContentMask, Hsla, Path, PathBuilder, Pixels, Window, fill, point, px};

use crate::canvas::Rect;

/// The lines from the middle of each character from U+2500 on to its upper, right, lower and left
/// edge: none, a thin or a thick one. Others are left to the font.
const LINES: &str = "0101 0202 1010 2020 - - - - - - - - 0110 0210 0120 0220 0011 0012 0021 0022 1100 1200 2100 \
    2200 1001 1002 2001 2002 1110 1210 2110 1120 2120 2210 1220 2220 1011 1012 2011 1021 2021 2012 1022 2022 0111 \
    0112 0211 0212 0121 0122 0221 0222 1101 1102 1201 1202 2101 2102 2201 2202 1111 1112 1211 1212 2111 1121 2121 \
    2112 2211 1122 1221 2212 1222 2122 2221 2222 - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - - \
    0110 0011 1001 1100 - - - 0001 1000 0100 0010 0002 2000 0200 0020 0201 1020 0102 2010";

type Spot = (f32, f32);

#[derive(Clone, Debug, PartialEq)]
enum Piece {
    Rect(Rect),
    /// The area between these corners.
    Area(Vec<Spot>),
    /// A line through these places.
    Line(Vec<Spot>),
    /// Half an ellipse, with its flat side on the left or on the right.
    Cap {
        is_left: bool,
        is_filled: bool,
    },
    /// A quarter of a circle between the middle of two edges.
    Corner {
        is_right: bool,
        is_up: bool,
    },
}

/// Draws a character into `place`, which can be wider than a character for those that repeat.
/// `height` is how high characters are in general.
pub fn paint(character: char, place: Rect, height: f32, color: Hsla, window: &mut Window) {
    let scale = window.scale_factor();
    let bounds = place.at(point(px(0.), px(0.)));
    for piece in pieces(character, place, height, scale) {
        match piece {
            Piece::Rect(rect) => window.paint_quad(fill(rect.at(point(px(0.), px(0.))), color)),
            Piece::Area(spots) => {
                let mut path = PathBuilder::fill();
                path.add_polygon(&spots.iter().map(at).collect::<Vec<_>>(), true);
                paint_path(path, None, color, window);
            }
            Piece::Line(spots) => {
                let mut path = PathBuilder::stroke(px(1.));
                path.add_polygon(&spots.iter().map(at).collect::<Vec<_>>(), false);
                paint_path(path, Some(bounds), color, window);
            }
            Piece::Cap { is_left, is_filled } => {
                let inset = if is_filled { 0. } else { 0.5 };
                let mut path = if is_filled { PathBuilder::fill() } else { PathBuilder::stroke(px(1.)) };
                let flat = if is_left { place.x } else { place.x + place.width };
                let (top, bottom) = (place.y + inset, place.y + place.height - inset);
                let radii = point(px(place.width - inset), px((bottom - top) / 2.));
                path.move_to(at(&(flat, top)));
                path.arc_to(radii, px(0.), false, is_left, at(&(flat, bottom)));
                if is_filled {
                    path.close();
                }
                paint_path(path, Some(bounds), color, window);
            }
            Piece::Corner { is_right, is_up } => {
                let (across, along) =
                    (band(place.x + place.width / 2., 1., height, scale), middle(place, height, scale));
                let (x, y) = (across.0 + across.1 / 2., along.0 + along.1 / 2.);
                let (edge, end) = (
                    if is_right { place.x + place.width } else { place.x },
                    if is_up { place.y } else { place.y + place.height },
                );
                let radius = place.width / 2.;
                let (right, down) = (if is_right { radius } else { -radius }, if is_up { -radius } else { radius });
                let mut path = PathBuilder::stroke(px(across.1));
                path.move_to(at(&(x, end)));
                path.line_to(at(&(x, y + down)));
                path.curve_to(at(&(x + right, y)), at(&(x, y)));
                path.line_to(at(&(edge, y)));
                paint_path(path, Some(bounds), color, window);
            }
        }
    }
}

fn at(&(x, y): &Spot) -> gpui::Point<Pixels> {
    point(px(x), px(y))
}

fn paint_path(path: PathBuilder, within: Option<Bounds<Pixels>>, color: Hsla, window: &mut Window) {
    let Ok(path): Result<Path, _> = path.build() else { return };
    let mask = within.map(|bounds| ContentMask { bounds });
    window.with_content_mask(mask, |window| window.paint_path(path, color));
}

/// Where a line around `center` begins, and how thick it is, in whole pixels of the screen.
fn band(center: f32, weight: f32, height: f32, scale: f32) -> (f32, f32) {
    let thin = (height / 16.).round().max(1.);
    let size = (thin * weight * scale).round().max(1.);
    (((center * scale - size / 2.).round()) / scale, size / scale)
}

fn middle(place: Rect, height: f32, scale: f32) -> (f32, f32) {
    band(place.y + place.height / 2., 1., height, scale)
}

fn pieces(character: char, place: Rect, height: f32, scale: f32) -> Vec<Piece> {
    let Rect { x, y, width, height: tall } = place;
    let spot = |(left, top): Spot| (x + left * width, y + top * tall);
    let area = |spots: &[Spot]| vec![Piece::Area(spots.iter().copied().map(spot).collect())];
    let line = |spots: &[Spot]| vec![Piece::Line(spots.iter().copied().map(spot).collect())];
    // Neighbors overlap rather than leave a gap. The small number is for what rounding adds.
    const ROUNDING: f32 = 1e-3;
    let down = |value: f32| (value * scale + ROUNDING).floor() / scale;
    let up = |value: f32| (value * scale - ROUNDING).ceil() / scale;
    let block = |(left, top, right, bottom): (f32, f32, f32, f32)| {
        let ((left, top), (right, bottom)) = (spot((left, top)), spot((right, bottom)));
        let (left, top) = (down(left), down(top));
        Piece::Rect(Rect::new(left, top, up(right) - left, up(bottom) - top))
    };
    let quarters = |shown: [bool; 4]| {
        let places = [(0., 0., 0.5, 0.5), (0.5, 0., 1., 0.5), (0., 0.5, 0.5, 1.), (0.5, 0.5, 1., 1.)];
        places.into_iter().zip(shown).filter(|(_, is_shown)| *is_shown).map(|(place, _)| block(place)).collect()
    };
    let eighths = |from: u32| (character as u32 - from) as f32 / 8.;
    const YES: bool = true;
    const NO: bool = false;
    match character {
        '\u{2580}' => vec![block((0., 0., 1., 0.5))],
        '\u{2581}'..='\u{2588}' => vec![block((0., 1. - eighths(0x2580), 1., 1.))],
        '\u{2589}'..='\u{258f}' => vec![block((0., 0., 1. - eighths(0x2588), 1.))],
        '\u{2590}' => vec![block((0.5, 0., 1., 1.))],
        '\u{2594}' => vec![block((0., 0., 1., 0.125))],
        '\u{2595}' => vec![block((0.875, 0., 1., 1.))],
        '\u{2596}' => quarters([NO, NO, YES, NO]),
        '\u{2597}' => quarters([NO, NO, NO, YES]),
        '\u{2598}' => quarters([YES, NO, NO, NO]),
        '\u{2599}' => quarters([YES, NO, YES, YES]),
        '\u{259a}' => quarters([YES, NO, NO, YES]),
        '\u{259b}' => quarters([YES, YES, YES, NO]),
        '\u{259c}' => quarters([YES, YES, NO, YES]),
        '\u{259d}' => quarters([NO, YES, NO, NO]),
        '\u{259e}' => quarters([NO, YES, YES, NO]),
        '\u{259f}' => quarters([NO, YES, YES, YES]),
        '\u{e0b0}' => area(&[(0., 0.), (1., 0.5), (0., 1.)]),
        '\u{e0b1}' => line(&[(0., 0.), (1., 0.5), (0., 1.)]),
        '\u{e0b2}' => area(&[(1., 0.), (0., 0.5), (1., 1.)]),
        '\u{e0b3}' => line(&[(1., 0.), (0., 0.5), (1., 1.)]),
        '\u{e0b4}'..='\u{e0b7}' => {
            vec![Piece::Cap {
                is_left: character < '\u{e0b6}',
                is_filled: matches!(character, '\u{e0b4}' | '\u{e0b6}'),
            }]
        }
        '\u{e0b8}' => area(&[(0., 0.), (1., 1.), (0., 1.)]),
        '\u{e0b9}' | '\u{e0bf}' => line(&[(0., 0.), (1., 1.)]),
        '\u{e0ba}' => area(&[(1., 0.), (1., 1.), (0., 1.)]),
        '\u{e0bb}' | '\u{e0bd}' => line(&[(1., 0.), (0., 1.)]),
        '\u{e0bc}' => area(&[(0., 0.), (1., 0.), (0., 1.)]),
        '\u{e0be}' => area(&[(0., 0.), (1., 0.), (1., 1.)]),
        '\u{256d}'..='\u{2570}' => {
            let index = character as u32 - 0x256d;
            vec![Piece::Corner { is_right: index == 0 || index == 3, is_up: index >= 2 }]
        }
        '\u{2500}'..='\u{257f}' => {
            let Some(arms) = arms(character) else { return Vec::new() };
            let [above, right, below, left] = arms;
            let across = |weight: f32| band(x + width / 2., weight, height, scale);
            let along = |weight: f32| band(y + tall / 2., weight, height, scale);
            let (from, to) = (down(x), up(x + width));
            let rect = |x0: f32, y0: f32, x1: f32, y1: f32| Piece::Rect(Rect::new(x0, y0, x1 - x0, y1 - y0));
            // Each line reaches over the widest one that crosses it, so that corners are closed.
            let widest = arms.into_iter().fold(0., f32::max);
            let or_widest = |weight: f32| if weight > 0. { weight } else { widest };
            let vertical = across(or_widest(above.max(below)));
            let horizontal = along(or_widest(left.max(right)));
            let mut pieces = Vec::new();
            let upright = |weight: f32, top: f32, bottom: f32| {
                let (start, size) = across(weight);
                rect(start, top, start + size, bottom)
            };
            let level = |weight: f32, start: f32, end: f32| {
                let (top, size) = along(weight);
                rect(start, top, end, top + size)
            };
            if above > 0. && above == below {
                pieces.push(upright(above, y, y + tall));
            } else {
                if above > 0. {
                    pieces.push(upright(above, y, horizontal.0 + horizontal.1));
                }
                if below > 0. {
                    pieces.push(upright(below, horizontal.0, y + tall));
                }
            }
            if left > 0. && left == right {
                pieces.push(level(left, from, to));
            } else {
                if left > 0. {
                    pieces.push(level(left, from, vertical.0 + vertical.1));
                }
                if right > 0. {
                    pieces.push(level(right, vertical.0, to));
                }
            }
            pieces
        }
        _ => Vec::new(),
    }
}

/// How thick the lines to the four edges are.
fn arms(character: char) -> Option<[f32; 4]> {
    let arms = LINES.split_ascii_whitespace().nth((character as usize).checked_sub(0x2500)?)?;
    let mut weights = arms.bytes().filter(u8::is_ascii_digit).map(|digit| f32::from(digit - b'0'));
    Some([weights.next()?, weights.next()?, weights.next()?, weights.next()?])
}

#[cfg(test)]
mod tests {
    use r3code_core::terminal::screen::is_shape;

    use super::*;

    const PLACE: Rect = Rect::new(7.2, 16., 7.2, 16.);

    fn rects(character: char, place: Rect) -> Vec<Rect> {
        let only = |piece| if let Piece::Rect(rect) = piece { rect } else { panic!("{character} has no rects") };
        pieces(character, place, 16., 1.).into_iter().map(only).collect()
    }

    #[test]
    fn every_shape_can_be_drawn() {
        for character in ('\u{2500}'..='\u{259f}').chain('\u{e0b0}'..='\u{e0bf}') {
            assert_eq!(!pieces(character, PLACE, 16., 1.).is_empty(), is_shape(character), "{character:?}");
        }
    }

    #[test]
    fn lines_meet_their_neighbors() {
        let next = Rect { x: PLACE.x + PLACE.width, ..PLACE };
        let (left, right) = (rects('─', PLACE)[0], rects('─', next)[0]);
        assert!(left.x + left.width >= right.x);
        assert_eq!((left.y, left.height), (right.y, right.height));
        // The corner has both lines, and they close it.
        let corner = rects('┌', PLACE);
        assert_eq!(corner.len(), 2);
        assert_eq!((corner[0].y, corner[1].x), (corner[1].y, corner[0].x));
        assert_eq!(corner[0].y + corner[0].height, 32.);
    }

    #[test]
    fn blocks_fill_their_part() {
        assert_eq!(rects('█', PLACE), [Rect::new(7., 16., 8., 16.)]);
        assert_eq!(rects('▂', PLACE), [Rect::new(7., 28., 8., 4.)]);
        assert_eq!(rects('▌', Rect::new(0., 0., 8., 16.)), [Rect::new(0., 0., 4., 16.)]);
        assert_eq!(rects('▚', Rect::new(0., 0., 8., 16.)).len(), 2);
    }
}
