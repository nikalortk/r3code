//! R3 Code's window.

mod add_project;
mod art;
mod assets;
mod attachments;
mod browser;
mod canvas;
mod code_editor;
mod composer;
mod confirm;
mod details;
mod dialog;
mod document;
mod editor;
mod explorer;
mod file_view;
mod files;
mod filter_menu;
mod header;
mod images;
mod landing;
mod links;
mod look;
mod menu;
mod model_picker;
mod panes;
mod project_picker;
mod right_panel;
mod root;
mod selectable;
mod shapes;
mod sidebar;
mod terminal;
mod text;
mod theme;
mod thread;
mod ui;
mod usage;
mod viewer;

use gpui::{
    App, AppContext, Bounds, KeyBinding, TextRenderingMode, TitlebarOptions, WindowBounds, WindowDecorations,
    WindowOptions, actions, px, size,
};
use r3code_core::{
    client::{Client, Command, Options},
    model::Id,
};

use crate::{
    assets::Assets,
    look::{Families, Look},
    root::Root,
};

actions!(r3code, [Quit]);

fn main() {
    set_text_weight();
    // The server answers and fontconfig looks up fonts while the window opens.
    let (client, updates) = Client::start(Options::from_env());
    let thread: Option<Id> = std::env::args().nth(1).map(Into::into);
    client.send(Command::Open(thread.clone()));
    let families = std::thread::spawn(Families::of_this_computer);
    let text_scale = std::thread::spawn(look::text_scale);
    let mut themes = r3code_core::theme::follow();
    gpui_platform::application().with_assets(Assets).run(move |cx: &mut App| {
        // Reading the theme takes about a millisecond, and without it the window would open in
        // other colors.
        let choice = themes.blocking_recv().unwrap_or_default();
        let look = Look::new(choice, themes, families.join().unwrap_or_default(), text_scale.join().unwrap_or(1.));
        look.apply(cx);
        cx.set_text_rendering_mode(TextRenderingMode::Grayscale);
        cx.on_action(|_: &Quit, cx| cx.quit());
        editor::bind_keys(cx);
        code_editor::bind_keys(cx);
        root::bind_keys(cx);
        terminal::bind_keys(cx);
        browser::bind_keys(cx);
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
        cx.open_window(options, move |window, cx| cx.new(|cx| Root::new(client, updates, thread, look, window, cx)))
            .detach();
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
