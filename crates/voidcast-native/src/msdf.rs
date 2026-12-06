//! Async MSDF glyph atlas contract.
//!
//! Decouples live render-thread glyph lookup from asynchronous `msdfgen` rasterization
//! so missing CJK/UI glyphs never stall the 60/120fps stage loop.

use std::collections::{HashMap, VecDeque};

/// Cache key uniquely identifying a rasterized MSDF glyph entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct GlyphKey {
    pub font_id: u32,
    pub glyph_id: u32,
    pub px_range_x10: u16,
    pub font_size_px: u16,
}

/// Allocated region in a paged MTSDF GPU texture atlas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtlasSlot {
    pub page: u16,
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
    pub ready: bool,
}

/// Non-blocking request/cache table for asynchronous glyph rasterization.
#[derive(Debug)]
pub struct MsdfAtlasContract {
    page_size: u16,
    max_pages: u16,
    cell_size: u16,
    cursor_page: u16,
    cursor_x: u16,
    cursor_y: u16,
    slots: HashMap<GlyphKey, AtlasSlot>,
    pending_queue: VecDeque<GlyphKey>,
}

impl MsdfAtlasContract {
    pub fn new(page_size: u16, cell_size: u16, max_pages: u16) -> Self {
        Self {
            page_size: page_size.max(cell_size).max(1),
            max_pages: max_pages.max(1),
            cell_size: cell_size.max(1),
            cursor_page: 0,
            cursor_x: 0,
            cursor_y: 0,
            slots: HashMap::new(),
            pending_queue: VecDeque::new(),
        }
    }

    /// Non-blocking lookup on the render thread: returns `Some(slot)` if already ready,
    /// or enqueues an async rasterization job once (deduplicated) and returns `None`.
    pub fn request_or_get(&mut self, key: GlyphKey) -> Option<AtlasSlot> {
        if let Some(slot) = self.slots.get(&key) {
            return if slot.ready { Some(*slot) } else { None };
        }
        let allocated = self.alloc_cell()?;
        self.slots.insert(key, allocated);
        self.pending_queue.push_back(key);
        None
    }

    /// Pops the next queued glyph key for an async worker thread.
    pub fn pop_pending(&mut self) -> Option<GlyphKey> {
        self.pending_queue.pop_front()
    }

    /// Marks an asynchronously rasterized glyph slot as uploaded and ready for GPU sampling.
    pub fn mark_ready(&mut self, key: GlyphKey) -> bool {
        if let Some(slot) = self.slots.get_mut(&key) {
            slot.ready = true;
            true
        } else {
            false
        }
    }

    pub fn pending_len(&self) -> usize {
        self.pending_queue.len()
    }

    pub fn cached_count(&self) -> usize {
        self.slots.len()
    }

    fn alloc_cell(&mut self) -> Option<AtlasSlot> {
        if self.cursor_page >= self.max_pages {
            return None;
        }
        let cell = self.cell_size as u32;
        let page = self.page_size as u32;

        if (self.cursor_x as u32) + cell > page {
            self.cursor_x = 0;
            let next_y = (self.cursor_y as u32) + cell;
            if next_y + cell > page {
                self.cursor_y = 0;
                self.cursor_page = self.cursor_page.saturating_add(1);
                if self.cursor_page >= self.max_pages {
                    return None;
                }
            } else {
                self.cursor_y = next_y as u16;
            }
        }
        if (self.cursor_y as u32) + cell > page {
            self.cursor_y = 0;
            self.cursor_x = 0;
            self.cursor_page = self.cursor_page.saturating_add(1);
            if self.cursor_page >= self.max_pages {
                return None;
            }
        }

        let slot = AtlasSlot {
            page: self.cursor_page,
            x: self.cursor_x,
            y: self.cursor_y,
            width: self.cell_size,
            height: self.cell_size,
            ready: false,
        };
        // Guaranteed `<= page_size <= u16::MAX` from the checks above.
        self.cursor_x = ((self.cursor_x as u32) + cell) as u16;
        Some(slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deduplicates_pending_requests_and_promotes_on_ready() {
        let mut atlas = MsdfAtlasContract::new(128, 64, 2);
        let key = GlyphKey {
            font_id: 1,
            glyph_id: 0x4E2D,
            px_range_x10: 40,
            font_size_px: 48,
        };

        assert!(atlas.request_or_get(key).is_none());
        // Repeated frame lookup before async completion must NOT duplicate queue entry.
        assert!(atlas.request_or_get(key).is_none());
        assert_eq!(atlas.pending_len(), 1);

        let job = atlas.pop_pending().unwrap();
        assert_eq!(job, key);
        assert!(atlas.mark_ready(job));

        let ready = atlas.request_or_get(key).unwrap();
        assert!(ready.ready);
        assert_eq!(ready.page, 0);
        assert_eq!(ready.width, 64);
    }

    #[test]
    fn u16_max_page_size_never_overflows_cursor() {
        let mut atlas = MsdfAtlasContract::new(u16::MAX, 64, 1);
        // Advance cursor right to the edge of u16::MAX without overflowing.
        atlas.cursor_x = u16::MAX - 32;
        atlas.cursor_y = u16::MAX - 32;
        assert!(atlas.request_or_get(GlyphKey {
            font_id: 1,
            glyph_id: 1,
            px_range_x10: 40,
            font_size_px: 48,
        }).is_none());
        assert_eq!(atlas.cached_count(), 0);
        assert_eq!(atlas.pending_len(), 0);
    }
}
