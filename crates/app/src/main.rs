//! R3 Code's window.

mod art;
mod assets;
mod attachments;
mod canvas;
mod composer;
mod details;
mod document;
mod editor;
mod files;
mod filter_menu;
mod header;
mod images;
mod landing;
mod look;
mod menu;
mod model_picker;
mod project_picker;
mod root;
mod selectable;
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
    client::{self, Clients, Command, Options},
    model::{Host, Key},
};

use crate::{
    assets::Assets,
    look::{Families, Look},
    root::Root,
};

actions!(r3code, [Quit]);

fn main() {
    set_text_weight();
    let mut arguments = std::env::args().skip(1);
    let thread = arguments.next();
    if thread.as_deref() == Some("pair") {
        pair(&arguments.next().unwrap_or_default());
        return;
    }
    let thread = thread.map(|id| Key::new(Host::LOCAL, id));
    // The server answers and fontconfig looks up fonts while the window opens.
    let (clients, updates) = Clients::start(Options::from_env());
    clients.send(Host::LOCAL, Command::Open(thread.as_ref().map(|key| key.id.clone())));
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
        cx.open_window(options, move |window, cx| cx.new(|cx| Root::new(clients, updates, thread, look, window, cx)))
            .detach();
        cx.activate(true);
    });
}

/// Lets the app connect to T3 Code on another computer from the next start on.
fn pair(link: &str) {
    match client::pair(link) {
        Ok(paired) => println!("R3 Code will connect to {} from its next start on.", paired.label),
        Err(error) => {
            eprintln!("{error}");
            std::process::exit(1);
        }
    }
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
