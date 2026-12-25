//! Shaped text that outlives a frame. GPUI keeps a line's shaping only while
//! each frame uses it, so a kept-alive page coming back, or anything showing
//! text it showed a while ago, shapes all of it again through the platform.
//! [`CachedTextSystem`] remembers the lines shaped recently, whichever frame
//! asked for them.

use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{Arc, Mutex},
};

use anyhow::Result;
use gpui::{
    Bounds, DevicePixels, Font, FontId, FontMetrics, FontRun, GlyphId, Hsla, LineLayout,
    MissingGlyphSink, Pixels, PlatformTextSystem, RenderGlyphParams, ShapedRun, Size,
    TextRenderingMode,
};

/// How many distinct lines a generation holds before the older one is
/// dropped: a few pages' worth, so every page's text survives a round of
/// page switches while memory stays bounded.
const GENERATION: usize = 4096;

#[derive(PartialEq, Eq, Hash)]
struct Key {
    text: String,
    font_size: Pixels,
    runs: Vec<FontRun>,
}

/// The lines shaped lately, in two generations: a line found in the older
/// one moves to the newer, and when the newer fills up the older goes.
#[derive(Default)]
struct Lines {
    current: HashMap<Key, Arc<LineLayout>>,
    previous: HashMap<Key, Arc<LineLayout>>,
}

impl Lines {
    fn get(&mut self, key: &Key) -> Option<Arc<LineLayout>> {
        if let Some(line) = self.current.get(key) {
            return Some(line.clone());
        }
        let (key, line) = self.previous.remove_entry(key)?;
        self.insert(key, line.clone());
        Some(line)
    }

    fn insert(&mut self, key: Key, line: Arc<LineLayout>) {
        if self.current.len() >= GENERATION {
            self.previous = std::mem::take(&mut self.current);
        }
        self.current.insert(key, line);
    }
}

fn copy(line: &LineLayout) -> LineLayout {
    LineLayout {
        font_size: line.font_size,
        width: line.width,
        ascent: line.ascent,
        descent: line.descent,
        runs: line
            .runs
            .iter()
            .map(|run| ShapedRun {
                font_id: run.font_id,
                glyphs: run.glyphs.clone(),
            })
            .collect(),
        len: line.len,
    }
}

pub struct CachedTextSystem {
    lines: Mutex<Lines>,
    inner: Arc<dyn PlatformTextSystem>,
}

impl CachedTextSystem {
    pub fn new(inner: Arc<dyn PlatformTextSystem>) -> Self {
        Self {
            lines: Mutex::default(),
            inner,
        }
    }

    fn lines(&self) -> std::sync::MutexGuard<'_, Lines> {
        self.lines
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

// As for the platform: a default would hide the text system's own version.
#[warn(clippy::missing_trait_methods)]
impl PlatformTextSystem for CachedTextSystem {
    fn layout_line(&self, text: &str, font_size: Pixels, runs: &[FontRun]) -> LineLayout {
        let key = Key {
            text: text.to_owned(),
            font_size,
            runs: runs.to_vec(),
        };
        if let Some(line) = self.lines().get(&key) {
            return copy(&line);
        }
        let line = self.inner.layout_line(text, font_size, runs);
        self.lines().insert(key, Arc::new(copy(&line)));
        line
    }

    fn add_fonts(&self, fonts: Vec<Cow<'static, [u8]>>) -> Result<()> {
        // A new font can change which font shapes a character.
        *self.lines() = Lines::default();
        self.inner.add_fonts(fonts)
    }

    fn set_missing_glyph_sink(&self, sink: Option<Arc<dyn MissingGlyphSink>>) {
        self.inner.set_missing_glyph_sink(sink)
    }

    fn all_font_names(&self) -> Vec<String> {
        self.inner.all_font_names()
    }

    fn font_id(&self, descriptor: &Font) -> Result<FontId> {
        self.inner.font_id(descriptor)
    }

    fn prewarm_fonts(&self, font_ids: &[FontId]) {
        self.inner.prewarm_fonts(font_ids)
    }

    fn font_metrics(&self, font_id: FontId) -> FontMetrics {
        self.inner.font_metrics(font_id)
    }

    fn typographic_bounds(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Bounds<f32>> {
        self.inner.typographic_bounds(font_id, glyph_id)
    }

    fn advance(&self, font_id: FontId, glyph_id: GlyphId) -> Result<Size<f32>> {
        self.inner.advance(font_id, glyph_id)
    }

    fn glyph_for_char(&self, font_id: FontId, ch: char) -> Option<GlyphId> {
        self.inner.glyph_for_char(font_id, ch)
    }

    fn glyph_raster_bounds(&self, params: &RenderGlyphParams) -> Result<Bounds<DevicePixels>> {
        self.inner.glyph_raster_bounds(params)
    }

    fn rasterize_glyph(
        &self,
        params: &RenderGlyphParams,
        raster_bounds: Bounds<DevicePixels>,
    ) -> Result<(Size<DevicePixels>, Vec<u8>)> {
        self.inner.rasterize_glyph(params, raster_bounds)
    }

    fn recommended_rendering_mode(&self, font_id: FontId, font_size: Pixels) -> TextRenderingMode {
        self.inner.recommended_rendering_mode(font_id, font_size)
    }

    fn glyph_dilation_for_color(&self, color: Hsla) -> u8 {
        self.inner.glyph_dilation_for_color(color)
    }
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::*;

    fn key(text: &str) -> Key {
        Key {
            text: text.to_owned(),
            font_size: px(14.),
            runs: vec![FontRun {
                len: text.len(),
                font_id: FontId(0),
            }],
        }
    }

    #[test]
    fn a_line_stays_while_used_and_goes_a_generation_after_its_last_use() {
        let mut lines = Lines::default();
        lines.insert(key("kept"), Arc::default());
        lines.insert(key("dropped"), Arc::default());
        for n in 0..GENERATION * 2 {
            lines.insert(key(&n.to_string()), Arc::default());
            if n % (GENERATION / 2) == 0 {
                assert!(lines.get(&key("kept")).is_some());
            }
        }
        assert!(lines.get(&key("kept")).is_some());
        assert!(lines.get(&key("dropped")).is_none());
        assert!(lines.current.len() + lines.previous.len() <= GENERATION * 2);
    }
}
