//! R3 Code's window.

mod assets;
mod attachments;
mod canvas;
mod composer;
mod details;
mod document;
mod editor;
mod files;
mod header;
mod images;
mod landing;
mod model_picker;
mod project_picker;
mod root;
mod sidebar;
mod text;
mod theme;
mod thread;
mod ui;
mod viewer;

use gpui::{
    App, AppContext, Bounds, KeyBinding, TextRenderingMode, TitlebarOptions, WindowBounds, WindowDecorations,
    WindowOptions, actions, px, size,
};
use r3code_core::{
    client::{Client, Command, Options},
    model::Id,
};

use crate::{assets::Assets, root::Root, theme::Fonts};

actions!(r3code, [Quit]);

fn main() {
    set_text_weight();
    // The server answers and fontconfig looks up fonts while the window opens.
    let (client, updates) = Client::start(Options::from_env());
    let thread: Option<Id> = std::env::args().nth(1).map(Into::into);
    client.send(Command::Open(thread.clone()));
    let families = std::thread::spawn(theme::system_families);
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        let families = families.join().unwrap_or_default();
        let fonts = Fonts::choose(families, cx);
        cx.set_global(fonts);
        cx.set_text_rendering_mode(TextRenderingMode::Grayscale);
        cx.on_action(|_: &Quit, cx| cx.quit());
        editor::bind_keys(cx);
        root::bind_keys(cx);
        cx.bind_keys([KeyBinding::new(if cfg!(target_os = "macos") { "cmd-q" } else { "ctrl-q" }, Quit, None)]);
        cx.on_window_closed(|cx, _| cx.quit()).detach();
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(Bounds::centered(None, size(px(1512.), px(945.)), cx))),
            window_min_size: Some(size(px(720.), px(480.))),
            titlebar: Some(TitlebarOptions {
                title: Some("R3 Code".into()),
                appears_transparent: true,
                ..Default::default()
            }),
            window_decorations: Some(WindowDecorations::Server),
            app_id: Some("r3code".into()),
            ..Default::default()
        };
        cx.open_window(options, move |window, cx| cx.new(|cx| Root::new(client, updates, thread, window, cx))).detach();
        cx.activate(true);
    });
}

/// GPUI makes light text on a dark background heavier than the font has it. T3 Code does not, and
/// these variables are the only way to say so.
fn set_text_weight() {
    for (name, value) in [("GPUI_FONTS_GAMMA", "1.1"), ("GPUI_FONTS_GRAYSCALE_ENHANCED_CONTRAST", "0")] {
        if std::env::var_os(name).is_none() {
            // SAFETY: there are no other threads yet that could read the environment meanwhile.
            #[allow(unsafe_code)]
            unsafe {
                std::env::set_var(name, value);
            }
        }
    }
}
