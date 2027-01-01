//! Images from the server, decoded once for each size they show in.

use std::{sync::Arc, time::Instant};

use gpui::{AppContext, Context, RenderImage, Window};
use image::{Frame, RgbaImage};
use r3code_core::{
    client::{Clients, Command, ImageRequest},
    raster::{self, Pixels},
    sidebar::Monogram,
};
use rustc_hash::FxHashMap;
use smallvec::smallvec;

/// How much decoded images may take up before those seen least recently go.
const BUDGET: usize = 96 << 20;

#[derive(Clone)]
pub struct Picture {
    pub image: Arc<RenderImage>,
    /// The original's width and height.
    pub natural: (f32, f32),
}

impl Picture {
    pub fn new(pixels: Pixels) -> Option<Self> {
        let natural = (pixels.natural.0 as f32, pixels.natural.1 as f32);
        // GPUI reads the buffer as BGRA, whatever its type says.
        let buffer = RgbaImage::from_raw(pixels.width, pixels.height, pixels.bgra)?;
        Some(Self { image: Arc::new(RenderImage::new(smallvec![Frame::new(buffer)])), natural })
    }

    /// Whether the original has other pixels than this, or none at all because it is a drawing.
    pub fn is_scaled(&self) -> bool {
        let size = self.image.size(0);
        (size.width.0 as f32, size.height.0 as f32) != self.natural
    }

    fn bytes(&self) -> usize {
        self.image.as_bytes(0).map_or(0, <[u8]>::len)
    }
}

#[derive(Clone)]
pub enum Loaded {
    Pending,
    /// The server has no such image, or it can't be read.
    Missing,
    Ready(Picture),
}

pub struct Images {
    clients: Clients,
    entries: FxHashMap<ImageRequest, (Loaded, Instant)>,
    /// Drawings, by what they show and their side in pixels, and by how many looks came before.
    monograms: FxHashMap<(Monogram, u32, u32), Loaded>,
    look: u32,
    bytes: usize,
    arrived: u64,
}

impl Images {
    pub fn new(clients: Clients) -> Self {
        Self { clients, entries: FxHashMap::default(), monograms: FxHashMap::default(), look: 0, bytes: 0, arrived: 0 }
    }

    /// Returns the image, and asks for it when it is needed for the first time.
    pub fn get(&mut self, request: ImageRequest) -> Loaded {
        if let Some((loaded, seen_at)) = self.entries.get_mut(&request) {
            *seen_at = Instant::now();
            return loaded.clone();
        }
        self.clients.send(request.host, Command::LoadImage(request.clone()));
        self.entries.insert(request, (Loaded::Pending, Instant::now()));
        Loaded::Pending
    }

    /// Returns the image if it was asked for before.
    pub fn known(&self, request: &ImageRequest) -> Option<&Loaded> {
        self.entries.get(request).map(|(loaded, _)| loaded)
    }

    /// Frees the memory of an image that will hardly be needed again.
    pub fn forget(&mut self, request: &ImageRequest, window: &mut Window) {
        // One that is still to come would only be asked for twice.
        if let Some((Loaded::Ready(_), _)) = self.entries.get(request)
            && let Some((Loaded::Ready(picture), _)) = self.entries.remove(request)
        {
            self.bytes -= picture.bytes();
            _ = window.drop_image(picture.image);
        }
    }

    /// Returns a drawing of a project's letters, once it is there. `svg` describes it.
    pub fn monogram(
        &mut self,
        monogram: Monogram,
        side: u32,
        svg: impl FnOnce(&Monogram) -> String,
        cx: &mut Context<Self>,
    ) -> Loaded {
        let key = (monogram, side, self.look);
        if let Some(loaded) = self.monograms.get(&key) {
            return loaded.clone();
        }
        let svg = svg(&key.0);
        // Text in drawings needs the system's fonts, which take a moment to find.
        let drawing =
            cx.background_spawn(async move { raster::draw(svg.as_bytes(), |size| side as f32 / size.0).ok() });
        self.monograms.insert(key.clone(), Loaded::Pending);
        cx.spawn(async move |this, cx| {
            let loaded = drawing.await.and_then(Picture::new).map_or(Loaded::Missing, Loaded::Ready);
            _ = this.update(cx, |this, cx| {
                if this.look == key.2 {
                    this.monograms.insert(key, loaded);
                    cx.notify();
                }
            });
        })
        .detach();
        Loaded::Pending
    }

    /// Lets drawings be made again, with other colors.
    pub fn forget_monograms(&mut self, window: &mut Window) {
        self.look += 1;
        for (_, loaded) in self.monograms.drain() {
            if let Loaded::Ready(picture) = loaded {
                _ = window.drop_image(picture.image);
            }
        }
    }

    /// Goes up with every image that arrives, after which layouts with images may be outdated.
    pub fn arrived(&self) -> u64 {
        self.arrived
    }

    pub fn insert(
        &mut self,
        request: ImageRequest,
        pixels: Option<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let loaded = pixels.and_then(Picture::new).map_or(Loaded::Missing, Loaded::Ready);
        if let Loaded::Ready(picture) = &loaded {
            self.bytes += picture.bytes();
        }
        self.entries.insert(request, (loaded, Instant::now()));
        self.arrived += 1;
        while self.bytes > BUDGET && self.forget_one(window) {}
        cx.notify();
    }

    /// Drops the image that was not needed for the longest time, unless it shows now.
    fn forget_one(&mut self, window: &mut Window) -> bool {
        let ready = self.entries.iter().filter(|(_, (loaded, _))| matches!(loaded, Loaded::Ready(_)));
        let Some((request, (_, seen_at))) = ready.min_by_key(|(_, (_, seen_at))| *seen_at) else { return false };
        if seen_at.elapsed().as_secs() < 2 {
            return false;
        }
        let request = request.clone();
        self.forget(&request, window);
        true
    }
}
