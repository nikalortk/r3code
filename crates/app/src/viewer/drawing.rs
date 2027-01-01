//! Draws on an opened picture of a prompt, as T3 Code's `ImageAnnotationOverlay.tsx` does. The
//! picture stays where it is, and the tools are above it.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use gpui::{
    AppContext, Bounds, BoxShadow, ContentMask, Context, CursorStyle, DispatchPhase, Div, Entity, EventEmitter,
    FocusHandle, FontWeight, Hsla, InteractiveElement, IntoElement, KeyDownEvent, LineCap, LineJoin, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Path, PathBuilder, PathStyle, Pixels, Point, Render,
    Stateful, StatefulInteractiveElement, StrokeOptions, Styled, Task, Window, canvas, div, point,
    prelude::FluentBuilder, px, size,
};
use r3code_core::{
    attachment::File,
    drawing::{self, Arrow, Ink, Label, LabelColors, Line, Mark, Place, Step},
    raster::{self, Space},
    theme::{Color, css::Part},
};

use super::{BAR, GAP, pair, placed};
use crate::{
    assets::{Icon, icon},
    canvas::Rect,
    editor::{self, Editor},
    images::Picture,
    text::BODY_LINE,
    theme::{BLACK, Fonts, IntoHsla, WHITE, color, fade, hex, styled, theme},
};

/// How wide lines are on the screen, and how large text is.
const LINE: f32 = 4.;
const TEXT: f32 = 20.;
/// The field for a label's text.
const FIELD: (f32, f32) = (192., 30.);
/// Narrower windows show some tools without their names.
const NAMES_FROM: f32 = 1024.;
/// What is next to the tools at least.
const MARGIN: f32 = 56.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Draw,
    Arrow,
    Text,
    Erase,
}

impl Tool {
    const ALL: [Self; 4] = [Self::Draw, Self::Arrow, Self::Text, Self::Erase];

    fn of_key(key: &str) -> Option<Self> {
        match key {
            "d" => Some(Self::Draw),
            "a" => Some(Self::Arrow),
            "t" => Some(Self::Text),
            "e" => Some(Self::Erase),
            _ => None,
        }
    }

    fn look(self) -> (&'static str, Icon) {
        match self {
            Self::Draw => ("Draw", Icon::Pencil),
            Self::Arrow => ("Arrow", Icon::MoveUpRight),
            Self::Text => ("Text", Icon::Type),
            Self::Erase => ("Erase", Icon::Eraser),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Swatch {
    /// What buttons have in this theme.
    Theme,
    Color(u32),
}

impl Swatch {
    const ALL: [Self; 6] = [
        Self::Theme,
        Self::Color(0xef4444),
        Self::Color(0xf59e0b),
        Self::Color(0x22c55e),
        Self::Color(0xffffff),
        Self::Color(0x000000),
    ];

    fn color(self) -> Hsla {
        match self {
            Self::Theme => theme().primary,
            Self::Color(rgb) => hex(rgb),
        }
    }

    /// Letters have a line around them that they stand out from.
    fn label(self) -> LabelColors {
        let outline = match self {
            Self::Theme | Self::Color(0x000000) => Color { alpha: 0.85, ..Color::WHITE },
            Self::Color(_) => Color { alpha: 0.6, ..Color::BLACK },
        };
        LabelColors { text: color(self.color()), outline }
    }
}

/// A mark with what it takes to show it again.
struct Drawn {
    mark: Mark,
    shape: RefCell<Shape>,
}

#[derive(Default)]
struct Shape {
    /// Where the picture was and how many pixels the screen had when this was made.
    place: Option<(Rect, f32)>,
    /// The pieces of a line. When it gets longer, only the last one changes.
    paths: Vec<Path>,
    label: Option<(Picture, Bounds<Pixels>)>,
}

impl Drawn {
    fn new(mark: Mark) -> Self {
        Self { mark, shape: RefCell::default() }
    }

    /// `natural` is the picture's own width.
    fn paint(&self, frame: Rect, natural: f32, window: &mut Window) {
        let shape = &mut *self.shape.borrow_mut();
        let (scale, device) = (frame.width / natural, window.scale_factor());
        if shape.place != Some((frame, device)) {
            *shape = Shape { place: Some((frame, device)), ..Shape::default() };
        }
        let ink = match &self.mark {
            Mark::Line(line) => {
                shape.paths.pop();
                for piece in shape.paths.len()..line.pieces() {
                    shape.paths.extend(path(line.piece(piece), line.ink, frame, scale));
                }
                line.ink
            }
            Mark::Arrow(arrow) => {
                if shape.paths.is_empty() {
                    shape.paths.extend(path(arrow.steps(), arrow.ink, frame, scale));
                }
                arrow.ink
            }
            Mark::Label(label) => {
                if shape.label.is_none() {
                    let pixels = label.pixels(scale * device, (frame.x * device, frame.y * device));
                    shape.label = pixels.and_then(|(pixels, (left, top))| {
                        let place = Bounds::new(
                            point(px(left / device), px(top / device)),
                            size(px(pixels.width as f32 / device), px(pixels.height as f32 / device)),
                        );
                        Some((Picture::new(pixels)?, place))
                    });
                }
                if let Some((picture, place)) = &shape.label {
                    _ = window.paint_image(*place, *place, px(0.).into(), picture.image.clone(), 0, false);
                }
                return;
            }
        };
        for path in &shape.paths {
            window.paint_path(path.clone(), ink.color.into_hsla());
        }
    }
}

/// Makes a path for a picture that shows at a place and a scale.
fn path(steps: impl Iterator<Item = Step>, ink: Ink, frame: Rect, scale: f32) -> Option<Path> {
    let at = |(x, y): Place| point(px(frame.x + x * scale), px(frame.y + y * scale));
    let mut path = PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
        line_width: ink.width * scale,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..StrokeOptions::default()
    }));
    for step in steps {
        match step {
            Step::Move(to) => path.move_to(at(to)),
            Step::Line(to) => path.line_to(at(to)),
            Step::Curve { control, to } => path.curve_to(at(to), at(control)),
        }
    }
    path.build().ok()
}

/// What the pointer draws right now.
enum Stroke {
    Line(Drawn),
    Arrow { from: Place, ink: Ink, drawn: Option<Drawn> },
}

/// A label that is being written.
struct Draft {
    editor: Entity<Editor>,
    at: Place,
    size: f32,
    swatch: Swatch,
    text: String,
    /// `None` while there is nothing to see.
    drawn: Option<Drawn>,
}

enum Phase {
    Open,
    Saving(#[expect(dead_code, reason = "the work ends when this is dropped")] Task<()>),
    Failed,
}

pub enum DrawingEvent {
    /// The picture stays as it was.
    Exit,
    /// The marks are in this file, which looks like this.
    Flattened(Arc<File>, raster::Pixels),
}

pub struct Drawing {
    file: Arc<File>,
    /// Gets the focus back from the field for labels.
    home: FocusHandle,
    /// Where the picture is in the window.
    frame: Rect,
    /// The picture's own size.
    natural: (f32, f32),
    /// The space that the saved picture will have on the screen.
    space: Space,
    tool: Tool,
    swatch: Swatch,
    marks: Vec<Rc<Drawn>>,
    /// All marks as they were before each change.
    history: Vec<Vec<Rc<Drawn>>>,
    stroke: Option<Stroke>,
    label: Option<Draft>,
    phase: Phase,
}

impl EventEmitter<DrawingEvent> for Drawing {}

impl Drawing {
    pub fn new(file: Arc<File>, home: FocusHandle, space: Space, cx: &Context<Self>) -> Self {
        // The first label should not have to wait for them.
        cx.background_spawn(async { raster::load_fonts() }).detach();
        Self {
            file,
            home,
            frame: Rect::new(0., 0., 1., 1.),
            natural: (1., 1.),
            space,
            tool: Tool::Draw,
            swatch: Swatch::Theme,
            marks: Vec::new(),
            history: Vec::new(),
            stroke: None,
            label: None,
            phase: Phase::Open,
        }
    }

    /// Follows the picture. What is drawn on it moves along.
    pub fn place(&mut self, frame: Rect, natural: (f32, f32), space: Space) {
        (self.frame, self.natural, self.space) = (frame, natural, space);
    }

    /// Whether anything would be lost.
    pub fn is_dirty(&self) -> bool {
        !self.marks.is_empty()
            || self.stroke.is_some()
            || self.label.as_ref().is_some_and(|label| label.drawn.is_some())
            || self.is_saving()
    }

    pub fn space(&self) -> Space {
        self.space
    }

    pub fn is_saving(&self) -> bool {
        matches!(self.phase, Phase::Saving(_))
    }

    fn is_writing(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.label.as_ref().is_some_and(|label| label.editor.read(cx).is_focused(window))
    }

    fn commit(&mut self, marks: Vec<Rc<Drawn>>) {
        self.history.push(std::mem::replace(&mut self.marks, marks));
    }

    fn add(&mut self, drawn: Drawn) {
        let marks = self.marks.iter().cloned().chain([drawn.into()]).collect();
        self.commit(marks);
    }

    /// How many of the picture's pixels one of the window's stands for.
    fn scale(&self) -> f32 {
        self.natural.0 / self.frame.width
    }

    /// A place in the window as one in the picture.
    fn in_picture(&self, at: Point<Pixels>) -> Place {
        let (x, y) = pair(at);
        let scaled = |way: f32| (way * self.scale() * 10.).round() / 10.;
        (scaled(x - self.frame.x), scaled(y - self.frame.y))
    }

    fn select(&mut self, tool: Tool, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_label(window, cx);
        self.tool = tool;
        cx.notify();
    }

    fn select_color(&mut self, swatch: Swatch, window: &mut Window, cx: &mut Context<Self>) {
        self.swatch = swatch;
        if self.tool == Tool::Erase {
            self.tool = Tool::Draw;
        }
        if let Some(label) = &mut self.label {
            label.swatch = swatch;
            label.editor.clone().update(cx, |editor, cx| editor.focus(window, cx));
            self.draw_label(cx);
        }
        cx.notify();
    }

    fn undo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.label.is_some() {
            self.drop_label(window, cx);
        } else if !self.is_saving()
            && self.stroke.is_none()
            && let Some(marks) = self.history.pop()
        {
            self.marks = marks;
        }
        cx.notify();
    }

    /// Writes the marks into the picture, unless there are none.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_saving() || self.stroke.is_some() {
            return;
        }
        self.finish_label(window, cx);
        if self.marks.is_empty() {
            cx.emit(DrawingEvent::Exit);
            return;
        }
        let (file, space) = (self.file.clone(), self.space);
        let marks: Vec<Mark> = self.marks.iter().map(|drawn| drawn.mark.clone()).collect();
        let flat = cx.background_spawn(async move { drawing::flatten(&file, &marks, space) });
        self.phase = Phase::Saving(cx.spawn(async move |this, cx| {
            let flat = flat.await;
            _ = this.update(cx, |this, cx| match flat {
                Ok((file, pixels)) => cx.emit(DrawingEvent::Flattened(file.into(), pixels)),
                Err(_) => this.fail(cx),
            });
        }));
        cx.notify();
    }

    /// Says that the new picture could not take the old one's place.
    pub fn fail(&mut self, cx: &mut Context<Self>) {
        self.phase = Phase::Failed;
        cx.notify();
    }

    fn start_label(&mut self, at: Place, window: &mut Window, cx: &mut Context<Self>) {
        let editor = cx.new(|cx| Editor::line_of_size(12., window, cx));
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        // This also happens when the caret blinks.
        cx.observe(&editor, |this, editor, cx| {
            let Some(label) = this.label.as_mut().filter(|label| label.editor == editor) else { return };
            let editor = editor.read(cx);
            if label.text != editor.draft().text() {
                label.text = editor.draft().text().to_owned();
                this.draw_label(cx);
            }
            cx.notify();
        })
        .detach();
        let (size, swatch) = (TEXT * self.scale(), self.swatch);
        self.label = Some(Draft { editor, at, size, swatch, text: String::new(), drawn: None });
    }

    fn draw_label(&mut self, cx: &Context<Self>) {
        if let Some(Draft { at, size, swatch, text, drawn, .. }) = &mut self.label {
            let family = &Fonts::get(cx).system;
            let label = Label::new(text, *at, *size, swatch.label(), family, self.natural);
            *drawn = label.map(|label| Drawn::new(Mark::Label(label)));
        }
    }

    fn finish_label(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let drawn = self.label.as_mut().and_then(|label| label.drawn.take());
        self.drop_label(window, cx);
        if let Some(drawn) = drawn {
            self.add(drawn);
        }
    }

    fn drop_label(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.label.take().is_some() {
            window.focus(&self.home, cx);
            cx.notify();
        }
    }

    /// Returns whether the key has done something here, or belongs to the field for labels.
    pub fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let key = &*event.keystroke.key;
        let modifiers = event.keystroke.modifiers;
        if key == "escape" {
            if self.label.is_some() {
                self.drop_label(window, cx);
            } else if !self.is_saving() {
                cx.emit(DrawingEvent::Exit);
            }
            return true;
        }
        if self.is_writing(window, cx) {
            if key == "enter" {
                self.finish_label(window, cx);
            }
            return true;
        }
        if modifiers.modified() {
            let is_undo = key == "z" && modifiers == gpui::Modifiers::secondary_key(cx);
            if is_undo {
                self.undo(window, cx);
            }
            return is_undo;
        }
        if key == "enter" {
            self.save(window, cx);
            return true;
        }
        let tool = Tool::of_key(key);
        if let Some(tool) = tool {
            self.select(tool, window, cx);
        }
        tool.is_some()
    }

    fn press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // What is around the picture must not take the focus from the field for labels.
        window.prevent_default();
        cx.stop_propagation();
        if self.is_saving() || self.stroke.is_some() {
            return;
        }
        let at = self.in_picture(event.position);
        let ink = Ink { color: color(self.swatch.color()), width: LINE * self.scale() };
        match self.tool {
            Tool::Draw => self.stroke = Some(Stroke::Line(Drawn::new(Mark::Line(Line::new(at, ink))))),
            Tool::Arrow => self.stroke = Some(Stroke::Arrow { from: at, ink, drawn: None }),
            Tool::Text => {
                self.finish_label(window, cx);
                self.start_label(at, window, cx);
            }
            Tool::Erase => {
                if let Some(index) = drawing::hit(self.marks.iter().map(|drawn| &drawn.mark), at) {
                    let mut marks = self.marks.clone();
                    marks.remove(index);
                    self.commit(marks);
                }
            }
        }
        cx.notify();
    }

    fn drag(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let (at, natural) = (self.in_picture(at), self.natural);
        match &mut self.stroke {
            Some(Stroke::Line(Drawn { mark: Mark::Line(line), .. })) => line.push(at),
            Some(Stroke::Arrow { from, ink, drawn }) => {
                *drawn = Arrow::new(*from, at, *ink, natural).map(|arrow| Drawn::new(Mark::Arrow(arrow)));
            }
            _ => return,
        }
        cx.notify();
    }

    /// Keeps what was just drawn, if it is anything.
    fn release(&mut self, cx: &mut Context<Self>) {
        let drawn = match self.stroke.take() {
            Some(Stroke::Line(drawn)) => {
                let is_empty = matches!(&drawn.mark, Mark::Line(line) if line.is_empty());
                (!is_empty).then_some(drawn)
            }
            Some(Stroke::Arrow { drawn, .. }) => drawn,
            None => return,
        };
        if let Some(drawn) = drawn {
            self.add(drawn);
        }
        cx.notify();
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &Context<Self>) {
        let live = match &self.stroke {
            Some(Stroke::Line(drawn)) => Some(drawn),
            Some(Stroke::Arrow { drawn, .. }) => drawn.as_ref(),
            None => None,
        };
        let label = self.label.as_ref().and_then(|label| label.drawn.as_ref());
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for drawn in self.marks.iter().map(|drawn| &**drawn).chain(label).chain(live) {
                drawn.paint(self.frame, self.natural.0, window);
            }
        });
        if self.stroke.is_none() {
            return;
        }
        // Also when the pointer has left the picture, or is on the tools.
        let drawing = cx.entity().downgrade();
        window.on_mouse_event({
            let drawing = drawing.clone();
            move |event: &MouseMoveEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    _ = drawing.update(cx, |drawing, cx| {
                        if event.dragging() {
                            drawing.drag(event.position, cx);
                        } else {
                            // It was let go somewhere else.
                            drawing.release(cx);
                        }
                    });
                }
            }
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                _ = drawing.update(cx, |drawing, cx| {
                    if let Some(Stroke::Arrow { .. }) = drawing.stroke {
                        drawing.drag(event.position, cx);
                    }
                    drawing.release(cx);
                });
            }
        });
    }

    fn surface(&self, cx: &Context<Self>) -> Div {
        let drawing = cx.entity();
        let paint = move |bounds, (), window: &mut Window, cx: &mut gpui::App| {
            drawing.update(cx, |drawing, cx| drawing.paint(bounds, window, cx));
        };
        placed(self.frame)
            .occlude()
            .cursor(match self.tool {
                Tool::Draw | Tool::Arrow => CursorStyle::Crosshair,
                Tool::Text => CursorStyle::IBeam,
                Tool::Erase => CursorStyle::PointingHand,
            })
            .on_mouse_down(MouseButton::Left, cx.listener(Self::press))
            .child(canvas(|_, _, _| (), paint).size_full())
    }

    /// The field for a label's text, below or above the place where the label goes.
    fn field(&self, draft: &Draft, window: &Window, cx: &Context<Self>) -> Div {
        let Draft { editor, at, text, .. } = draft;
        let (left, top) = field_place(self.frame, (at.0 / self.natural.0, at.1 / self.natural.1));
        let is_focused = editor.read(cx).is_focused(window);
        let ring = BoxShadow {
            color: fade(theme().focus, 0.24),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(4.),
            inset: true,
        };
        let edge = (FIELD.1 - 2. - BODY_LINE) / 2. - editor::EDGE;
        let hint = div().absolute().left(px(editor::EDGE)).top(px(editor::EDGE)).text_color(theme().muted);
        let field = div()
            .flex()
            .size_full()
            .px(px(9. - editor::EDGE))
            .pt(px(edge))
            .rounded(px(theme().round(6.)))
            .border_1()
            .border_color(if is_focused { theme().focus } else { theme().button_edge })
            .bg(theme().button)
            .when(is_focused, |field| field.shadow(vec![ring]))
            .text_size(px(12.))
            .line_height(px(BODY_LINE))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .when(text.is_empty(), |field| field.child(hint.child("Text label")))
                    .child(editor.clone()),
            );
        placed(Rect::new(left, top, FIELD.0, FIELD.1))
            .occlude()
            .rounded(px(theme().round(6.)))
            .bg(theme().preview)
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .child(field)
    }

    fn tools(&self, window: &Window, cx: &Context<Self>) -> Div {
        let width = f32::from(window.viewport_size().width);
        let has_names = width >= NAMES_FROM;
        let tools = Tool::ALL.map(|tool| {
            let (name, symbol) = tool.look();
            tool_button(name, symbol, has_names || matches!(tool, Tool::Draw | Tool::Erase), self.tool == tool)
                .on_click(cx.listener(move |this, _, window, cx| this.select(tool, window, cx)))
        });
        let swatches = Swatch::ALL.iter().enumerate().map(|(index, &swatch)| {
            let dot = div()
                .size(px(16.))
                .rounded(px(theme().circle(16.)))
                .border_1()
                .border_color(crate::theme::cover(swatch.color(), fade(theme().foreground, 0.2)))
                .bg(swatch.color());
            div()
                .id(("swatch", index))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(28.))
                .rounded(px(theme().round(6.)))
                .cursor_pointer()
                .when(self.swatch == swatch, |button| button.bg(theme().accent))
                .hover(|style| style.bg(theme().accent))
                .on_click(cx.listener(move |this, _, window, cx| this.select_color(swatch, window, cx)))
                .child(dot)
        });
        let can_undo = (self.label.is_some() || !self.history.is_empty()) && !self.is_saving();
        let undo = text_button("undo-drawing")
            .gap(px(6.))
            .text_color(theme().foreground)
            .child(icon(Icon::Undo, 16., theme().muted).mx(px(-2.)))
            .child("Undo")
            .map(|button| {
                if !can_undo {
                    return button.opacity(0.64);
                }
                let click = cx.listener(|this, _, window, cx| this.undo(window, cx));
                button.cursor_pointer().hover(|style| style.bg(theme().accent)).on_click(click)
            });
        let primary = theme().primary;
        let done = styled(text_button("save-drawing").border_color(primary).bg(primary), Part::Button)
            .text_color(theme().primary_text)
            .child("Done")
            .map(|button| {
                if self.is_saving() {
                    return button.opacity(0.64);
                }
                let click = cx.listener(|this, _, window, cx| this.save(window, cx));
                button.cursor_pointer().hover(|style| style.bg(fade(primary, 0.9))).on_click(click)
            });
        let row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_center()
            .gap(px(4.))
            .child(div().flex().flex_none().gap(px(2.)).children(tools))
            .child(div().flex().flex_none().items_center().px(px(4.)).children(swatches))
            .child(undo)
            .child(done);
        let problem = matches!(self.phase, Phase::Failed).then(|| {
            div()
                .px(px(8.))
                .pb(px(4.))
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(theme().dot_failed)
                .child("The drawing could not be saved. Try again or cancel.")
        });
        let shadow = |below: f32, blur: f32, spread: f32| BoxShadow {
            color: fade(BLACK, 0.1),
            offset: point(px(0.), px(below)),
            blur_radius: px(blur),
            spread_radius: px(spread),
            inset: false,
        };
        div()
            .occlude()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(4.))
            .max_w(px(width - 2. * MARGIN))
            .p(px(4.))
            .rounded(px(theme().round(8.)))
            .border_1()
            .border_color(theme().border)
            .bg(fade(theme().preview, 0.95))
            .shadow(vec![shadow(10., 15., -3.), shadow(4., 6., -4.)])
            .text_size(px(14.))
            .line_height(px(20.))
            // The field for labels keeps the focus.
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .child(row)
            .children(problem)
    }
}

impl Render for Drawing {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let below = f32::from(window.viewport_size().height) - self.frame.y + GAP;
        let tools = div().absolute().left_0().right_0().bottom(px(below)).flex().justify_center();
        div()
            .absolute()
            .inset_0()
            .child(self.surface(cx))
            .children(self.label.as_ref().map(|label| self.field(label, window, cx)))
            .child(tools.child(self.tools(window, cx)))
    }
}

/// Where the field for a label's text goes. `at` is the label's place in the picture, from 0 to 1.
fn field_place(frame: Rect, at: Place) -> Place {
    let (x, y) = (at.0 * frame.width, at.1 * frame.height);
    let left = x.min(frame.width - FIELD.0).max(0.);
    let top = if at.1 > 0.5 { (y - 36.).max(0.) } else { y + 28. };
    (frame.x + left, frame.y + top)
}

fn text_button(id: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(28.))
        .px(px(9.))
        .rounded(px(theme().corner(Part::Button, 8.)))
        .border_1()
        .border_color(fade(WHITE, 0.))
        .font_weight(FontWeight::MEDIUM)
}

fn tool_button(name: &'static str, symbol: Icon, has_name: bool, is_chosen: bool) -> Stateful<Div> {
    div()
        .id(name)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(28.))
        .min_w(px(28.))
        .px(px(6.))
        .gap(px(8.))
        .rounded(px(theme().round(8.)))
        .cursor_pointer()
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme().foreground)
        .hover(|style| style.bg(theme().accent))
        .when(is_chosen, |button| button.bg(fade(theme().button_edge, 0.64)))
        .child(icon(symbol, 16., fade(theme().foreground, 0.8)).mx(px(-2.)))
        .when(has_name, |button| button.child(name))
}

/// The button that takes the place of the one that closes the picture.
pub(super) fn cancel_place(window: (f32, f32), part: f32) -> Rect {
    Rect::new(window.0 * (1. + part) / 2. - 1. - BAR, window.1 * (1. - part) / 2. + 1., BAR, BAR)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_field_for_labels_stays_at_the_picture() {
        let frame = Rect::new(100., 50., 400., 300.);
        assert_eq!(field_place(frame, (0.25, 0.25)), (200., 153.));
        // In the lower half it is above the label, so that it doesn't leave the window.
        assert_eq!(field_place(frame, (0.9, 0.9)), (308., 284.));
        assert_eq!(field_place(Rect::new(100., 50., 90., 30.), (0.5, 0.6)), (100., 50.));
    }

    #[test]
    fn keys_choose_tools() {
        let tools = ["d", "a", "t", "e"].map(Tool::of_key);
        assert_eq!(tools, Tool::ALL.map(Some));
        assert_eq!(Tool::of_key("x"), None);
    }
}
