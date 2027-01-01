//! Opening the pictures of a thread.

use std::sync::Arc;

use gpui::{App, ClickEvent, Context, EventEmitter, SharedString, Window};
use r3code_core::{
    client::{Asset, ImageRequest},
    markdown::{Block, images},
    model::{Attachment, Dimensions},
    raster::{Fit, Space},
    timeline::{Kind, RowId, ViewedImage},
};

use super::{ThreadView, media, space};
use crate::{
    composer,
    document::MAX_IMAGE,
    images::Loaded,
    ui,
    viewer::{Gallery, Shown},
};

impl EventEmitter<Gallery> for ThreadView {}

impl ThreadView {
    /// What clicking a picture in a document of a row does.
    pub(super) fn opens_picture(
        &self,
        row: &RowId,
        cx: &Context<Self>,
    ) -> impl Fn(&str, &mut Window, &mut App) + 'static + use<> {
        let (view, row) = (cx.weak_entity(), row.clone());
        move |source, window, cx| _ = view.update(cx, |this, cx| this.open_picture(&row, source, window, cx))
    }

    /// Opens a picture together with the others of the same reply or plan.
    fn open_picture(&self, row: &RowId, source: &str, window: &Window, cx: &mut Context<Self>) {
        let Some(clicked) = self.rows.iter().find(|other| other.id == *row) else { return };
        let space = space((MAX_IMAGE, MAX_IMAGE), Fit::Contain, window);
        let mut shown = Vec::new();
        let mut index = 0;
        let mut add = |id: &RowId, blocks: &[Arc<Block>]| {
            for image in images(blocks) {
                let Some(asset) = media(&image.source, self.thread.as_ref(), self.folder.as_deref()) else { continue };
                let is_clicked = id == row && &*image.source == source;
                let name = match image.alt.trim() {
                    "" => "image".into(),
                    alt => SharedString::new(alt),
                };
                let size = image.size.get().copied();
                if let Some(picture) = self.shown(asset, name, size, space, cx) {
                    if is_clicked {
                        index = shown.len();
                    }
                    shown.push(picture);
                }
            }
        };
        match &clicked.kind {
            Kind::Block { reply: clicked, .. } => {
                for other in &*self.rows {
                    if let Kind::Block { block, reply, .. } = &other.kind
                        && reply == clicked
                    {
                        add(&other.id, std::slice::from_ref(&block.0));
                    }
                }
            }
            Kind::Plan { document, .. } => add(row, &document.blocks),
            _ => {}
        }
        if !shown.is_empty() {
            cx.emit(Gallery { host: self.host(), shown, index, is_draft: false });
        }
    }

    /// Opens an image that the agent looked at, together with the others of the same steps.
    /// `height` is the most that it has in the row at `index`.
    pub(super) fn open_viewed(
        &self,
        index: usize,
        image: &ViewedImage,
        height: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        // The images of some steps stand below these.
        let group = self.rows[index.min(self.rows.len())..].iter().find_map(|row| match &row.kind {
            Kind::Images(images) if images.iter().any(|other| other.path == image.path) => Some(&**images),
            _ => None,
        });
        let space = space((composer::WIDTH, height), Fit::Contain, window);
        let mut opened = 0;
        let mut shown = Vec::new();
        for other in group.unwrap_or(std::slice::from_ref(image)).iter().filter(|other| !other.pending) {
            let name = SharedString::new(other.path.rsplit('/').next().unwrap_or_default());
            if let Some(picture) = self.shown(self.viewed_asset(other), name, other.dimensions, space, cx) {
                if other.path == image.path {
                    opened = shown.len();
                }
                shown.push(picture);
            }
        }
        if !shown.is_empty() {
            cx.emit(Gallery { host: self.host(), shown, index: opened, is_draft: false });
        }
    }

    /// What clicking one of the images of a prompt does.
    pub(super) fn opens_attachment(
        &self,
        images: &[Attachment],
        index: usize,
        cx: &Context<Self>,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static + use<> {
        let shown = images.iter().map(|image| Shown {
            asset: Asset::Attachment { attachment_id: image.id.clone() },
            name: ui::shared(&image.name),
            size: None,
            preview: None,
        });
        let gallery = Gallery { host: self.host(), shown: shown.collect(), index, is_draft: false };
        let view = cx.weak_entity();
        move |_, _, cx| _ = view.update(cx, |_, cx| cx.emit(gallery.clone()))
    }

    pub(super) fn viewed_asset(&self, image: &ViewedImage) -> Asset {
        let thread_id = self.thread.as_ref().map(|thread| thread.id.clone()).unwrap_or_default();
        Asset::MediaFile { thread_id, path: image.path.clone() }
    }

    /// `None` for an image that is known not to be there. `space` is what it has in the thread.
    fn shown(
        &self,
        asset: Asset,
        name: SharedString,
        size: Option<Dimensions>,
        space: Space,
        cx: &App,
    ) -> Option<Shown> {
        let request = ImageRequest { host: self.host(), asset, space };
        let preview = match self.images.read(cx).known(&request) {
            Some(Loaded::Missing) => return None,
            Some(Loaded::Ready(picture)) => Some(picture.clone()),
            Some(Loaded::Pending) | None => None,
        };
        let size = size.map(|size| (size.width, size.height)).filter(|size| size.0 > 0. && size.1 > 0.);
        Some(Shown { asset: request.asset, name, size, preview })
    }
}
