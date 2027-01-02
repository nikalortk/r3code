//! What a click on a link does. The window decides that, because it can show files itself.

use std::rc::Rc;

use gpui::{App, Global, Window};

/// Gets the address of the link that was clicked.
pub type OnLink = Rc<dyn Fn(&str, &mut Window, &mut App)>;

struct Links(OnLink);

impl Global for Links {}

pub fn follow(on_link: OnLink, cx: &mut App) {
    cx.set_global(Links(on_link));
}

pub fn open(url: &str, window: &mut Window, cx: &mut App) {
    match cx.try_global::<Links>().map(|links| links.0.clone()) {
        Some(on_link) => on_link(url, window, cx),
        None => cx.open_url(url),
    }
}
