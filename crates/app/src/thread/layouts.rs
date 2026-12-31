//! Keeps laid out documents, so that scrolling only paints.

use std::{rc::Rc, sync::Arc};

use r3code_core::markdown::Block;
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use crate::canvas::Canvas;

/// How many layouts there are at most. Far fewer fit on a screen.
const MOST: usize = 512;

/// Layouts by the address of their first block, which they keep where it is.
#[derive(Default)]
pub struct Layouts {
    entries: FxHashMap<usize, Entry>,
    /// Counts how often a layout was used.
    uses: u64,
}

struct Entry {
    blocks: SmallVec<[Arc<Block>; 1]>,
    width: f32,
    canvas: Rc<Canvas>,
    /// How many images had arrived when it was laid out.
    images: u64,
    used_at: u64,
}

impl Layouts {
    /// The layout of these blocks, unless an image has arrived that it was waiting for.
    pub fn get(&mut self, blocks: &[Arc<Block>], width: f32, images: u64) -> Option<Rc<Canvas>> {
        let entry = self.entries.get_mut(&key(blocks)?)?;
        let is_same = entry.width == width
            && entry.blocks.len() == blocks.len()
            && entry.blocks.iter().zip(blocks).all(|(own, other)| Arc::ptr_eq(own, other));
        if !is_same || (entry.canvas.is_waiting && entry.images != images) {
            return None;
        }
        self.uses += 1;
        entry.used_at = self.uses;
        Some(entry.canvas.clone())
    }

    pub fn insert(&mut self, blocks: &[Arc<Block>], width: f32, images: u64, canvas: Rc<Canvas>) {
        let Some(key) = key(blocks) else { return };
        if self.entries.len() >= MOST {
            let mut uses: Vec<u64> = self.entries.values().map(|entry| entry.used_at).collect();
            let middle = *uses.select_nth_unstable(MOST / 2).1;
            self.entries.retain(|_, entry| entry.used_at > middle);
        }
        self.uses += 1;
        let blocks = blocks.iter().cloned().collect();
        self.entries.insert(key, Entry { blocks, width, canvas, images, used_at: self.uses });
    }
}

fn key(blocks: &[Arc<Block>]) -> Option<usize> {
    blocks.first().map(|block| Arc::as_ptr(block).addr())
}

#[cfg(test)]
mod tests {
    use r3code_core::markdown::{Document, Flavor};

    use super::*;

    fn blocks(text: &str) -> Vec<Arc<Block>> {
        Document::parse(&text.into(), Flavor::Reply, None).blocks
    }

    #[test]
    fn layouts_belong_to_blocks_and_a_width() {
        let mut layouts = Layouts::default();
        let (first, second) = (blocks("One\n\nTwo"), blocks("One\n\nTwo"));
        layouts.insert(&first, 100., 0, Rc::default());
        assert!(layouts.get(&first, 100., 5).is_some());
        assert!(layouts.get(&first, 90., 0).is_none());
        assert!(layouts.get(&first[..1], 100., 0).is_none());
        assert!(layouts.get(&second, 100., 0).is_none());
        assert!(layouts.get(&[], 100., 0).is_none());
    }

    #[test]
    fn layouts_that_wait_for_images_are_redone() {
        let mut layouts = Layouts::default();
        let blocks = blocks("Text");
        layouts.insert(&blocks, 100., 3, Rc::new(Canvas { is_waiting: true, ..Canvas::default() }));
        assert!(layouts.get(&blocks, 100., 3).is_some());
        assert!(layouts.get(&blocks, 100., 4).is_none());
    }

    #[test]
    fn the_layouts_used_last_stay() {
        let mut layouts = Layouts::default();
        let (old, shown) = (blocks("Old"), blocks("Shown"));
        layouts.insert(&old, 100., 0, Rc::default());
        layouts.insert(&shown, 100., 0, Rc::default());
        for index in 0..2 * MOST {
            assert!(layouts.get(&shown, 100., 0).is_some());
            layouts.insert(&blocks(&format!("Text {index}")), 100., 0, Rc::default());
            assert!(layouts.entries.len() <= MOST);
        }
        assert!(layouts.get(&old, 100., 0).is_none());
    }
}
