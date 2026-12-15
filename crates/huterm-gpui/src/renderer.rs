pub(crate) mod bench;
mod builtin;
pub(crate) mod smoke;
mod symbols;

use std::cell::RefCell;
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    Bounds, Font, FontStyle, Hsla, LineLayout, Pixels, Point,
    StrikethroughStyle, TextRun, TextSystem, UnderlineStyle, Window,
    WindowTextSystem, fill, outline, point, px, rgba, size,
};
use huterm_protocol::{
    BufferRange, Cell, CellColor, Cursor, CursorShape, Rgb, SelectionUnit,
    TerminalRow, TerminalSnapshot,
};

use crate::config::Theme;
use crate::terminal_font::TerminalFont;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct GridMetrics {
    pub(super) cell_width: Pixels,
    pub(super) cell_height: Pixels,
    pub(super) font_size: Pixels,
    baseline: Pixels,
    underline: Pixels,
    strikeout: Pixels,
    glyph_offset_x: Pixels,
    advance: Pixels,
    ascent: Pixels,
    descent: Pixels,
    pub(super) scale_factor: f32,
}

impl GridMetrics {
    pub(super) fn resolve(
        text_system: &TextSystem,
        terminal_font: &TerminalFont,
        font_size: Pixels,
    ) -> anyhow::Result<Self> {
        let font_id = text_system.resolve_font(&terminal_font.face(false));
        let cell_width = text_system.advance(font_id, font_size, 'M')?.width;
        let ascent = text_system.ascent(font_id, font_size);
        let descent = text_system.descent(font_id, font_size);
        Ok(Self::from_measurements(
            font_size, cell_width, ascent, descent, 1.0,
        ))
    }

    fn from_measurements(
        font_size: Pixels,
        cell_width: Pixels,
        ascent: Pixels,
        descent: Pixels,
        scale_factor: f32,
    ) -> Self {
        // GPUI metric sources use different descent signs. Grid geometry stores
        // the distance below the baseline, independent of that convention.
        let descent = descent.abs();
        let advance = cell_width;
        // Round in device pixels, not logical points: a whole-point ceiling
        // adds almost two pixels of spacing per cell on Retina displays.
        let align =
            |value: Pixels| (value * scale_factor).round() / scale_factor;
        let minimum = px(1.0 / scale_factor);
        let cell_height = align(ascent + descent).max(minimum);
        let cell_width = align(advance).max(minimum);
        let baseline = align((cell_height - ascent - descent) / 2.0 + ascent);
        Self {
            cell_width,
            cell_height,
            font_size,
            baseline,
            underline: baseline + descent * 0.618,
            strikeout: ((ascent * 0.5) + baseline) * 0.5,
            glyph_offset_x: (cell_width - advance) / 2.0,
            advance,
            ascent,
            descent,
            scale_factor,
        }
    }

    pub(super) fn at_scale(self, scale_factor: f32) -> Self {
        Self::from_measurements(
            self.font_size,
            self.advance,
            self.ascent,
            self.descent,
            scale_factor,
        )
    }

    /// Metrics with a fixed cell size, for tests whose text system reports
    /// synthetic font measurements.
    #[cfg(test)]
    pub(super) fn fixed(cell_width: f32, cell_height: f32) -> Self {
        Self::from_measurements(
            px(12.0),
            px(cell_width),
            px(cell_height - 3.0),
            px(3.0),
            1.0,
        )
    }
}

pub(super) struct TerminalRenderer {
    snapshot: Option<Arc<TerminalSnapshot>>,
    rows: Vec<PreparedRow>,
    /// The sticky prompt rows the header shows, prepared like grid rows and
    /// kept while the same rows show.
    sticky: Vec<(Arc<TerminalRow>, PreparedRow)>,
    layouts: GlyphLayoutCache<GlyphContent>,
    graphics: builtin::GeometryCache,
    metrics: GridMetrics,
    terminal_font: TerminalFont,
    theme: Theme,
    selection: Option<BufferRange>,
    /// The unit the selection was made by; `None` for cells.
    selection_unit: Option<SelectionUnit>,
    /// Draw a block cursor as an outline: the pane has no keyboard focus
    /// in a split tab. Presentation only; no prepared row depends on it.
    cursor_outline: bool,
    background_opacity: f32,
    foreground_opacity: f32,
    /// Whether the window lets anything show through, including blur
    /// mode's root opacity over an opaque background. Solid runs then tint
    /// instead of stacking overlays.
    translucent: bool,
    tint: crate::transparency::Tint,
    stats: Option<RendererStats>,
    scroll_benchmark: Option<ScrollBenchmarkStats>,
    last_prepare: PrepareOutcome,
    /// The grid origin and snapshot the last paint drew, for tests.
    #[cfg(all(test, feature = "test-support"))]
    painted: Option<(Point<Pixels>, Arc<TerminalSnapshot>)>,
    /// Where the last paint drew the grid and the cursor, for the
    /// accessibility smoke.
    #[cfg(target_os = "macos")]
    painted_geometry: Option<PaintedGeometry>,
}

/// Where a paint drew the grid's first cell and the cursor, in window
/// coordinates.
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug)]
pub(crate) struct PaintedGeometry {
    pub(crate) origin: Point<Pixels>,
    pub(crate) cell: gpui::Size<Pixels>,
    /// The cursor quad, clipped to the paint's content mask; `None` when
    /// no cursor was drawn.
    pub(crate) cursor: Option<Bounds<Pixels>>,
}

/// Work done by the most recent `prepare` call.
#[derive(Clone, Copy, Default)]
struct PrepareOutcome {
    rebuilt_rows: usize,
    cache: CacheActivity,
}

impl TerminalRenderer {
    pub(super) fn reconfigure(
        &mut self,
        terminal_font: TerminalFont,
        theme: Theme,
        metrics: GridMetrics,
    ) {
        if self.terminal_font == terminal_font
            && self.theme == theme
            && self.metrics == metrics
        {
            return;
        }
        if self.terminal_font != terminal_font || self.metrics != metrics {
            self.layouts = GlyphLayoutCache::default();
            self.graphics.clear();
        }
        self.snapshot = None;
        self.rows.clear();
        self.sticky.clear();
        self.terminal_font = terminal_font;
        self.theme = theme;
        self.metrics = metrics;
    }

    pub(super) fn new(
        terminal_font: TerminalFont,
        theme: Theme,
        metrics: GridMetrics,
    ) -> Self {
        let stats = renderer_stats_mode().map(RendererStats::new);
        let scroll_benchmark =
            scroll_benchmark_enabled().then(ScrollBenchmarkStats::default);
        if let Some(stats) = &stats {
            eprintln!(
                "huterm-render stats=enabled continuous_frames={}",
                stats.continuous_frames
            );
        }
        Self {
            snapshot: None,
            rows: Vec::new(),
            sticky: Vec::new(),
            layouts: GlyphLayoutCache::default(),
            graphics: builtin::GeometryCache::default(),
            metrics,
            terminal_font,
            theme,
            selection: None,
            selection_unit: None,
            cursor_outline: false,
            background_opacity: 1.0,
            foreground_opacity: 1.0,
            translucent: false,
            tint: crate::transparency::Tint::default(),
            stats,
            scroll_benchmark,
            last_prepare: PrepareOutcome::default(),
            #[cfg(all(test, feature = "test-support"))]
            painted: None,
            #[cfg(target_os = "macos")]
            painted_geometry: None,
        }
    }

    pub(super) fn records_stats(&self) -> bool {
        timing_enabled(self.stats.is_some(), self.scroll_benchmark.is_some())
    }

    /// Whether stats collection wants a frame on every display tick. Output
    /// latency measurements must not: on a real display, continuous drawing
    /// keeps the main thread in Metal present until vsync, which delays the
    /// activity wake and paces every snapshot to the frame.
    pub(super) fn requests_continuous_frames(&self) -> bool {
        self.stats
            .as_ref()
            .is_some_and(|stats| stats.continuous_frames)
            || self.scroll_benchmark.is_some()
    }

    pub(super) fn begin_scroll_sample(
        &mut self,
        sequence: u64,
        requested_offset: usize,
        injected_at: Option<Instant>,
    ) {
        if let Some(benchmark) = &mut self.scroll_benchmark {
            benchmark.begin(sequence, requested_offset, injected_at);
        }
    }

    pub(super) fn complete_scroll_snapshot(
        &mut self,
        duration: Duration,
        requested_offset: usize,
        returned_offset: usize,
        wakeup_delay: Duration,
    ) {
        if let Some(benchmark) = &mut self.scroll_benchmark {
            benchmark.complete_snapshot(
                duration,
                requested_offset,
                returned_offset,
                wakeup_delay,
            );
        }
    }

    /// Records how long the oldest content of an applied snapshot waited. When
    /// the snapshot changed what the view shows, keeps its instant so the next
    /// paint reports the delay to pixels; an unchanged snapshot is not painted.
    pub(super) fn record_output_applied(
        &mut self,
        invalidated_at: Option<Instant>,
        shown: bool,
    ) {
        let Some(stats) = &mut self.stats else {
            return;
        };
        stats.snapshots += 1;
        let Some(invalidated_at) = invalidated_at else {
            return;
        };
        stats.output_applied.push(invalidated_at.elapsed());
        if shown {
            stats.pending_output.get_or_insert(invalidated_at);
        }
        // Output invalidated after the key was sent carries its echo.
        if let Some(sent) =
            stats.pending_key.take_if(|sent| invalidated_at >= *sent)
        {
            let applied = sent.elapsed();
            stats.key_applied.push(applied);
            stats.last_key_applied = Some(applied);
            if shown {
                stats.pending_echo = Some(sent);
            }
        }
    }

    /// Takes the latest key's delay to its echo snapshot, once it is known.
    pub(super) fn take_last_key_applied(&mut self) -> Option<Duration> {
        self.stats.as_mut()?.last_key_applied.take()
    }

    /// Starts a keystroke-to-echo sample for the key benchmark.
    pub(super) fn record_key_sent(&mut self, sent: Instant) {
        if let Some(stats) = &mut self.stats {
            stats.keys += 1;
            stats.pending_key = Some(sent);
        }
    }

    /// Paint-only state. Prepared rows and glyph caches stay valid.
    pub(super) fn set_opacity(
        &mut self,
        background: f32,
        foreground: f32,
        translucent: bool,
        tint: crate::transparency::Tint,
    ) -> bool {
        let changed = (
            self.background_opacity,
            self.foreground_opacity,
            self.translucent,
            self.tint,
        ) != (background, foreground, translucent, tint);
        self.background_opacity = background;
        self.foreground_opacity = foreground;
        self.translucent = translucent;
        self.tint = tint;
        changed
    }

    pub(super) fn background(
        &self,
        snapshot: Option<&TerminalSnapshot>,
    ) -> Hsla {
        let color = rgb_color(
            snapshot
                .and_then(|snapshot| snapshot.default_background)
                .unwrap_or(self.theme.background),
        );
        self.tint
            .apply(color, color)
            .opacity(self.background_opacity)
    }

    pub(super) fn foreground(&self, color: Hsla) -> Hsla {
        if self.foreground_opacity >= 1.0
            && self.tint == crate::transparency::Tint::default()
        {
            return color;
        }
        self.tint
            .apply(
                color,
                rgb_color(
                    self.snapshot
                        .as_ref()
                        .and_then(|snapshot| snapshot.default_background)
                        .unwrap_or(self.theme.background),
                ),
            )
            .opacity(self.foreground_opacity)
    }

    fn glyph_foreground(
        &self,
        snapshot: &TerminalSnapshot,
        row: usize,
        column: u16,
        original: Hsla,
    ) -> Hsla {
        if self.foreground_opacity >= 1.0
            && self.tint == crate::transparency::Tint::default()
        {
            return selected_foreground(
                snapshot,
                self.selection,
                &self.theme,
                row,
                column,
            )
            .map_or(original, rgb_color);
        }
        if selected_cell(snapshot, self.selection, row, column) {
            self.solid_color(
                selected_foreground(
                    snapshot,
                    self.selection,
                    &self.theme,
                    row,
                    column,
                )
                .map_or(original, rgb_color),
            )
        } else {
            self.foreground(original)
        }
    }

    /// Sets the selection to paint and the unit it was made by. A line
    /// selection paints its last row to the right edge when only blank
    /// cells follow it there, as iTerm2 does.
    pub(super) fn set_selection(
        &mut self,
        selection: Option<BufferRange>,
        unit: Option<SelectionUnit>,
    ) {
        self.selection = selection;
        self.selection_unit = unit;
    }

    pub(super) fn set_cursor_outline(&mut self, outline: bool) {
        self.cursor_outline = outline;
    }

    #[cfg(all(test, feature = "test-support"))]
    pub(super) fn cursor_outline(&self) -> bool {
        self.cursor_outline
    }

    /// Where the last paint drew the grid and the cursor.
    #[cfg(target_os = "macos")]
    pub(crate) fn painted_geometry(&self) -> Option<PaintedGeometry> {
        self.painted_geometry
    }

    /// The grid origin and snapshot the last paint drew.
    #[cfg(all(test, feature = "test-support"))]
    pub(super) fn painted(
        &self,
    ) -> Option<(Point<Pixels>, Arc<TerminalSnapshot>)> {
        self.painted.clone()
    }

    pub(super) fn prepare(
        &mut self,
        snapshot: Option<&Arc<TerminalSnapshot>>,
        window: &mut Window,
    ) {
        let started = self.records_stats().then(Instant::now);
        let Some(snapshot) = snapshot else {
            let changed = usize::from(!self.rows.is_empty());
            self.snapshot = None;
            self.rows.clear();
            self.record_prepare(started, changed, CacheActivity::default());
            return;
        };
        if self
            .snapshot
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, snapshot))
        {
            self.record_prepare(started, 0, CacheActivity::default());
            return;
        }

        let sources = row_sources(self.snapshot.as_deref(), snapshot);
        let rebuilt_rows =
            sources.iter().filter(|source| source.is_none()).count();
        let rows = usize::from(snapshot.size.rows);
        let in_place = self.rows.len() == rows
            && snapshot.rows.len() == rows
            && sources
                .iter()
                .enumerate()
                .all(|(row, source)| source.is_none_or(|source| source == row));
        if !in_place {
            self.rows = realign(std::mem::take(&mut self.rows), &sources);
        }

        let mut cache_activity = CacheActivity::default();
        if rebuilt_rows > 0 {
            self.layouts.begin_generation();
            for (row, cells) in snapshot.rows.iter().take(rows).enumerate() {
                if sources[row].is_none() {
                    self.rows[row] = prepare_row(
                        &cells.cells,
                        &mut self.layouts,
                        &mut self.graphics,
                        window,
                        &mut cache_activity,
                        (&self.terminal_font, self.metrics),
                        &self.theme,
                    );
                }
            }
        }

        self.snapshot = Some(Arc::clone(snapshot));
        self.record_prepare(started, rebuilt_rows, cache_activity);
    }

    /// Prepares the sticky prompt rows the header shows, reusing each row
    /// that showed last time.
    pub(super) fn prepare_sticky(
        &mut self,
        rows: &[Arc<TerminalRow>],
        window: &mut Window,
    ) {
        let mut previous = std::mem::take(&mut self.sticky);
        let mut activity = CacheActivity::default();
        for row in rows {
            let prepared = match previous
                .iter()
                .position(|(shown, _)| Arc::ptr_eq(shown, row))
            {
                Some(index) => previous.swap_remove(index).1,
                None => prepare_row(
                    &row.cells,
                    &mut self.layouts,
                    &mut self.graphics,
                    window,
                    &mut activity,
                    (&self.terminal_font, self.metrics),
                    &self.theme,
                ),
            };
            self.sticky.push((Arc::clone(row), prepared));
        }
    }

    /// Paints the prepared sticky rows from `origin`, one row per cell
    /// height, with their own cell backgrounds over the header's.
    pub(super) fn paint_sticky(
        &self,
        origin: Point<Pixels>,
        window: &mut Window,
    ) {
        let default_background = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.default_background);
        window.paint_layer(|window| {
            for (index, (_, row)) in self.sticky.iter().enumerate() {
                for background in &row.backgrounds {
                    if background.is_default(default_background) {
                        continue;
                    }
                    window.paint_quad(fill(
                        cell_bounds(
                            origin,
                            background.start,
                            index,
                            background.columns,
                            self.metrics,
                        ),
                        self.solid_color(background.color),
                    ));
                }
            }
        });
        for (index, (_, row)) in self.sticky.iter().enumerate() {
            paint_row(
                row,
                index,
                origin,
                self.metrics,
                window,
                |_, color| self.foreground(color),
                |color| self.foreground(color),
            );
        }
    }

    pub(super) fn paint(
        &mut self,
        bounds: Bounds<Pixels>,
        window: &mut Window,
    ) {
        let started = self.records_stats().then(Instant::now);
        #[cfg(target_os = "macos")]
        {
            self.painted_geometry = None;
        }
        let Some(snapshot) = &self.snapshot else {
            self.record_paint(started);
            return;
        };

        #[cfg(all(test, feature = "test-support"))]
        {
            self.painted = Some((bounds.origin, Arc::clone(snapshot)));
        }
        let metrics = self.metrics;
        // Each unlayered primitive costs GPUI a bounds-tree insertion, while
        // a layer costs one for all of its primitives. Within a layer GPUI
        // draws quads, then paths, underlines, and sprites, so anything that
        // must cover glyphs, such as the cursor, is painted after the layers.
        window.paint_layer(|window| {
            // Only an unfocused translucent pane tints its solid runs and
            // selection, so other paints do no per-run tint work.
            if self.translucent
                && self.tint != crate::transparency::Tint::default()
            {
                self.paint_background_layer::<true>(
                    bounds.origin,
                    window,
                    snapshot,
                );
            } else {
                self.paint_background_layer::<false>(
                    bounds.origin,
                    window,
                    snapshot,
                );
            }
        });

        window.paint_layer(|window| {
            // Specialize once per paint so opaque glyphs and decorations do
            // no opacity or tint work, including checks for unchanged colors.
            if self.foreground_opacity >= 1.0
                && self.tint == crate::transparency::Tint::default()
            {
                self.paint_rows::<false>(bounds.origin, window, snapshot);
            } else {
                self.paint_rows::<true>(bounds.origin, window, snapshot);
            }
        });

        #[cfg(target_os = "macos")]
        let mut painted = PaintedGeometry {
            origin: bounds.origin,
            cell: size(metrics.cell_width, metrics.cell_height),
            cursor: None,
        };
        if let Some(cursor) = snapshot
            .cursor
            .filter(|cursor| cursor.shape != CursorShape::Hidden)
        {
            let bounds = cursor_bounds(bounds.origin, cursor, metrics);
            #[cfg(target_os = "macos")]
            {
                painted.cursor =
                    Some(bounds.intersect(&window.content_mask().bounds));
            }
            let color = snapshot.cursor_color.unwrap_or(self.theme.cursor);
            if self.cursor_outline && cursor.shape == CursorShape::Block {
                window.paint_quad(outline(
                    bounds,
                    self.solid_color(rgb_color(color)),
                    gpui::BorderStyle::Solid,
                ));
            } else {
                window.paint_quad(fill(
                    bounds,
                    self.solid_color(cursor_fill(color, cursor.shape)),
                ));
            }
        }
        #[cfg(target_os = "macos")]
        {
            self.painted_geometry = Some(painted);
        }
        self.record_paint(started);
    }

    fn tint_color(&self, color: Hsla) -> Hsla {
        self.tint.apply(
            color,
            rgb_color(
                self.snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.default_background)
                    .unwrap_or(self.theme.background),
            ),
        )
    }

    fn solid_color(&self, color: Hsla) -> Hsla {
        if self.translucent {
            self.tint_color(color)
        } else {
            color
        }
    }

    fn paint_background_layer<const TINT: bool>(
        &self,
        origin: Point<Pixels>,
        window: &mut Window,
        snapshot: &TerminalSnapshot,
    ) {
        // TerminalView alone fills the default background, including padding.
        if snapshot.default_background.is_some() {
            self.paint_backgrounds::<true, TINT>(origin, window, snapshot);
        } else {
            self.paint_backgrounds::<false, TINT>(origin, window, snapshot);
        }
        if let Some(selection) = self.selection {
            let color = rgb_color(self.theme.selection);
            paint_selection(
                snapshot,
                selection,
                self.selection_unit == Some(SelectionUnit::Line),
                origin,
                self.metrics,
                if TINT { self.tint_color(color) } else { color },
                window,
            );
        }
    }

    fn paint_backgrounds<const DEFAULT_OVERRIDE: bool, const TINT: bool>(
        &self,
        origin: Point<Pixels>,
        window: &mut Window,
        snapshot: &TerminalSnapshot,
    ) {
        for (row_index, row) in self.rows.iter().enumerate() {
            for background in &row.backgrounds {
                if DEFAULT_OVERRIDE
                    && background.is_default(snapshot.default_background)
                {
                    continue;
                }
                window.paint_quad(fill(
                    cell_bounds(
                        origin,
                        background.start,
                        row_index,
                        background.columns,
                        self.metrics,
                    ),
                    if TINT {
                        self.tint_color(background.color)
                    } else {
                        background.color
                    },
                ));
            }
        }
    }

    fn paint_rows<const TRANSLUCENT: bool>(
        &self,
        origin: Point<Pixels>,
        window: &mut Window,
        snapshot: &TerminalSnapshot,
    ) {
        for (row_index, row) in self.rows.iter().enumerate() {
            paint_row(
                row,
                row_index,
                origin,
                self.metrics,
                window,
                |column, original| {
                    if TRANSLUCENT {
                        self.glyph_foreground(
                            snapshot, row_index, column, original,
                        )
                    } else {
                        selected_foreground(
                            snapshot,
                            self.selection,
                            &self.theme,
                            row_index,
                            column,
                        )
                        .map_or(original, rgb_color)
                    }
                },
                |color| {
                    if TRANSLUCENT {
                        self.foreground(color)
                    } else {
                        color
                    }
                },
            );
        }
    }

    fn record_prepare(
        &mut self,
        started: Option<Instant>,
        rebuilt_rows: usize,
        cache: CacheActivity,
    ) {
        self.last_prepare = PrepareOutcome {
            rebuilt_rows,
            cache,
        };
        let duration = started.map(|started| started.elapsed());
        if let (Some(stats), Some(duration)) = (&mut self.stats, duration) {
            stats.record_prepare(duration, rebuilt_rows, cache);
        }
        if let (Some(benchmark), Some(duration)) =
            (&mut self.scroll_benchmark, duration)
        {
            benchmark.complete_prepare(duration, rebuilt_rows, self.rows.len());
        }
    }

    fn record_paint(&mut self, started: Option<Instant>) {
        let duration = started.map(|started| started.elapsed());
        if let (Some(stats), Some(duration)) = (&mut self.stats, duration) {
            stats.record_paint(duration);
        }
        if let (Some(benchmark), Some(duration)) =
            (&mut self.scroll_benchmark, duration)
        {
            benchmark.complete_paint(duration);
        }
    }
}

#[derive(Clone, Default)]
struct PreparedRow {
    backgrounds: Vec<PreparedBackground>,
    glyphs: Vec<PreparedGlyph>,
    underlines: Vec<PreparedDecoration>,
    strikeouts: Vec<PreparedDecoration>,
    builtin_paths: RefCell<BuiltinPaths>,
}

/// A row's built-in glyph paths, built when it last painted at `origin`.
/// GPUI paths cannot move once built, so a row painted elsewhere, as after
/// scrolling, builds them again; rebuilt rows start empty.
#[derive(Clone, Default)]
struct BuiltinPaths {
    origin: Option<Point<Pixels>>,
    paths: Vec<Option<gpui::Path>>,
}

impl BuiltinPaths {
    /// Builds the paths of `glyphs` for the row at `row_index`, unless they
    /// were already built there.
    fn build_at(
        &mut self,
        glyphs: &[PreparedGlyph],
        grid_origin: Point<Pixels>,
        row_index: usize,
        metrics: GridMetrics,
    ) {
        let row_origin = cell_origin(grid_origin, 0, row_index, metrics);
        if self.origin == Some(row_origin) {
            return;
        }
        self.paths.clear();
        for glyph in glyphs {
            if let GlyphContent::Builtin(geometry) = &glyph.content {
                let origin = cell_origin(
                    grid_origin,
                    usize::from(glyph.column),
                    row_index,
                    metrics,
                );
                geometry.build_paths(origin, &mut self.paths);
            }
        }
        self.origin = Some(row_origin);
    }
}

#[derive(Clone)]
struct PreparedBackground {
    source: CellColor,
    start: u16,
    columns: u16,
    color: Hsla,
}

impl PreparedBackground {
    fn is_default(&self, override_color: Option<Rgb>) -> bool {
        override_color.is_some_and(|color| self.source == CellColor::Rgb(color))
    }
}

#[derive(Clone)]
struct PreparedGlyph {
    column: u16,
    /// The cell spans two columns. Only symbols read it, to centre across
    /// both; font layouts and builtin geometry carry their own width. It is
    /// a flag rather than a content variant because a fourth variant stopped
    /// LLVM inlining this struct's clone and slowed row reuse.
    wide: bool,
    content: GlyphContent,
    color: Hsla,
}

// Prepare and paint walk one of these per visible cell. Growing it by a
// pointer slowed the renderer benchmark's builtin scenarios measurably.
const _: () = assert!(std::mem::size_of::<PreparedGlyph>() <= 40);

#[derive(Clone)]
enum GlyphContent {
    Font(Arc<LineLayout>),
    Symbol(Arc<SymbolGlyph>),
    Builtin(Arc<builtin::Geometry>),
}

/// A symbol laid out for one cell and for a wide cell's two, since its
/// patcher rule may size it differently in each. Shared behind one pointer
/// so every prepared glyph stays as small as before.
struct SymbolGlyph {
    narrow: PlacedLayout,
    wide: PlacedLayout,
}

/// A layout and its glyph origin relative to the cell origin, since a
/// symbol's size and baseline differ from the grid's.
struct PlacedLayout {
    layout: Arc<LineLayout>,
    origin: Point<Pixels>,
}

#[derive(Clone)]
struct PreparedDecoration {
    start: u16,
    columns: u16,
    color: Hsla,
}

fn prepare_row(
    cells: &[Cell],
    layouts: &mut GlyphLayoutCache<GlyphContent>,
    graphics: &mut builtin::GeometryCache,
    window: &mut Window,
    cache_activity: &mut CacheActivity,
    font: (&TerminalFont, GridMetrics),
    theme: &Theme,
) -> PreparedRow {
    let (terminal_font, metrics) = font;
    let mut row = PreparedRow {
        backgrounds: prepare_backgrounds(cells, theme),
        underlines: prepare_decorations(cells, theme, |cell| {
            cell.style.underline
        }),
        strikeouts: prepare_decorations(cells, theme, |cell| {
            cell.style.strikeout
        }),
        ..PreparedRow::default()
    };

    for (column, cell) in cells.iter().enumerate() {
        let scalar = cell.text.as_char();
        if cell.style.wide_spacer
            || cell.style.hidden
            || cell.text.is_empty()
            || scalar == Some(' ')
        {
            continue;
        }
        if let Some(ch) = builtin::character(&cell.text) {
            let columns = if cell.style.wide && column + 1 < cells.len() {
                2
            } else {
                1
            };
            let (geometry, hit) = graphics.get_or_insert(ch, columns, metrics);
            cache_activity.record(hit);
            row.glyphs.push(PreparedGlyph {
                column: u16::try_from(column).unwrap_or(u16::MAX),
                wide: columns > 1,
                content: GlyphContent::Builtin(geometry),
                color: rgb_color(display_foreground(
                    resolve_color(cell.foreground, theme),
                    cell.style.dim,
                )),
            });
            continue;
        }
        let variant = FontVariant {
            bold: cell.style.bold,
            italic: cell.style.italic,
        };
        let key = scalar.map_or_else(
            || GlyphText::Sequence(cell.text.as_str()),
            GlyphText::Scalar,
        );
        let (content, hit) = layouts.get_or_insert_with(key, variant, || {
            layout_cell(
                window.text_system(),
                cell.text.as_str(),
                terminal_font,
                variant,
                metrics,
            )
        });
        cache_activity.record(hit);
        row.glyphs.push(PreparedGlyph {
            column: u16::try_from(column).unwrap_or(u16::MAX),
            wide: cell.style.wide && column + 1 < cells.len(),
            content,
            color: rgb_color(display_foreground(
                resolve_color(cell.foreground, theme),
                cell.style.dim,
            )),
        });
    }
    row
}

/// Shapes one cell's text in its terminal face, or, for an icon that face
/// lacks, in the bundled symbols face fitted to the cell. Only layout-cache
/// misses reach it, so it stays out of line to keep `prepare_row`'s per-cell
/// loop as small as the cache-hit path needs.
#[cold]
#[inline(never)]
fn layout_cell(
    text_system: &WindowTextSystem,
    text: &str,
    terminal_font: &TerminalFont,
    variant: FontVariant,
    metrics: GridMetrics,
) -> GlyphContent {
    let configured = cell_font(variant, terminal_font);
    if terminal_font.nerd_font_symbols
        && let Some(ch) = text.parse::<char>().ok()
        && let Some((symbols, _)) =
            symbols::face_for(text_system, &configured, ch, metrics.font_size)
    {
        // Every variant sizes icons from the regular face, as a patched
        // family's single set of rules does.
        let cap_height =
            symbols::cap_height(text_system, terminal_font, metrics);
        let grid = symbols::grid(metrics, cap_height);
        let place = |columns| {
            let placement = symbols::place(ch, metrics, &grid, columns);
            let font_size =
                placement.map_or(metrics.font_size, |at| at.font_size);
            let runs = [text_run(text, symbols.clone())];
            PlacedLayout {
                layout: text_system.layout_line(text, font_size, &runs, None),
                origin: placement.map_or(
                    point(metrics.glyph_offset_x, metrics.baseline),
                    |at| at.origin,
                ),
            }
        };
        return GlyphContent::Symbol(Arc::new(SymbolGlyph {
            narrow: place(1),
            wide: place(2),
        }));
    }
    let runs = [text_run(text, configured)];
    GlyphContent::Font(text_system.layout_line(
        text,
        metrics.font_size,
        &runs,
        None,
    ))
}

fn prepare_backgrounds(
    cells: &[Cell],
    theme: &Theme,
) -> Vec<PreparedBackground> {
    let mut backgrounds = Vec::new();
    let mut start = 0;
    while start < cells.len() {
        let source = cells[start].background;
        let background = resolve_color(source, theme);
        let mut end = start + 1;
        while end < cells.len() && cells[end].background == source {
            end += 1;
        }
        if source != CellColor::DefaultBackground {
            backgrounds.push(PreparedBackground {
                source,
                start: u16::try_from(start).unwrap_or(u16::MAX),
                columns: u16::try_from(end - start).unwrap_or(u16::MAX),
                color: rgb_color(background),
            });
        }
        start = end;
    }
    backgrounds
}

fn prepare_decorations(
    cells: &[Cell],
    theme: &Theme,
    decorated: impl Fn(&Cell) -> bool,
) -> Vec<PreparedDecoration> {
    let mut decorations: Vec<PreparedDecoration> = Vec::new();
    for (column, cell) in cells.iter().enumerate() {
        if cell.style.wide_spacer || !decorated(cell) {
            continue;
        }
        let start = u16::try_from(column).unwrap_or(u16::MAX);
        let available = cells.len().saturating_sub(column);
        let columns = if cell.style.wide && available >= 2 {
            2
        } else {
            1
        };
        let columns = u16::try_from(columns).unwrap_or(1);
        let color = rgb_color(display_foreground(
            resolve_color(cell.foreground, theme),
            cell.style.dim,
        ));
        if let Some(previous) = decorations.last_mut()
            && previous.start.saturating_add(previous.columns) == start
            && previous.color == color
        {
            previous.columns = previous.columns.saturating_add(columns);
        } else {
            decorations.push(PreparedDecoration {
                start,
                columns,
                color,
            });
        }
    }
    decorations
}

fn paint_row(
    row: &PreparedRow,
    row_index: usize,
    grid_origin: Point<Pixels>,
    metrics: GridMetrics,
    window: &mut Window,
    foreground: impl Fn(u16, Hsla) -> Hsla,
    decoration_color: impl Fn(Hsla) -> Hsla,
) {
    let mut builtin_paths = row.builtin_paths.borrow_mut();
    builtin_paths.build_at(&row.glyphs, grid_origin, row_index, metrics);
    let mut built_paths = builtin_paths.paths.as_slice();
    for glyph in &row.glyphs {
        let origin = cell_origin(
            grid_origin,
            usize::from(glyph.column),
            row_index,
            metrics,
        );
        let (layout, offset) = match &glyph.content {
            GlyphContent::Builtin(geometry) => {
                let (paths, rest) = built_paths.split_at(geometry.path_count());
                built_paths = rest;
                geometry.paint(
                    origin,
                    foreground(glyph.column, glyph.color),
                    paths,
                    window,
                );
                continue;
            }
            GlyphContent::Font(layout) => {
                (layout, point(metrics.glyph_offset_x, metrics.baseline))
            }
            GlyphContent::Symbol(symbol) => {
                let placed = if glyph.wide {
                    &symbol.wide
                } else {
                    &symbol.narrow
                };
                (&placed.layout, placed.origin)
            }
        };
        for run in &layout.runs {
            for shaped in &run.glyphs {
                let glyph_origin = point(
                    origin.x + offset.x + shaped.position.x,
                    origin.y + offset.y,
                );
                let result = if shaped.is_emoji {
                    window.paint_emoji(
                        glyph_origin,
                        run.font_id,
                        shaped.id,
                        layout.font_size,
                    )
                } else {
                    window.paint_glyph(
                        glyph_origin,
                        run.font_id,
                        shaped.id,
                        layout.font_size,
                        foreground(glyph.column, glyph.color),
                    )
                };
                let _ = result;
            }
        }
    }

    for decoration in &row.underlines {
        let origin = cell_origin(
            grid_origin,
            usize::from(decoration.start),
            row_index,
            metrics,
        );
        window.paint_underline(
            point(origin.x, origin.y + metrics.underline),
            metrics.cell_width * f32::from(decoration.columns),
            &UnderlineStyle {
                color: Some(decoration_color(decoration.color)),
                thickness: px(1.0),
                wavy: false,
            },
        );
    }
    for decoration in &row.strikeouts {
        let origin = cell_origin(
            grid_origin,
            usize::from(decoration.start),
            row_index,
            metrics,
        );
        window.paint_strikethrough(
            point(origin.x, origin.y + metrics.strikeout),
            metrics.cell_width * f32::from(decoration.columns),
            &StrikethroughStyle {
                color: Some(decoration_color(decoration.color)),
                thickness: px(1.0),
            },
        );
    }
}

/// The previous row whose prepared output each current row can reuse.
///
/// Runtimes keep an unchanged row's `Arc` at any index, including scrolls that
/// the history size cannot report once scrollback is full, so identity is
/// checked before the history-derived shift and its content comparison.
fn row_sources(
    previous: Option<&TerminalSnapshot>,
    current: &TerminalSnapshot,
) -> Vec<Option<usize>> {
    let rows = usize::from(current.size.rows);
    let Some(previous) = previous.filter(|previous| {
        previous.size == current.size
            && previous.rows.len() == rows
            && current.rows.len() == rows
    }) else {
        return vec![None; rows];
    };
    let shift = current.viewport.bottom_offset as i128
        - previous.viewport.bottom_offset as i128
        - (current.history_size as i128 - previous.history_size as i128);
    // Sorted on the first row that neither candidate matches, so a full
    // redraw costs O(rows log rows) rather than a scan per row.
    let mut identities: Option<Vec<(*const _, usize)>> = None;
    current
        .rows
        .iter()
        .enumerate()
        .map(|(new_row, after)| {
            let shifted = usize::try_from(new_row as i128 - shift)
                .ok()
                .filter(|row| *row < rows);
            [Some(new_row), shifted]
                .into_iter()
                .flatten()
                .find(|row| Arc::ptr_eq(&previous.rows[*row], after))
                .or_else(|| {
                    let identities = identities.get_or_insert_with(|| {
                        let mut sorted: Vec<_> = previous
                            .rows
                            .iter()
                            .map(Arc::as_ptr)
                            .zip(0..)
                            .collect();
                        sorted.sort_unstable();
                        sorted
                    });
                    let target = Arc::as_ptr(after);
                    let first =
                        identities.partition_point(|(row, _)| *row < target);
                    identities
                        .get(first)
                        .filter(|(row, _)| *row == target)
                        .map(|(_, row)| *row)
                })
                // Other runtimes may allocate rows with identical content.
                .or_else(|| {
                    shifted.filter(|row| *previous.rows[*row] == **after)
                })
        })
        .collect()
}

/// Arranges `previous` by `sources`, moving each entry on its last use and
/// cloning it when one retained row fills several positions.
fn realign<T: Clone + Default>(
    previous: Vec<T>,
    sources: &[Option<usize>],
) -> Vec<T> {
    let mut uses = vec![0_usize; previous.len()];
    for source in sources.iter().flatten() {
        if let Some(count) = uses.get_mut(*source) {
            *count += 1;
        }
    }
    let mut previous: Vec<Option<T>> = previous.into_iter().map(Some).collect();
    sources
        .iter()
        .map(|source| {
            let Some(source) = *source else {
                return T::default();
            };
            let Some(count) = uses.get_mut(source) else {
                return T::default();
            };
            *count -= 1;
            if *count == 0 {
                previous[source].take().unwrap_or_default()
            } else {
                previous[source].clone().unwrap_or_default()
            }
        })
        .collect()
}

#[derive(Clone, Copy, Default, Eq, Hash, PartialEq)]
struct FontVariant {
    bold: bool,
    italic: bool,
}

impl FontVariant {
    fn index(self) -> usize {
        usize::from(self.bold) | (usize::from(self.italic) << 1)
    }
}

/// Entries the current generation may hold before the next prepare rotates
/// it. Two generations bound the cache at twice this many layouts, which is
/// far more distinct cell texts than ordinary terminal content produces.
const LAYOUT_GENERATION_CAPACITY: usize = 4096;

/// Shaped cell layouts, evicted in two generations. A lookup promotes its
/// entry into the current generation, so rotation drops only layouts unused
/// since the previous rotation.
struct GlyphLayoutCache<T> {
    current: [VariantLayouts<T>; 4],
    previous: [VariantLayouts<T>; 4],
    current_len: usize,
    capacity: usize,
}

impl<T> Default for GlyphLayoutCache<T> {
    fn default() -> Self {
        Self::with_capacity(LAYOUT_GENERATION_CAPACITY)
    }
}

impl<T> GlyphLayoutCache<T> {
    fn with_capacity(capacity: usize) -> Self {
        Self {
            current: std::array::from_fn(|_| VariantLayouts::default()),
            previous: std::array::from_fn(|_| VariantLayouts::default()),
            current_len: 0,
            capacity,
        }
    }
}

impl<T: Clone> GlyphLayoutCache<T> {
    /// Rotates only a full generation. Rotating on every prepare evicted
    /// everything outside the most recently rebuilt rows, so output scrolling
    /// by one row and redraws after small updates shaped their text again.
    fn begin_generation(&mut self) {
        if self.current_len < self.capacity {
            return;
        }
        self.previous = std::mem::take(&mut self.current);
        self.current_len = 0;
    }

    fn get_or_insert_with(
        &mut self,
        text: GlyphText<'_>,
        variant: FontVariant,
        create: impl FnOnce() -> T,
    ) -> (T, bool) {
        let index = variant.index();
        if let Some(value) = self.current[index].get(text) {
            return (value, true);
        }
        if let Some(value) = self.previous[index].get(text) {
            self.current[index].insert(text, value.clone());
            self.current_len += 1;
            return (value, true);
        }
        let value = create();
        self.current[index].insert(text, value.clone());
        self.current_len += 1;
        (value, false)
    }
}

/// Multiplicative hash for `char` keys. Scalar layout lookups run for every
/// non-ASCII cell a prepare rebuilds, and this is about four times faster than
/// the default `SipHash`. Terminal output chooses the keys, but each cache
/// generation holds at most `LAYOUT_GENERATION_CAPACITY` entries, which bounds
/// what colliding keys can cost.
#[derive(Default)]
struct ScalarHasher(u64);

impl Hasher for ScalarHasher {
    fn finish(&self) -> u64 {
        self.0
    }

    fn write(&mut self, bytes: &[u8]) {
        for byte in bytes {
            self.write_u32(u32::from(*byte));
        }
    }

    fn write_u32(&mut self, value: u32) {
        // The rustc-hash (FxHasher) mixing step.
        self.0 = (self.0.rotate_left(5) ^ u64::from(value))
            .wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

/// Cell text as a layout cache key. Most cells hold one scalar, which the
/// cache indexes without borrowing or hashing a string.
#[derive(Clone, Copy)]
enum GlyphText<'a> {
    Scalar(char),
    Sequence(&'a str),
}

struct VariantLayouts<T> {
    /// Indexed by code point: most cells are ASCII, and hashing each one
    /// dominated the lookup.
    ascii: [Option<T>; 128],
    scalars: HashMap<char, T, BuildHasherDefault<ScalarHasher>>,
    sequences: HashMap<String, T>,
}

impl<T> Default for VariantLayouts<T> {
    fn default() -> Self {
        Self {
            ascii: std::array::from_fn(|_| None),
            scalars: HashMap::default(),
            sequences: HashMap::new(),
        }
    }
}

impl<T: Clone> VariantLayouts<T> {
    fn get(&self, text: GlyphText<'_>) -> Option<T> {
        match text {
            GlyphText::Scalar(character) if character.is_ascii() => {
                self.ascii[character as usize].clone()
            }
            GlyphText::Scalar(character) => {
                self.scalars.get(&character).cloned()
            }
            GlyphText::Sequence(text) => self.sequences.get(text).cloned(),
        }
    }

    fn insert(&mut self, text: GlyphText<'_>, value: T) {
        match text {
            GlyphText::Scalar(character) if character.is_ascii() => {
                self.ascii[character as usize] = Some(value);
            }
            GlyphText::Scalar(character) => {
                self.scalars.insert(character, value);
            }
            GlyphText::Sequence(text) => {
                self.sequences.insert(text.to_owned(), value);
            }
        }
    }
}

fn cell_font(variant: FontVariant, terminal_font: &TerminalFont) -> Font {
    let mut cell_font = terminal_font.face(variant.bold);
    cell_font.style = if variant.italic {
        FontStyle::Italic
    } else {
        FontStyle::Normal
    };
    cell_font
}

fn text_run(text: &str, font: Font) -> TextRun {
    TextRun {
        len: text.len(),
        font,
        color: rgba(0xffff_ffff).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

fn cell_origin(
    grid_origin: Point<Pixels>,
    column: usize,
    row: usize,
    metrics: GridMetrics,
) -> Point<Pixels> {
    let column = u16::try_from(column).unwrap_or(u16::MAX);
    let row = u16::try_from(row).unwrap_or(u16::MAX);
    point(
        grid_origin.x + metrics.cell_width * f32::from(column),
        grid_origin.y + metrics.cell_height * f32::from(row),
    )
}

fn cell_bounds(
    grid_origin: Point<Pixels>,
    column: u16,
    row: usize,
    columns: u16,
    metrics: GridMetrics,
) -> Bounds<Pixels> {
    Bounds::new(
        cell_origin(grid_origin, usize::from(column), row, metrics),
        size(metrics.cell_width * f32::from(columns), metrics.cell_height),
    )
}

fn cursor_fill(color: Rgb, shape: CursorShape) -> Hsla {
    // The cursor is painted over text; keep block-covered glyphs visible.
    rgb_color(color).opacity(if shape == CursorShape::Block {
        0.4
    } else {
        1.0
    })
}

pub(super) fn cursor_bounds(
    grid_origin: Point<Pixels>,
    cursor: Cursor,
    metrics: GridMetrics,
) -> Bounds<Pixels> {
    let origin = point(
        grid_origin.x + metrics.cell_width * f32::from(cursor.column),
        grid_origin.y + metrics.cell_height * f32::from(cursor.row),
    );
    match cursor.shape {
        CursorShape::Block => {
            Bounds::new(origin, size(metrics.cell_width, metrics.cell_height))
        }
        CursorShape::Underline => Bounds::new(
            point(origin.x, origin.y + metrics.cell_height - px(2.0)),
            size(metrics.cell_width, px(2.0)),
        ),
        CursorShape::Beam => {
            Bounds::new(origin, size(px(2.0), metrics.cell_height))
        }
        CursorShape::Hidden => Bounds::new(origin, size(px(0.0), px(0.0))),
    }
}

fn resolve_color(color: CellColor, theme: &Theme) -> Rgb {
    match color {
        CellColor::DefaultForeground => theme.foreground,
        CellColor::DefaultBackground => theme.background,
        CellColor::Cursor => theme.cursor,
        CellColor::Indexed(index) => theme.indexed(index),
        CellColor::Rgb(color) => color,
    }
}

fn selected_cell(
    snapshot: &TerminalSnapshot,
    selection: Option<BufferRange>,
    row: usize,
    column: u16,
) -> bool {
    let Some(selection) = selection else {
        return false;
    };
    let offset = snapshot.viewport.bottom_offset.saturating_add(
        usize::from(snapshot.size.rows)
            .saturating_sub(1)
            .saturating_sub(row),
    );
    let cells = snapshot
        .rows
        .get(row)
        .map_or(&[][..], |row| row.cells.as_slice());
    selection_covers_column(selection, offset, column, cells)
}

fn selected_foreground(
    snapshot: &TerminalSnapshot,
    selection: Option<BufferRange>,
    theme: &Theme,
    row: usize,
    column: u16,
) -> Option<Rgb> {
    let foreground = theme.selection_foreground?;
    let selection = selection?;
    let rows = usize::from(snapshot.size.rows);
    let offset = snapshot
        .viewport
        .bottom_offset
        .saturating_add(rows.saturating_sub(1).saturating_sub(row));
    let cells = snapshot
        .rows
        .get(row)
        .map_or(&[][..], |row| row.cells.as_slice());
    selection_covers_column(selection, offset, column, cells)
        .then_some(foreground)
}

fn paint_selection(
    snapshot: &TerminalSnapshot,
    selection: BufferRange,
    to_line_end: bool,
    origin: Point<Pixels>,
    metrics: GridMetrics,
    color: Hsla,
    window: &mut Window,
) {
    let rows = usize::from(snapshot.size.rows);
    for row in 0..rows {
        let rows_from_live_bottom = snapshot
            .viewport
            .bottom_offset
            .saturating_add(rows.saturating_sub(1).saturating_sub(row));
        let row_cells = snapshot
            .rows
            .get(row)
            .map_or(&[][..], |row| row.cells.as_slice());
        if let Some((start, end)) = selection_span(
            selection,
            to_line_end,
            rows_from_live_bottom,
            snapshot.size.columns,
            row_cells,
        ) {
            window.paint_quad(fill(
                cell_bounds(
                    origin,
                    start,
                    row,
                    end.saturating_sub(start),
                    metrics,
                ),
                color,
            ));
        }
    }
}

/// The columns `selection` paints on a row, as a start and an exclusive end.
/// With `to_line_end`, the row the selection ends on paints to the right
/// edge when only blank cells follow the selection there, so a selected line
/// shows its line break as selected. Text after the end, such as a right
/// prompt past a semantic prompt boundary, keeps the paint on what Copy
/// copies.
fn selection_span(
    selection: BufferRange,
    to_line_end: bool,
    rows_from_live_bottom: usize,
    columns: u16,
    row: &[Cell],
) -> Option<(u16, u16)> {
    let mut start = None;
    let mut end = 0_u16;
    for column in 0..columns {
        if selection_covers_column(
            selection,
            rows_from_live_bottom,
            column,
            row,
        ) {
            start.get_or_insert(column);
            end = column.saturating_add(1);
        }
    }
    let start = start?;
    if to_line_end
        && rows_from_live_bottom == selection.end.rows_from_live_bottom
        && row
            .iter()
            .skip(usize::from(end))
            .all(|cell| cell.text.chars().all(char::is_whitespace))
    {
        end = columns;
    }
    Some((start, end))
}

fn selection_covers_column(
    selection: BufferRange,
    rows_from_live_bottom: usize,
    column: u16,
    row: &[Cell],
) -> bool {
    let contains = |column| {
        range_contains(
            selection,
            huterm_protocol::BufferPoint {
                rows_from_live_bottom,
                column,
            },
        )
    };
    if contains(column) {
        return true;
    }
    let index = usize::from(column);
    if row.get(index).is_some_and(|cell| cell.style.wide) {
        return column.checked_add(1).is_some_and(contains);
    }
    row.get(index).is_some_and(|cell| cell.style.wide_spacer)
        && column.checked_sub(1).is_some_and(contains)
}

fn range_contains(
    range: BufferRange,
    point: huterm_protocol::BufferPoint,
) -> bool {
    let after_start = point.rows_from_live_bottom
        < range.start.rows_from_live_bottom
        || (point.rows_from_live_bottom == range.start.rows_from_live_bottom
            && point.column >= range.start.column);
    let before_end = point.rows_from_live_bottom
        > range.end.rows_from_live_bottom
        || (point.rows_from_live_bottom == range.end.rows_from_live_bottom
            && point.column <= range.end.column);
    after_start && before_end
}

pub(super) fn display_foreground(foreground: Rgb, dim: bool) -> Rgb {
    if !dim {
        return foreground;
    }
    let dim = |channel: u8| {
        u8::try_from(u16::from(channel) * 2 / 3).unwrap_or(u8::MAX)
    };
    Rgb {
        red: dim(foreground.red),
        green: dim(foreground.green),
        blue: dim(foreground.blue),
    }
}

pub(super) fn rgba_color(rgba: huterm_config::Rgba) -> Hsla {
    gpui::Rgba {
        r: f32::from(rgba.red) / 255.0,
        g: f32::from(rgba.green) / 255.0,
        b: f32::from(rgba.blue) / 255.0,
        a: f32::from(rgba.alpha) / 255.0,
    }
    .into()
}

pub(super) fn rgb_color(rgb: Rgb) -> Hsla {
    gpui::rgb(
        (u32::from(rgb.red) << 16)
            | (u32::from(rgb.green) << 8)
            | u32::from(rgb.blue),
    )
    .into()
}

#[derive(Clone, Copy, Default)]
struct CacheActivity {
    hits: usize,
    misses: usize,
}

impl CacheActivity {
    fn record(&mut self, hit: bool) {
        if hit {
            self.hits += 1;
        } else {
            self.misses += 1;
        }
    }
}

struct RendererStats {
    interval_started: Instant,
    prepare_calls: u64,
    paint_calls: u64,
    prepare_total: Duration,
    prepare_max: Duration,
    paint_total: Duration,
    paint_max: Duration,
    rebuilt_rows: usize,
    cache_hits: usize,
    cache_misses: usize,
    /// Delay from a terminal's earliest unseen invalidation to its snapshot
    /// reaching the view, then to the end of the paint that shows it.
    output_applied: Vec<Duration>,
    output_painted: Vec<Duration>,
    pending_output: Option<Instant>,
    /// Snapshots applied, including those without new output.
    snapshots: u64,
    /// Delay from a benchmark keystroke to the snapshot holding its echo,
    /// then to the end of the paint that shows it.
    keys: u64,
    key_applied: Vec<Duration>,
    key_painted: Vec<Duration>,
    pending_key: Option<Instant>,
    pending_echo: Option<Instant>,
    /// The latest key's delay to its echo snapshot, until the driver takes
    /// it.
    last_key_applied: Option<Duration>,
    continuous_frames: bool,
}

impl RendererStats {
    fn new(mode: StatsMode) -> Self {
        Self {
            continuous_frames: mode == StatsMode::ContinuousFrames,
            interval_started: Instant::now(),
            prepare_calls: 0,
            paint_calls: 0,
            prepare_total: Duration::ZERO,
            prepare_max: Duration::ZERO,
            paint_total: Duration::ZERO,
            paint_max: Duration::ZERO,
            rebuilt_rows: 0,
            cache_hits: 0,
            cache_misses: 0,
            output_applied: Vec::new(),
            output_painted: Vec::new(),
            pending_output: None,
            snapshots: 0,
            keys: 0,
            key_applied: Vec::new(),
            key_painted: Vec::new(),
            pending_key: None,
            pending_echo: None,
            last_key_applied: None,
        }
    }

    fn record_prepare(
        &mut self,
        duration: Duration,
        rebuilt_rows: usize,
        cache: CacheActivity,
    ) {
        if self.prepare_calls == 0 {
            eprintln!(
                "huterm-render first_prepare_us={} rows={} cache_hits={} cache_misses={}",
                duration.as_micros(),
                rebuilt_rows,
                cache.hits,
                cache.misses,
            );
        }
        self.prepare_calls += 1;
        self.prepare_total += duration;
        self.prepare_max = self.prepare_max.max(duration);
        self.rebuilt_rows += rebuilt_rows;
        self.cache_hits += cache.hits;
        self.cache_misses += cache.misses;
    }

    fn record_paint(&mut self, duration: Duration) {
        if self.paint_calls == 0 {
            eprintln!("huterm-render first_paint_us={}", duration.as_micros());
        }
        self.paint_calls += 1;
        self.paint_total += duration;
        self.paint_max = self.paint_max.max(duration);
        if let Some(invalidated_at) = self.pending_output.take() {
            self.output_painted.push(invalidated_at.elapsed());
        }
        if let Some(sent) = self.pending_echo.take() {
            self.key_painted.push(sent.elapsed());
        }
        if self.interval_started.elapsed() < Duration::from_secs(1) {
            return;
        }
        let prepare_average =
            average_micros(self.prepare_total, self.prepare_calls);
        let paint_average = average_micros(self.paint_total, self.paint_calls);
        eprintln!(
            "huterm-render frames={} prepare_us_avg={} prepare_us_max={} paint_us_avg={} paint_us_max={} rows={} cache_hits={} cache_misses={}",
            self.paint_calls,
            prepare_average,
            self.prepare_max.as_micros(),
            paint_average,
            self.paint_max.as_micros(),
            self.rebuilt_rows,
            self.cache_hits,
            self.cache_misses,
        );
        if !self.output_applied.is_empty() {
            let (applied_median, applied_max) =
                median_and_max_micros(&mut self.output_applied);
            let (painted_median, painted_max) =
                median_and_max_micros(&mut self.output_painted);
            // Intervals close at the first paint after one second, so the
            // consumer needs the actual elapsed time to compute rates.
            eprintln!(
                "huterm-render output elapsed_us={} snapshots={} applied_us_median={applied_median} applied_us_max={applied_max} paints={} painted_us_median={painted_median} painted_us_max={painted_max}",
                self.interval_started.elapsed().as_micros(),
                self.output_applied.len(),
                self.output_painted.len(),
            );
        }
        if self.keys > 0 {
            let (applied_median, applied_max) =
                median_and_max_micros(&mut self.key_applied);
            let (painted_median, painted_max) =
                median_and_max_micros(&mut self.key_painted);
            eprintln!(
                "huterm-render keys elapsed_us={} keys={} echoes={} snapshots={} applied_us_median={applied_median} applied_us_max={applied_max} paints={} painted_us_median={painted_median} painted_us_max={painted_max}",
                self.interval_started.elapsed().as_micros(),
                self.keys,
                self.key_applied.len(),
                self.snapshots,
                self.key_painted.len(),
            );
        }
        let mode = if self.continuous_frames {
            StatsMode::ContinuousFrames
        } else {
            StatsMode::Events
        };
        *self = Self::new(mode);
    }
}

fn median_and_max_micros(samples: &mut [Duration]) -> (u128, u128) {
    samples.sort_unstable();
    let micros =
        |sample: Option<&Duration>| sample.map_or(0, Duration::as_micros);
    (
        micros(samples.get(samples.len() / 2)),
        micros(samples.last()),
    )
}

fn average_micros(total: Duration, count: u64) -> u128 {
    total.as_micros() / u128::from(count.max(1))
}

/// How `HUTERM_RENDER_STATS` drives frames while collecting stats.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StatsMode {
    /// `1` or `true`: request a frame on every display tick, so rolling
    /// counters keep printing on hosts without other animation.
    ContinuousFrames,
    /// `events`: paint only when the application invalidates, so output
    /// latency reflects an ordinary session.
    Events,
}

fn renderer_stats_mode() -> Option<StatsMode> {
    stats_mode_from(std::env::var("HUTERM_RENDER_STATS").ok()?.as_str())
}

fn stats_mode_from(value: &str) -> Option<StatsMode> {
    if value == "1" || value.eq_ignore_ascii_case("true") {
        Some(StatsMode::ContinuousFrames)
    } else if value.eq_ignore_ascii_case("events") {
        Some(StatsMode::Events)
    } else {
        None
    }
}

fn timing_enabled(renderer_stats: bool, scroll_benchmark: bool) -> bool {
    renderer_stats || scroll_benchmark
}

fn scroll_benchmark_enabled() -> bool {
    std::env::var("HUTERM_SCROLL_BENCH")
        .is_ok_and(|value| value == "1" || value.eq_ignore_ascii_case("true"))
}

#[derive(Default)]
struct ScrollBenchmarkStats {
    in_flight: Option<ScrollBenchmarkSample>,
    ready_to_paint: Option<ScrollBenchmarkSample>,
    dropped_before_paint: usize,
}

impl ScrollBenchmarkStats {
    fn begin(
        &mut self,
        sequence: u64,
        requested_offset: usize,
        injected_at: Option<Instant>,
    ) {
        if self
            .in_flight
            .replace(ScrollBenchmarkSample {
                sequence,
                requested_offset,
                injected_at,
                ..ScrollBenchmarkSample::default()
            })
            .is_some()
        {
            self.dropped_before_paint += 1;
        }
    }

    fn complete_snapshot(
        &mut self,
        duration: Duration,
        requested_offset: usize,
        returned_offset: usize,
        wakeup_delay: Duration,
    ) {
        let Some(mut sample) = self.in_flight.take() else {
            return;
        };
        let client_predicted = sample.requested_offset;
        sample.requested_offset = requested_offset;
        sample.snapshot = duration;
        sample.returned_offset = returned_offset;
        sample.wakeup_delay = wakeup_delay;
        let matched_input = usize::from(sample.injected_at.is_some());
        let latency = sample
            .injected_at
            .map_or(Duration::ZERO, |injected_at| injected_at.elapsed());
        eprintln!(
            "huterm-scroll snapshot sequence={} requested={} returned={} snapshot_us={} input={} latency_us={} timer_wait_us={} client_predicted={}",
            sample.sequence,
            sample.requested_offset,
            sample.returned_offset,
            sample.snapshot.as_micros(),
            matched_input,
            latency.as_micros(),
            sample.wakeup_delay.as_micros(),
            client_predicted,
        );
        if self.ready_to_paint.replace(sample).is_some() {
            self.dropped_before_paint += 1;
        }
    }

    fn complete_prepare(
        &mut self,
        duration: Duration,
        rebuilt_rows: usize,
        total_rows: usize,
    ) {
        if let Some(sample) = &mut self.ready_to_paint {
            sample.prepare = duration;
            sample.rebuilt_rows = rebuilt_rows;
            sample.total_rows = total_rows;
            sample.prepared = true;
        }
    }

    fn complete_paint(&mut self, duration: Duration) {
        if !self
            .ready_to_paint
            .as_ref()
            .is_some_and(|sample| sample.prepared)
        {
            return;
        }
        let Some(mut sample) = self.ready_to_paint.take() else {
            return;
        };
        sample.paint = duration;
        let matched_input = usize::from(sample.injected_at.is_some());
        let latency = sample
            .injected_at
            .map_or(Duration::ZERO, |injected_at| injected_at.elapsed());
        eprintln!(
            "huterm-scroll sample sequence={} requested={} returned={} snapshot_us={} prepare_us={} paint_us={} input={} latency_us={} timer_wait_us={} rebuilt_rows={} reused_rows={} dropped={}",
            sample.sequence,
            sample.requested_offset,
            sample.returned_offset,
            sample.snapshot.as_micros(),
            sample.prepare.as_micros(),
            sample.paint.as_micros(),
            matched_input,
            latency.as_micros(),
            sample.wakeup_delay.as_micros(),
            sample.rebuilt_rows,
            sample.total_rows.saturating_sub(sample.rebuilt_rows),
            self.dropped_before_paint,
        );
    }
}

struct ScrollBenchmarkSample {
    sequence: u64,
    requested_offset: usize,
    returned_offset: usize,
    injected_at: Option<Instant>,
    snapshot: Duration,
    prepare: Duration,
    paint: Duration,
    wakeup_delay: Duration,
    rebuilt_rows: usize,
    total_rows: usize,
    prepared: bool,
}

impl Default for ScrollBenchmarkSample {
    fn default() -> Self {
        Self {
            sequence: 0,
            requested_offset: 0,
            returned_offset: 0,
            injected_at: None,
            snapshot: Duration::ZERO,
            prepare: Duration::ZERO,
            paint: Duration::ZERO,
            wakeup_delay: Duration::ZERO,
            rebuilt_rows: 0,
            total_rows: 0,
            prepared: false,
        }
    }
}

#[cfg(test)]
mod tests;
