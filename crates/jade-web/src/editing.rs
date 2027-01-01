//! A Word document open for editing in the browser build.
//!
//! The same sequence the native app's `NativeDocument` runs, on the pure-Rust
//! host: edits go through the editor's command executor so they can be
//! undone, then the renderer repaints from the edited paragraph down. A
//! click is hit-tested against the last paint; the caret is reported, not
//! painted, so it can move without a repaint. An IME's composition is shown
//! in the text as it changes but kept off the undo history, so one undo
//! takes back the word it committed. A selection is not painted either: the
//! renderer works out its highlight from the last paint
//! ([`EditableDocument::selection_rects`]) and the shell draws it over the
//! pages, so selecting — a drag above all — repaints nothing. Typing,
//! deleting and pasting replace it.

use std::cell::{Cell, RefCell};
use std::ops::{Range, RangeInclusive};
use std::rc::Rc;

use jade_docx_editor::canvas_renderer::{CanvasRenderer, CaretAffinity, ViewGeometry};
use jade_docx_editor::commands::{CommandContext, CommandExecutor};
use jade_docx_editor::headless_api::{
    apply_headless_commands_to_document, apply_headless_commands_with_executor_to_document,
};
use jade_docx_editor::render_host::PAGE_GAP_PX;
use jade_docx_editor::word_document::{FloatingObjectTarget, WordDocument};
use jade_docx_editor::Options;
use jade_docx_headless_api::{HeadlessCommand, HeadlessDeleteDirection, HeadlessEditRequest};
use jade_docx_layout::shaping_measurer::ShapingMeasurer;
use jade_office_model::word::picture::PlacedObject;
use jade_selection::{SelectionRange, TextPosition};
use jade_tiny_skia_painter::{FontBook, TinySkiaPainter};

use crate::document::{is_placeholder, placeholder, surface, TinySkiaRenderHost, INITIAL_PAGE};

/// The passes a NUMPAGES total or a STYLEREF drawn wrong is drawn again in,
/// at most, after the pass that drew it: as the renderer counts them, and
/// as jade-core's native host does.
const MAX_SETTLING_PASSES: usize = 2;

mod autocorrect;
mod formatting;
mod objects;
mod print;
pub use print::{PrintPreview, PrintPreviewSession};
mod story;
pub use formatting::{
    style_gallery, CellStep, CharacterFormat, FindOptions, FormatState, Found, GalleryStyle,
    Hyperlink, LinkDraft, LinkTarget, ListKind, ParagraphBorders, ParagraphStyle, TableBorders,
    TableCell, TableCommand, WordFind, WordFormatting, WordLinks, WordSession,
};
pub use jade_docx_editor::FormattingMarkKinds;
pub use story::{StoryChange, StoryEdit, WordDoc};

/// Where the caret is drawn: in the document's coordinate space, which
/// stacks the pages with a gap between them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CaretRect {
    pub x: f64,
    pub document_y: f64,
    pub width: f64,
    pub height: f64,
}

/// One rectangle of the selection's highlight, in CSS px of page `page`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HighlightRect {
    pub page: usize,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// Where an arrow, Home or End takes the caret.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    LineStart,
    LineEnd,
    /// To the start of the word before the caret (⌥← on a Mac, Ctrl+←
    /// elsewhere), across a paragraph's start.
    WordLeft,
    /// To the end of the word after the caret, across a paragraph's end.
    WordRight,
    /// The start and the end of the document's body (Cmd/Ctrl+Home/End).
    DocumentStart,
    DocumentEnd,
    /// Current paragraph start, or the previous paragraph's start when already there.
    ParagraphStart,
    /// Next paragraph's start, or this story's end at the last paragraph.
    ParagraphEnd,
    /// Current paragraph's text end, excluding its paragraph break (Cmd+Shift+Down).
    ParagraphTextEnd,
}

/// A short run of adjacent character events belongs to one undo action.
struct TypingRun {
    end: (usize, usize),
    revision: u64,
    at_ms: f64,
}

fn typing_time_ms() -> f64 {
    #[cfg(target_arch = "wasm32")]
    {
        js_sys::Date::now()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64()
            * 1000.0
    }
}

pub struct EditableDocument {
    word_document: WordDocument,
    /// The undo history: one entry per user action, an action of several
    /// commands (a paste, Enter over a selection) recorded as a group. It
    /// keeps the last 200 actions.
    executor: CommandExecutor,
    typing_run: Option<TypingRun>,
    selection: Option<SelectionRange>,
    /// The composition in the text: its paragraph and byte range.
    composition: Option<(usize, usize, usize)>,
    renderer: CanvasRenderer<TinySkiaPainter>,
    pages: Rc<RefCell<Vec<TinySkiaPainter>>>,
    rendered_pages: Rc<Cell<usize>>,
    pass_covers_whole_document: Rc<Cell<bool>>,
    /// See [`TinySkiaRenderHost::last_paintable_page`].
    last_paintable_page: Rc<Cell<usize>>,
    /// See [`Self::set_dark_paper`].
    dark_paper: Rc<Cell<bool>>,
    /// The pages kept as pixels: see [`Self::set_resident_pages`].
    resident: Rc<RefCell<Range<usize>>>,
    /// Each page's box, for giving a page its surface back.
    page_sizes: Rc<RefCell<Vec<(f64, f64)>>>,
    fonts: Rc<FontBook>,
    measurer: Rc<ShapingMeasurer>,
    /// The page box the renderer was built to: see [`Self::follow_page_box`].
    built_for: (f64, f64),
    scale: f64,
    options: Options,
    dirty: bool,
    /// The x a run of Up and Down keeps to, so passing a short line does
    /// not pull the caret to its end for good.
    goal_x: Option<f64>,
    /// Which line a caret on a soft wrap is drawn on — the offset that ends
    /// one line starts the next — as the point it was placed at says.
    affinity: CaretAffinity,
    /// The first page repainted since the shell last asked.
    repainted_from: Option<usize>,
    /// The pages repainted since the shell last asked, from the renderer's
    /// dirty regions.
    repainted_pages: std::collections::BTreeSet<usize>,
    /// What an edit's passes left for [`Self::settle_pending`] to draw
    /// again, off the keystroke.
    deferred_settle: DeferredSettle,
    /// See [`Self::deferred_settles`].
    deferred_settles: u64,
    /// The passes [`Self::settle_page_chrome`] has run, for tests: a
    /// keystroke on a page drawn right runs none.
    settling_passes: u64,
    /// While edits are batched (see [`Self::paste`]): the first paragraph
    /// any of them touched, repainted from once they are all in.
    deferred_repaint: Option<usize>,
    /// Which fields show their codes (⌥F9, ⇧F9).
    field_codes: jade_docx_editor::fields::FieldCodeView,
    /// フィールドの網かけ, on screen only.
    field_shading: jade_docx_editor::canvas_renderer::FieldShading,
    /// The clock DATE and TIME show; without one, the result Word saved.
    field_datetime: Option<jade_office_model::word::fields::FieldDateTime>,
    /// A view's page box and アウトライン's indents: see
    /// [`Self::set_view_geometry`].
    view: ViewLayout,
}

/// When a shell's idle [`EditableDocument::settle_pending`] is due — a
/// debounce with a cap: `quiet` after the last edit (each key starts the
/// wait again, so a run of keys is one settle at its end), but no later than
/// `max_wait` after the first frame that found one pending (edits that never
/// pause cannot put it off for good). Times are in ms; returns how long is
/// left to wait at `now`, zero when due.
///
/// The wait is never longer than `max_wait`, whatever the readings.
///
/// `None` while `failed_since_last_edit`: a settle that failed with a render
/// error would fail again, and each try is a whole-document pass, so the
/// next one waits for the next edit.
pub fn settle_wait(
    first_pending: f64,
    last_edit: f64,
    now: f64,
    failed_since_last_edit: bool,
    quiet: std::time::Duration,
    max_wait: std::time::Duration,
) -> Option<std::time::Duration> {
    if failed_since_last_edit {
        return None;
    }
    let due = (last_edit + quiet.as_secs_f64() * 1000.0)
        .min(first_pending + max_wait.as_secs_f64() * 1000.0);
    let left = due - now;
    Some(if left.is_finite() && left > 0.0 {
        // Never more than the cap, whatever the clock readings say (a first
        // reading from another clock, one that went back).
        std::time::Duration::from_secs_f64(left / 1000.0).min(max_wait)
    } else {
        std::time::Duration::ZERO
    })
}

/// What [`EditableDocument::settle_pending`] has left to draw.
#[derive(Clone, Copy, Default)]
struct DeferredSettle {
    /// A pass drew a NUMPAGES or SECTIONPAGES total its end proved wrong.
    totals: bool,
    /// The first page (0-based) of those showing an edited heading's
    /// STYLEREF.
    from: Option<usize>,
}

/// What a view other than 印刷レイアウト lays the document out with.
#[derive(Clone, Default)]
struct ViewLayout {
    geometry: Option<ViewGeometry>,
    indents: Option<Rc<std::collections::HashMap<usize, f64>>>,
}

impl EditableDocument {
    /// Reads `.docx` bytes and paints every page at `scale` device px per
    /// CSS px.
    pub fn open(
        bytes: &[u8],
        scale: f64,
        fonts: Rc<FontBook>,
        measurer: Rc<ShapingMeasurer>,
    ) -> Result<Self, String> {
        Self::open_resident(bytes, scale, fonts, measurer, 0..usize::MAX)
    }

    /// [`Self::open`], keeping only the pages in `resident` (0-based) as
    /// pixels: what a shell showing a long document wants, which then moves
    /// them with [`Self::set_resident_pages`] as it scrolls.
    pub fn open_resident(
        bytes: &[u8],
        scale: f64,
        fonts: Rc<FontBook>,
        measurer: Rc<ShapingMeasurer>,
        resident: Range<usize>,
    ) -> Result<Self, String> {
        Self::open_resident_with_datetime(bytes, scale, fonts, measurer, resident, None)
    }

    /// Opens with a host clock for DATE/TIME fields in the body, headers and
    /// footers from the first layout. Saved results and edit history stay intact.
    pub fn open_resident_with_datetime(
        bytes: &[u8],
        scale: f64,
        fonts: Rc<FontBook>,
        measurer: Rc<ShapingMeasurer>,
        resident: Range<usize>,
        datetime: Option<jade_office_model::word::fields::FieldDateTime>,
    ) -> Result<Self, String> {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };
        // Formatting marks on, as in Word and jade. The bundled face lacks the
        // paragraph- and page-break arrows; the painter draws those itself.
        let mut options = Options::default();
        let word_document = futures::executor::block_on(WordDocument::load(bytes, &options))
            .map_err(|error| format!("cannot read the document: {error}"))?;
        if word_document.document.is_none() {
            return Err("the document has no main part".to_string());
        }
        crate::document::show_changes_as_saved(&mut options, &word_document);
        // The renderer configures the host's first page from the section
        // properties before painting, then sizes each later page on arrival.
        let Opened { renderer, host } = Self::render(
            &word_document,
            &options,
            &ViewLayout::default(),
            INITIAL_PAGE,
            scale,
            (&fonts, &measurer),
            resident,
            datetime,
        )?;
        let size = renderer.layout_page_size();
        let built_for = if size.0 > 1.0 && size.1 > 1.0 {
            size
        } else {
            INITIAL_PAGE
        };
        let mut document = Self {
            word_document,
            executor: CommandExecutor::default(),
            typing_run: None,
            selection: None,
            composition: None,
            renderer,
            pages: host.pages,
            rendered_pages: host.rendered,
            pass_covers_whole_document: host.whole,
            last_paintable_page: host.limit,
            dark_paper: host.dark,
            resident: host.resident,
            page_sizes: host.sizes,
            fonts,
            measurer,
            built_for,
            scale,
            options,
            dirty: false,
            goal_x: None,
            affinity: CaretAffinity::Upstream,
            repainted_from: None,
            deferred_repaint: None,
            repainted_pages: std::collections::BTreeSet::new(),
            deferred_settle: DeferredSettle::default(),
            deferred_settles: 0,
            settling_passes: 0,
            field_codes: Default::default(),
            field_shading: Default::default(),
            field_datetime: datetime,
            view: ViewLayout::default(),
        };
        // The first pass drew page 1's footer before it reached the last
        // page, and each header before the headings below it.
        document.settle_page_chrome(false, None)?;
        // Opening draws every resident page: nothing waits on the shell.
        document.repainted_pages.clear();
        document.repainted_from = None;
        Ok(document)
    }

    /// Lays `word_document` out on pages of `width` × `height` and paints
    /// the `resident` ones.
    #[allow(clippy::too_many_arguments)]
    fn render(
        word_document: &WordDocument,
        options: &Options,
        view: &ViewLayout,
        (width, height): (f64, f64),
        scale: f64,
        (fonts, measurer): (&Rc<FontBook>, &Rc<ShapingMeasurer>),
        resident: Range<usize>,
        datetime: Option<jade_office_model::word::fields::FieldDateTime>,
    ) -> Result<Opened, String> {
        let host = TinySkiaRenderHost::with_resident(
            width,
            height,
            scale,
            Rc::clone(fonts),
            Rc::clone(measurer),
            resident,
        )
        .ok_or_else(|| "cannot allocate a page surface".to_string())?;
        let handles = HostHandles {
            pages: Rc::clone(&host.pages),
            rendered: Rc::clone(&host.rendered_pages),
            whole: Rc::clone(&host.pass_covers_whole_document),
            limit: Rc::clone(&host.last_paintable_page),
            dark: Rc::clone(&host.dark_paper),
            resident: Rc::clone(&host.resident),
            sizes: Rc::clone(&host.page_sizes),
        };
        let mut renderer = CanvasRenderer::<TinySkiaPainter>::with_host(Box::new(host), false)
            .map_err(|_| "renderer setup failed".to_string())?;
        renderer.set_current_datetime(datetime.map(|datetime| {
            jade_docx_editor::canvas_renderer::FieldDateTime {
                year: datetime.year,
                month: datetime.month,
                day: datetime.day,
                hour: datetime.hour,
                minute: datetime.minute,
                second: datetime.second,
                weekday: datetime.weekday,
            }
        }));
        renderer.sync_word_document(word_document);
        renderer.set_view_geometry(view.geometry);
        renderer.set_outline_indents(view.indents.clone());
        // The shell draws the selection over the pages.
        renderer.set_use_selection_overlay(true);
        Self::paint_every_page(
            &mut renderer,
            word_document,
            options,
            &handles.resident.borrow(),
        )?;
        Ok(Opened {
            renderer,
            host: handles,
        })
    }

    /// A whole-document pass: every page laid out, the `resident` ones
    /// painted.
    fn paint_every_page(
        renderer: &mut CanvasRenderer<TinySkiaPainter>,
        word_document: &WordDocument,
        options: &Options,
        resident: &Range<usize>,
    ) -> Result<(), String> {
        renderer.mark_full_repaint();
        let document = word_document
            .document
            .as_ref()
            .ok_or_else(|| "the document has no main part".to_string())?
            .clone();
        renderer.set_visible_page_range(drawn_pages(resident, None));
        let rendered = renderer.render_with_numbering_rc(
            document,
            options,
            word_document.numbering_part.as_ref(),
            word_document.header_lines.as_deref(),
            word_document.footer_lines.as_deref(),
            Some(&word_document.comments),
        );
        renderer.clear_visible_page_range();
        rendered.map_err(|_| "render failed".to_string())?;
        if let Some(error) = renderer.take_render_error() {
            return Err(error);
        }
        renderer.clear_dirty_regions();
        Ok(())
    }

    /// Keeps the pages in `pages` (0-based) as pixels and lets go of the
    /// rest: a page leaving gives its surface back, one coming in is given a
    /// surface and painted — from the layout as it stands, so it costs the
    /// drawing of those pages alone. Returns whether any page was painted,
    /// for a shell to re-read ([`Self::take_repainted_pages`] says which).
    pub fn set_resident_pages(&mut self, pages: Range<usize>) -> Result<bool, String> {
        if *self.resident.borrow() == pages {
            return Ok(false);
        }
        *self.resident.borrow_mut() = pages.clone();
        let count = self.page_count();
        let mut arriving = Vec::new();
        {
            let mut surfaces = self.pages.borrow_mut();
            let sizes = self.page_sizes.borrow();
            for (index, page) in surfaces.iter_mut().enumerate() {
                let keep = pages.contains(&index) && index < count;
                if keep != is_placeholder(page) {
                    continue;
                }
                let (width, height) = sizes.get(index).copied().unwrap_or(INITIAL_PAGE);
                let replacement = if keep {
                    arriving.push(index);
                    surface(&self.fonts, &self.measurer, width, height, self.scale)
                } else {
                    placeholder(&self.fonts, &self.measurer, self.scale)
                }
                .ok_or("cannot allocate a page surface")?;
                replacement.set_dark_paper(self.dark_paper.get());
                *page = replacement;
            }
        }
        let (Some(&first), Some(&last)) = (arriving.first(), arriving.last()) else {
            return Ok(false);
        };
        // Those pages only, from the layout the last pass left.
        self.paint_pages(first, last)?;
        self.repainted_pages.extend(arriving);
        // What it drew wrong waits for the shell's idle settle, as an edit's
        // does: a page that comes in is drawn from the layout as it stands.
        self.defer_settle(None);
        Ok(true)
    }

    /// Draws pages `first..=last` (0-based) from the layout the last pass
    /// left: the cost of drawing those pages alone.
    fn paint_pages(&mut self, first: usize, last: usize) -> Result<(), String> {
        let document = self
            .word_document
            .document
            .as_ref()
            .ok_or_else(|| "document went missing".to_string())?
            .clone();
        self.renderer.mark_full_repaint();
        self.pass_covers_whole_document.set(true);
        self.renderer
            .set_visible_page_range(Some((first + 1)..=(last + 1)));
        let rendered = self.renderer.render_with_numbering_rc(
            document,
            &self.options,
            self.word_document.numbering_part.as_ref(),
            self.word_document.header_lines.as_deref(),
            self.word_document.footer_lines.as_deref(),
            Some(&self.word_document.comments),
        );
        self.renderer.clear_visible_page_range();
        self.renderer.clear_dirty_regions();
        rendered.map_err(|_| "repaint failed".to_string())?;
        if let Some(error) = self.renderer.take_render_error() {
            return Err(error);
        }
        Ok(())
    }

    /// Draws again the resident pages the pass just run drew wrong — a
    /// NUMPAGES or SECTIONPAGES total other than the one it ended with (a
    /// footer on page 1 is drawn before the last page is reached), or a
    /// header's STYLEREF other than the headings its page ended with (a
    /// header is drawn before the body below it) — every page when `totals`
    /// (a total an earlier pass drew wrong), and the pages from `also`
    /// (0-based) on, which show a STYLEREF of an edited heading the pass did
    /// not draw again. A page that is not resident is a placeholder, drawn
    /// afresh when it comes in.
    ///
    /// The renderer stops flagging a total or a STYLEREF that moves what it
    /// counts after a few passes; at most [`MAX_SETTLING_PASSES`] are run
    /// here all the same. With nothing flagged, it costs nothing.
    fn settle_page_chrome(&mut self, totals: bool, also: Option<usize>) -> Result<(), String> {
        let (mut totals, mut also) = (totals, also);
        for _ in 0..MAX_SETTLING_PASSES {
            totals |= self.renderer.take_page_totals_changed();
            let mut wrong = if self.renderer.has_style_reference_wrong_pages() {
                self.renderer.take_style_reference_wrong_pages()
            } else {
                std::collections::BTreeSet::new()
            };
            let count = self.page_count();
            if std::mem::take(&mut totals) {
                wrong.extend(0..count);
            }
            if let Some(from) = also.take() {
                wrong.extend(from.min(count)..count);
            }
            wrong.retain(|&page| page < count);
            let Some(&lowest) = wrong.first() else {
                return Ok(());
            };
            // Every page whose chrome changed, resident or not: a shell's
            // thumbnail of one is out of date.
            self.repainted_from = Some(self.repainted_from.map_or(lowest, |page| page.min(lowest)));
            let resident = self.resident.borrow().clone();
            let mut drawn = wrong.into_iter().filter(|page| resident.contains(page));
            let Some(first) = drawn.next() else {
                return Ok(());
            };
            let last = drawn.next_back().unwrap_or(first);
            self.settling_passes += 1;
            self.paint_pages(first, last)?;
            self.repainted_pages.extend(first..=last);
        }
        // Past the cap, what is still flagged has no right value.
        self.renderer.take_page_totals_changed();
        if self.renderer.has_style_reference_wrong_pages() {
            self.renderer.take_style_reference_wrong_pages();
        }
        Ok(())
    }

    /// Keeps what the pass just run drew wrong, and the pages from `also`
    /// on, for [`Self::settle_pending`]: drawing them again lays the whole
    /// document out, which an edit's keystroke must not wait on.
    fn defer_settle(&mut self, also: Option<usize>) {
        self.deferred_settles = self.deferred_settles.wrapping_add(1);
        let deferred = &mut self.deferred_settle;
        deferred.totals |= self.renderer.take_page_totals_changed();
        deferred.from = match (deferred.from, also) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    }

    /// A count that moves with every edit pass that leaves its settle for
    /// later: a shell that waits for the edits to stop before calling
    /// [`Self::settle_pending`] knows from it that another came.
    pub fn deferred_settles(&self) -> u64 {
        self.deferred_settles
    }

    /// Whether an edit left headers or footers for [`Self::settle_pending`]
    /// to draw again: a NUMPAGES total or a STYLEREF drawn wrong, or the
    /// pages that show a heading that changed.
    pub fn has_pending_settle(&self) -> bool {
        self.deferred_settle.totals
            || self.deferred_settle.from.is_some()
            || self.renderer.has_style_reference_wrong_pages()
    }

    /// Draws again the resident pages an edit left with a header or footer
    /// wrong (see [`Self::has_pending_settle`]), as jade-core's native host
    /// paints its stale pages after the key: a shell calls it when idle,
    /// then re-reads [`Self::take_repainted_pages`]. Whether any page was
    /// drawn.
    pub fn settle_pending(&mut self) -> Result<bool, String> {
        if !self.has_pending_settle() {
            return Ok(false);
        }
        let before = self.settling_passes;
        let DeferredSettle { totals, from } = std::mem::take(&mut self.deferred_settle);
        if let Err(error) = self.settle_page_chrome(totals, from) {
            // Still owed: the next try, after the next edit, draws them.
            // The renderer's flags were taken by the failed pass, so every
            // resident page is owed: a safe superset of what they named.
            let deferred = &mut self.deferred_settle;
            deferred.totals = true;
            deferred.from = match (deferred.from, from) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            };
            return Err(error);
        }
        Ok(self.settling_passes > before)
    }

    /// How many passes [`Self::settle_page_chrome`] has run since the
    /// document was opened: a NUMPAGES total or a STYLEREF drawn wrong and
    /// drawn again. A keystroke on a page drawn right adds none.
    pub fn settling_passes(&self) -> u64 {
        self.settling_passes
    }

    // ---- pages --------------------------------------------------------------

    /// The renderer's band-redraw counters: eligible, used, and why not.
    pub fn band_redraw_stats(&self) -> (u64, u64, Vec<(&'static str, u64)>) {
        self.renderer.band_redraw_stats()
    }

    pub fn page_count(&self) -> usize {
        self.rendered_pages.get().min(self.pages.borrow().len())
    }

    /// Each page's section (from 0) and the number its `PAGE` field shows:
    /// what a print range such as `p1s2-p3s3` names.
    pub fn page_labels(&self) -> Vec<(usize, usize)> {
        let mut labels = self.renderer.page_labels();
        labels.truncate(self.page_count());
        labels
    }

    /// Page `index`'s surface, as last painted.
    pub fn page(&self, index: usize) -> Option<TinySkiaPainter> {
        if index >= self.page_count() {
            return None;
        }
        self.pages
            .borrow()
            .get(index)
            .filter(|page| !is_placeholder(page))
            .cloned()
    }

    /// The page box, in CSS px.
    pub fn page_size(&self) -> (f64, f64) {
        self.renderer.layout_page_size()
    }

    /// From the top of one page to the top of the next: the page box as
    /// laid out now, which a page turned or another paper changes.
    pub fn page_pitch(&self) -> f64 {
        self.page_size().1 + PAGE_GAP_PX
    }

    /// Page `index`'s own box, in CSS px: a section turned landscape or on
    /// other paper lays its pages out at its size, as Word shows them.
    pub fn page_size_of(&self, index: usize) -> (f64, f64) {
        self.renderer.page_box(index)
    }

    /// Which page a document coordinate is on, and where on it.
    pub fn page_and_offset(&self, document_y: f64) -> (usize, f64) {
        let page = self
            .renderer
            .page_for_y(document_y.max(0.0))
            .min(self.page_count().saturating_sub(1));
        (page, document_y - self.renderer.page_top_y(page))
    }

    /// The document coordinate of a point on a page: the pages above it
    /// count each at its own height.
    pub fn document_y(&self, page: usize, y_on_page: f64) -> f64 {
        y_on_page + self.renderer.page_top_y(page)
    }

    // ---- text ---------------------------------------------------------------

    pub fn paragraph_count(&self) -> usize {
        self.word_document.paragraph_count()
    }

    pub fn paragraph_text(&self, paragraph: usize) -> Option<String> {
        self.word_document
            .paragraph(paragraph)
            .map(|paragraph| paragraph.runs.iter().map(|run| run.text.as_str()).collect())
    }

    /// Paragraph `paragraph`'s text in the caret's offsets: an inline
    /// picture, text box or equation is one object character (U+FFFC), as
    /// Word counts it, so the caret steps over it and Backspace takes it.
    pub fn caret_text(&self, paragraph: usize) -> Option<String> {
        self.word_document
            .paragraph(paragraph)
            .map(|_| self.word_document.rendered_paragraph_text(paragraph))
    }

    // ---- caret --------------------------------------------------------------

    /// The text position under a point in document coordinates.
    pub fn position_at(&self, x: f64, document_y: f64) -> Option<(usize, usize)> {
        self.renderer
            .hit_test_position(x, document_y)
            .map(|position| (position.paragraph, position.offset))
    }

    /// [`Self::position_at`] in the body only: where a drag that started in
    /// the body goes, rather than into a header, a footer, a note or a text
    /// box it passes over.
    pub fn body_position_at(&self, x: f64, document_y: f64) -> Option<(usize, usize)> {
        self.renderer
            .hit_test_body_position(x, document_y, &self.word_document)
            .map(|position| (position.paragraph, position.offset))
    }

    /// Whether paragraph `index` is in the body.
    pub fn is_body_paragraph(&self, index: usize) -> bool {
        self.word_document.is_body_paragraph_surface(index)
    }

    /// Moves the caret, reporting where it is drawn.
    pub fn place_caret(&mut self, paragraph: usize, offset: usize) -> Option<CaretRect> {
        self.typing_run = None;
        self.composition = None;
        self.goal_x = None;
        self.affinity = CaretAffinity::Upstream;
        self.renderer.set_caret_affinity(self.affinity);
        self.set_caret(paragraph, offset);
        self.caret_rect()
    }

    /// Moves the caret to the text under a point, drawn on the line the
    /// point is on: a wrapped line's first position is also the last one of
    /// the line above, so a click at a line's start and one past the end of
    /// the line above land on the same offset, drawn where each was.
    pub fn place_caret_at(&mut self, x: f64, document_y: f64) -> Option<CaretRect> {
        let (paragraph, offset) = self.position_at(x, document_y)?;
        self.place_caret(paragraph, offset);
        self.lean_towards(document_y);
        self.caret_rect()
    }

    /// Draws the caret on whichever of its possible lines is nearer `y`.
    fn lean_towards(&mut self, y: f64) {
        let mut nearest = (CaretAffinity::Upstream, f64::INFINITY);
        for affinity in [CaretAffinity::Upstream, CaretAffinity::Downstream] {
            self.renderer.set_caret_affinity(affinity);
            if let Some(rect) = self.focus_rect() {
                let distance = (rect.document_y + rect.height / 2.0 - y).abs();
                if distance < nearest.1 {
                    nearest = (affinity, distance);
                }
            }
        }
        self.affinity = nearest.0;
        self.renderer.set_caret_affinity(self.affinity);
    }

    /// Selects from `anchor` to `focus`. Nothing is repainted: the shell
    /// draws [`Self::selection_rects`] over the pages.
    pub fn select(&mut self, anchor: (usize, usize), focus: (usize, usize)) -> Result<(), String> {
        self.typing_run = None;
        self.renderer.clear_cell_selection();
        if anchor == focus {
            self.place_caret(focus.0, focus.1);
            return Ok(());
        }
        self.composition = None;
        self.goal_x = None;
        let range = SelectionRange::new(
            TextPosition::new(anchor.0, anchor.1),
            TextPosition::new(focus.0, focus.1),
        );
        self.selection = Some(range);
        self.renderer.set_selection_range(Some(range));
        Ok(())
    }

    /// The run of letters and digits around `position` — Japanese runs as
    /// a whole, having no spaces to break on — selected, as a double click
    /// selects in Word. Elsewhere, the caret goes to `position`.
    pub fn select_word(&mut self, (paragraph, offset): (usize, usize)) -> Result<(), String> {
        let text = self.caret_text(paragraph).unwrap_or_default();
        // A run of one script in Japanese, a word and the spaces after it in
        // English, as Word's double-click takes them (the native app's too).
        let (start, end) = jade_office_model::word::selection::word_at(&text, offset);
        self.select((paragraph, start), (paragraph, end))
    }

    /// Tab and ⇧Tab in a table, as in Word: to the next or the previous
    /// cell, its text selected so typing replaces it; Tab in the last cell
    /// adds a row below and goes into it. `Ok(false)` when the caret is not
    /// in a table, where Tab types a tab.
    pub fn step_cell(&mut self, forwards: bool) -> Result<bool, String> {
        use formatting::{CellStep, WordFormatting};
        match WordFormatting::step_cell(self, forwards)? {
            CellStep::NotInTable => Ok(false),
            CellStep::Stay => Ok(true),
            CellStep::Select(from, to) => {
                self.select(from, to)?;
                Ok(true)
            }
        }
    }

    /// The whole of `paragraph` selected, as a triple click selects in Word.
    pub fn select_paragraph(&mut self, paragraph: usize) -> Result<(), String> {
        let end = self.word_document.rendered_paragraph_len(paragraph);
        self.select((paragraph, 0), (paragraph, end))
    }

    /// The selection's highlight, page by page, as the last paint laid the
    /// text out; empty for a caret.
    pub fn selection_rects(&self) -> Vec<HighlightRect> {
        if self.selection().is_none() {
            return Vec::new();
        }
        self.highlight_rects()
    }

    /// The highlight a range would have were it selected, page by page, in
    /// CSS px of its page: the ranges of a multi-range selection beside the
    /// document's own (類似した書式の文字列を選択).
    pub fn range_rects(&self, start: (usize, usize), end: (usize, usize)) -> Vec<HighlightRect> {
        jade_office_model::word::selection::range_rects(
            self.renderer.selection_manager(),
            start,
            end,
        )
        .into_iter()
        .map(|(x, y, width, height)| {
            let (page, y) = self.page_and_offset(y);
            HighlightRect {
                page,
                x,
                y,
                width,
                height,
            }
        })
        .collect()
    }

    /// The line marking the composition, page by page, in CSS px of its
    /// page: under the text, or down the right of its column in vertical
    /// text (縦書き). Empty when no composition is open.
    pub fn composition_marks(&self) -> Vec<HighlightRect> {
        let Some((paragraph, start, end)) = self.composition else {
            return Vec::new();
        };
        jade_office_model::word::selection::composition_marks_in(
            self.renderer.selection_manager(),
            paragraph,
            start,
            end,
            1.0,
        )
        .into_iter()
        .map(|(x, y, width, height)| {
            let (page, y) = self.page_and_offset(y);
            HighlightRect {
                page,
                x,
                y,
                width,
                height,
            }
        })
        .collect()
    }

    /// Measure another participant in the current layout without changing
    /// this editor's caret, selection, composition or undo history.
    pub fn selection_geometry(
        &mut self,
        anchor: (usize, usize),
        focus: (usize, usize),
    ) -> (Option<CaretRect>, Vec<HighlightRect>) {
        let caret = self
            .renderer
            .caret_metrics_at(TextPosition::new(focus.0, focus.1))
            .map(|metrics| CaretRect {
                x: metrics.x,
                document_y: metrics.absolute_top,
                width: metrics.width.max(1.0),
                height: metrics.height,
            });
        // A rectangular whole-cell selection has additional renderer state.
        // Keep it intact; the demo measures text ranges, not cell commands.
        if self
            .renderer
            .selection_manager()
            .cell_selection_span()
            .is_some()
        {
            return (caret, Vec::new());
        }
        let saved = self.renderer.selection_range();
        self.renderer.set_selection_range(Some(SelectionRange::new(
            TextPosition::new(anchor.0, anchor.1),
            TextPosition::new(focus.0, focus.1),
        )));
        let highlights = self.highlight_rects();
        self.renderer.set_selection_range(saved);
        (caret, highlights)
    }

    fn highlight_rects(&self) -> Vec<HighlightRect> {
        self.renderer
            .get_selection_rects()
            .into_iter()
            // Text and whole-cell rectangles are both in page px.
            .map(|rect| HighlightRect {
                page: rect.page,
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
            })
            .collect()
    }

    /// The first page repainted since the last call, for a shell that keeps
    /// images of the pages: the ones before it are as they were.
    pub fn take_repainted_from(&mut self) -> Option<usize> {
        self.repainted_from.take()
    }

    /// The pages repainted since the last call, in order: what a shell that
    /// keeps images of the pages has to re-read. A keystroke usually repaints
    /// one; re-reading every page after it was most of what a keystroke cost
    /// the browser build.
    pub fn take_repainted_pages(&mut self) -> Vec<usize> {
        self.repainted_from = None;
        std::mem::take(&mut self.repainted_pages)
            .into_iter()
            .filter(|&page| page < self.page_count())
            .collect()
    }

    /// Notes the pages the pass just painted and consumes its dirty regions,
    /// as the browser editor does after each pass. Left in place, the full
    /// repaint the document opened with stayed pending forever, and every
    /// keystroke repainted every page from nothing.
    ///
    /// Pages past `last_page` (0-based) were not painted, whatever the
    /// regions say: see [`TinySkiaRenderHost::last_paintable_page`].
    fn consume_dirty_regions(&mut self, last_page: usize) {
        if self.renderer.needs_full_repaint() {
            self.repainted_pages
                .extend(0..self.page_count().min(last_page.saturating_add(1)));
        } else {
            self.repainted_pages.extend(
                self.renderer
                    .dirty_regions()
                    .iter()
                    .map(|region| region.page)
                    .filter(|&page| page <= last_page),
            );
        }
        self.renderer.clear_dirty_regions();
    }

    /// Everything, from the first paragraph's start to the last one's end.
    pub fn select_all(&mut self) -> Result<(), String> {
        let last = self.paragraph_count().saturating_sub(1);
        let end = self.word_document.rendered_paragraph_len(last);
        self.select((0, 0), (last, end))
    }

    /// The selection as `(anchor, focus)`, or `None` when it is a caret.
    pub fn selection(&self) -> Option<((usize, usize), (usize, usize))> {
        let range = self.selection.filter(|range| !range.is_collapsed())?;
        Some((
            (range.anchor.paragraph, range.anchor.offset),
            (range.focus.paragraph, range.focus.offset),
        ))
    }

    /// The selected text for the clipboard, paragraphs joined by newlines —
    /// which a paste turns back into paragraph breaks.
    pub fn selected_text(&self) -> Option<String> {
        let range = self.selection?;
        let rectangle = WordSession::selected_body_cells(self);
        if range.is_collapsed() && rectangle.is_none() {
            return None;
        }
        let (start, end) = range.normalized();
        let document = self.word_document();
        let selected = match &rectangle {
            Some(rectangle) => rectangle.paragraphs(document).collect(),
            None => jade_office_model::word::clipboard::clipboard_paragraphs(
                document,
                start.paragraph,
                end.paragraph,
            ),
        };
        let mut parts = Vec::new();
        for paragraph in selected {
            let text = self.caret_text(paragraph)?;
            let from = if rectangle.is_none() && paragraph == start.paragraph {
                start.offset
            } else {
                0
            };
            let to = if rectangle.is_none() && paragraph == end.paragraph {
                end.offset
            } else {
                text.len()
            };
            // Inline objects contribute no text to the external clipboard.
            parts.push(text.get(from..to)?.replace('\u{fffc}', ""));
        }
        if rectangle.is_some_and(|rectangle| rectangle.includes_trailing_break()) {
            parts.push(String::new());
        }
        Some(parts.join("\n"))
    }

    /// An arrow, Home or End; with `extend` (Shift) the selection's far end
    /// moves and its anchor stays.
    pub fn move_caret(&mut self, motion: Motion, extend: bool) -> Result<(), String> {
        self.typing_run = None;
        let range = self.selection.ok_or("no caret")?;
        let anchor = (range.anchor.paragraph, range.anchor.offset);
        let focus = (range.focus.paragraph, range.focus.offset);
        let (start, end) = range.normalized();
        let goal_x = self.goal_x;
        let target = match motion {
            // Without Shift, an arrow collapses a selection to its edge.
            Motion::Left if !extend && !range.is_collapsed() => (start.paragraph, start.offset),
            Motion::Right if !extend && !range.is_collapsed() => (end.paragraph, end.offset),
            Motion::Left | Motion::Right => self.step_character(focus, motion == Motion::Right),
            Motion::WordLeft | Motion::WordRight => {
                self.step_word(focus, motion == Motion::WordRight)
            }
            Motion::ParagraphStart | Motion::ParagraphEnd => {
                self.step_paragraph(focus, motion == Motion::ParagraphEnd)
            }
            Motion::ParagraphTextEnd => {
                (focus.0, self.word_document.rendered_paragraph_len(focus.0))
            }
            Motion::DocumentStart => {
                let first = (0..self.paragraph_count())
                    .find(|&index| self.is_body_paragraph(index))
                    .unwrap_or(0);
                (first, 0)
            }
            Motion::DocumentEnd => {
                let last = (0..self.paragraph_count())
                    .rev()
                    .find(|&index| self.is_body_paragraph(index))
                    .unwrap_or(0);
                (last, self.word_document.rendered_paragraph_len(last))
            }
            Motion::Up | Motion::Down | Motion::LineStart | Motion::LineEnd => {
                // The line the caret is drawn on, wrap or not.
                let rect = self.rect_at(focus).ok_or("the caret has no position")?;
                let line = rect.document_y + rect.height / 2.0;
                let (x, y) = match motion {
                    Motion::Up => (goal_x.unwrap_or(rect.x), line - rect.height),
                    Motion::Down => (goal_x.unwrap_or(rect.x), line + rect.height),
                    Motion::LineStart => (f64::MIN / 4.0, line),
                    _ => (f64::MAX / 4.0, line),
                };
                let (target, y) = match motion {
                    // Along the caret's own line: in a table row the far side
                    // of the page is another cell's text.
                    Motion::LineStart | Motion::LineEnd => (
                        self.renderer
                            .selection_manager()
                            .hit_test_matching(x, y, |paragraph| paragraph == focus.0)
                            .map(|position| (position.paragraph, position.offset)),
                        y,
                    ),
                    _ => self
                        .line_beyond(focus, x, line, rect.height, motion == Motion::Down)
                        .map_or((None, y), |(target, y)| (Some(target), y)),
                };
                let target = target.unwrap_or(focus);
                if extend {
                    self.select(anchor, target)?;
                } else {
                    self.place_caret(target.0, target.1);
                    self.lean_towards(y);
                }
                self.goal_x = Some(x);
                return Ok(());
            }
        };
        if extend {
            self.select(anchor, target)
        } else {
            self.place_caret(target.0, target.1);
            Ok(())
        }
    }

    /// Move to the first text line of the adjacent physical page.
    pub fn move_caret_page(&mut self, down: bool, extend: bool) -> Result<(), String> {
        let range = self.selection.ok_or("no caret")?;
        let rect = self.focus_rect().ok_or("the caret has no position")?;
        let current = self.page_and_offset(rect.document_y + rect.height / 2.0).0;
        let target_page = if down {
            current
                .checked_add(1)
                .filter(|&page| page < self.page_count())
        } else {
            current.checked_sub(1)
        };
        let Some(page) = target_page else {
            return Ok(());
        };
        let focus = range.focus.paragraph;
        let target = self
            .renderer
            .selection_manager()
            .paragraphs()
            .iter()
            .enumerate()
            .filter(|(index, _)| self.same_navigation_story(focus, *index))
            .flat_map(|(index, paragraph)| paragraph.lines.iter().map(move |line| (index, line)))
            .filter(|(_, line)| {
                self.page_and_offset(line.absolute_top + line.height / 2.0)
                    .0
                    == page
            })
            .min_by(|(_, a), (_, b)| {
                a.column_index
                    .cmp(&b.column_index)
                    .then_with(|| a.absolute_top.total_cmp(&b.absolute_top))
                    .then_with(|| a.start_x.total_cmp(&b.start_x))
            })
            .map(|(index, line)| {
                (
                    (
                        index,
                        line.logical_source_range().map_or(0, |range| range.0),
                    ),
                    line.absolute_top + line.height / 2.0,
                )
            });
        if let Some((target, y)) = target {
            if extend {
                self.select((range.anchor.paragraph, range.anchor.offset), target)?;
            } else {
                self.place_caret(target.0, target.1);
            }
            self.lean_towards(y);
        }
        Ok(())
    }

    fn same_navigation_story(&self, from: usize, to: usize) -> bool {
        use jade_docx_editor::word_document::ParagraphStory;
        match (
            self.word_document.paragraph_story(from),
            self.word_document.paragraph_story(to),
        ) {
            (Some(ParagraphStory::Body { .. }), Some(ParagraphStory::Body { .. })) => true,
            (
                Some(ParagraphStory::TextBox { host, text_box, .. }),
                Some(ParagraphStory::TextBox {
                    host: other_host,
                    text_box: other_box,
                    ..
                }),
            ) => host == other_host && text_box == other_box,
            (
                Some(ParagraphStory::Footnote { note_id, .. }),
                Some(ParagraphStory::Footnote { note_id: other, .. }),
            )
            | (
                Some(ParagraphStory::Endnote { note_id, .. }),
                Some(ParagraphStory::Endnote { note_id: other, .. }),
            ) => note_id == other,
            _ => from == to,
        }
    }

    /// Move vertically to a viewport-derived document coordinate, retaining
    /// the preferred column and the current story. Used by PageUp/PageDown.
    pub fn move_caret_to_y(&mut self, document_y: f64, extend: bool) -> Result<(), String> {
        if !document_y.is_finite() {
            return Err("invalid vertical position".into());
        }
        let range = self.selection.ok_or("no caret")?;
        let focus = (range.focus.paragraph, range.focus.offset);
        let rect = self.rect_at(focus).ok_or("the caret has no position")?;
        let x = self.goal_x.unwrap_or(rect.x);
        let target = self
            .renderer
            .selection_manager()
            .hit_test_matching(x, document_y, |index| {
                self.same_navigation_story(focus.0, index)
            })
            .map(|position| (position.paragraph, position.offset))
            .unwrap_or(focus);
        if extend {
            self.select((range.anchor.paragraph, range.anchor.offset), target)?;
        } else {
            self.place_caret(target.0, target.1);
            self.lean_towards(document_y);
        }
        self.typing_run = None;
        self.goal_x = Some(x);
        Ok(())
    }

    /// The position at `x` on the line above or below the one through
    /// `line` — a caret at `from`, `height` tall — and the height it was
    /// found at; `None` at the top or the bottom of the document.
    ///
    /// A probe just past the caret's line can miss the next one: below a
    /// page's last line are its bottom margin, the gap and the next page's
    /// top margin, and a hit-test there still lands on the line it is
    /// nearest. So the probe walks on until it finds a line other than the
    /// caret's. Movement stays in the current story: body text, one note,
    /// or one text box, without entering neighboring stories.
    fn line_beyond(
        &self,
        from: (usize, usize),
        x: f64,
        line: f64,
        height: f64,
        down: bool,
    ) -> Option<((usize, usize), f64)> {
        let hit = |y: f64| {
            self.renderer
                .selection_manager()
                .hit_test_matching(x, y, |index| self.same_navigation_story(from.0, index))
                .map(|position| (position.paragraph, position.offset))
        };
        // What the caret's own line has at `x`: the same answer further on
        // is still that line.
        let here = hit(line);
        let direction = if down { 1.0 } else { -1.0 };
        let step = (height / 2.0).clamp(2.0, 8.0);
        let end = self.document_y(self.page_count(), 0.0);
        let mut y = line + height * direction;
        while (0.0..end).contains(&y) {
            if let Some(position) = hit(y).filter(|&position| Some(position) != here) {
                return Some((position, y));
            }
            y += step * direction;
        }
        None
    }

    fn across_paragraph_edge(
        &self,
        (paragraph, offset): (usize, usize),
        forwards: bool,
    ) -> (usize, usize) {
        if forwards && paragraph + 1 < self.paragraph_count() {
            (paragraph + 1, 0)
        } else if !forwards && paragraph > 0 {
            (
                paragraph - 1,
                self.word_document.rendered_paragraph_len(paragraph - 1),
            )
        } else {
            (paragraph, offset)
        }
    }

    /// One character along from `position`, across paragraph ends.
    fn step_character(&self, position: (usize, usize), forwards: bool) -> (usize, usize) {
        use crate::word::references::notes::WordNotes;
        let (paragraph, offset) = position;
        if !forwards {
            if offset == 0 {
                return self.across_paragraph_edge(position, false);
            }
            // As for Backspace, ordinary text needs only the previous scalar,
            // even when the paragraph has thousands of characters after it.
            if let Some(width) = self.plain_body_char_before(position) {
                return (paragraph, offset - width);
            }
        }
        let text = self.caret_text(paragraph).unwrap_or_default();
        let next = if forwards {
            text.get(offset..)
                .and_then(|rest| rest.chars().next())
                .map(|ch| offset + ch.len_utf8())
        } else {
            text.get(..offset)
                .and_then(|before| before.chars().next_back())
                .map(|ch| offset - ch.len_utf8())
        };
        next.map_or_else(
            || self.across_paragraph_edge(position, forwards),
            |at| (paragraph, at),
        )
    }

    /// One word along from `position`, as ⌥← and ⌥→ go: past any spaces and
    /// punctuation, then over a run of letters and digits (Japanese runs as
    /// a whole). At a paragraph's edge, into the next paragraph.
    fn step_word(&self, (paragraph, offset): (usize, usize), forwards: bool) -> (usize, usize) {
        use jade_office_model::text::{word_end_after, word_start_before};
        if !forwards && offset == 0 {
            return self.across_paragraph_edge((paragraph, offset), false);
        }
        let text = self.caret_text(paragraph).unwrap_or_default();
        let offset = offset.min(text.len());
        let at_edge = if forwards {
            offset == text.len()
        } else {
            offset == 0
        };
        if at_edge {
            return self.across_paragraph_edge((paragraph, offset), forwards);
        }
        if forwards {
            (paragraph, word_end_after(&text, offset))
        } else {
            (paragraph, word_start_before(&text, offset))
        }
    }

    /// Paragraph movement stays in the current story even when notes or text
    /// boxes interleave its surfaces. Body paragraphs include table cells.
    fn step_paragraph(
        &self,
        (paragraph, offset): (usize, usize),
        forwards: bool,
    ) -> (usize, usize) {
        use jade_docx_editor::word_document::ParagraphStory;
        if !forwards && offset > 0 {
            return (paragraph, 0);
        }
        let end = if forwards {
            self.word_document.rendered_paragraph_len(paragraph)
        } else {
            0
        };
        let Some(mut story) = self.word_document.paragraph_story(paragraph) else {
            return (paragraph, end);
        };
        let index = match &mut story {
            ParagraphStory::Body { index } => index,
            ParagraphStory::TextBox { paragraph, .. }
            | ParagraphStory::Footnote { paragraph, .. }
            | ParagraphStory::Endnote { paragraph, .. } => paragraph,
        };
        let next = if forwards {
            index.checked_add(1)
        } else {
            index.checked_sub(1)
        };
        let Some(next) = next else {
            return (paragraph, end);
        };
        *index = next;
        self.word_document
            .paragraph_story_surface(&story)
            .map(|paragraph| (paragraph, 0))
            .unwrap_or((paragraph, end))
    }

    /// Where a caret at `position` would be drawn, leaving the selection as
    /// it is.
    fn rect_at(&mut self, (paragraph, offset): (usize, usize)) -> Option<CaretRect> {
        let selection = self.selection;
        self.renderer
            .set_selection_range(Some(SelectionRange::collapsed(TextPosition::new(
                paragraph, offset,
            ))));
        let rect = self.caret_rect();
        self.renderer.set_selection_range(selection);
        rect
    }

    /// The page `paragraph` starts on, as last painted.
    fn paragraph_page(&mut self, paragraph: usize) -> usize {
        self.paragraph_start_page(paragraph).unwrap_or(0)
    }

    /// The page (0-based) `paragraph` starts on: from its lines as last
    /// laid out, or — for a paragraph before the resident pages, whose lines
    /// a pass that does not draw them leaves out — from the layout cache.
    pub fn paragraph_start_page(&mut self, paragraph: usize) -> Option<usize> {
        match self.rect_at((paragraph, 0)) {
            Some(rect) => Some(self.page_and_offset(rect.document_y).0),
            None => self
                .renderer
                .cached_paragraph_start_page(paragraph)
                .map(|page| page.saturating_sub(1)),
        }
    }

    fn set_caret(&mut self, paragraph: usize, offset: usize) {
        self.renderer.clear_cell_selection();
        let range = SelectionRange::collapsed(TextPosition::new(paragraph, offset));
        self.selection = Some(range);
        self.renderer.set_selection_range(Some(range));
    }

    /// Where the selection's focus is drawn as a caret would be: the
    /// renderer reports a caret only while nothing is selected.
    pub fn focus_rect(&mut self) -> Option<CaretRect> {
        let focus = self.caret()?;
        self.rect_at(focus)
    }

    /// Where the caret is drawn now; `None` while a range is selected (see
    /// [`Self::focus_rect`]).
    pub fn caret_rect(&self) -> Option<CaretRect> {
        self.renderer.caret_metrics().map(|metrics| CaretRect {
            x: metrics.x,
            document_y: metrics.absolute_top,
            width: metrics.width.max(1.0),
            height: metrics.height,
        })
    }

    /// The caret's paragraph and byte offset.
    pub fn caret(&self) -> Option<(usize, usize)> {
        self.selection
            .map(|range| (range.focus.paragraph, range.focus.offset))
    }

    // ---- edits --------------------------------------------------------------

    /// Types `text` at the caret, or in place of the selection.
    pub fn insert_text(&mut self, text: &str) -> Result<(), String> {
        self.goal_x = None;
        if self.selection().is_some() {
            return self.replace_selection(text);
        }
        if text.is_empty() {
            return Ok(());
        }
        let (paragraph, offset) = self.caret().ok_or("no caret")?;
        let previous = self.typing_run.take();
        let at_ms = typing_time_ms();
        let single_character = text.chars().count() == 1 && !text.chars().any(char::is_control);
        let join = previous.filter(|run| {
            single_character
                && run.end == (paragraph, offset)
                && run.revision == self.executor.history_revision()
                && (0.0..=3000.0).contains(&(at_ms - run.at_ms))
        });
        self.apply(
            paragraph,
            HeadlessCommand::InsertText {
                paragraph,
                offset,
                text: text.to_string(),
            },
            true,
        )?;
        self.set_caret(paragraph, offset + text.len());
        if single_character {
            if let Some(previous) = join {
                self.executor.join_latest_undo(previous.revision);
            }
            self.typing_run = Some(TypingRun {
                end: (paragraph, offset + text.len()),
                revision: self.executor.history_revision(),
                at_ms,
            });
        }
        Ok(())
    }

    /// Removes the selection after copying it to the clipboard.
    pub fn cut_selection(&mut self, copied_grid: bool) -> Result<(), String> {
        self.typing_run = None;
        self.goal_x = None;
        if let Some(result) = WordFormatting::cut_selected_whole_table(self, copied_grid) {
            return result.map(|_| ());
        }
        self.replace_selection("")
    }

    /// Backspace (`backwards`) or Delete: one character, joining paragraphs
    /// at their edges.
    pub fn delete(&mut self, backwards: bool) -> Result<(), String> {
        self.typing_run = None;
        self.goal_x = None;
        if self.selection().is_some() {
            // Cells take Backspace and Delete as Word does: whole rows,
            // columns or the table go; other cells are emptied.
            if let Some(result) = WordFormatting::delete_selected_cells(self, backwards) {
                let (paragraph, offset) = result?;
                self.set_caret(paragraph, offset);
                return Ok(());
            }
            return self.replace_selection("");
        }
        let (paragraph, offset) = self.caret().ok_or("no caret")?;
        let caret = if backwards {
            if offset == 0 {
                if paragraph == 0 {
                    return Ok(());
                }
                (
                    paragraph - 1,
                    self.word_document.rendered_paragraph_len(paragraph - 1),
                )
            } else {
                use crate::word::references::notes::WordNotes;
                let previous = self
                    .plain_body_char_before((paragraph, offset))
                    .unwrap_or_else(|| {
                        let text = self.caret_text(paragraph).unwrap_or_default();
                        text[..offset.min(text.len())]
                            .chars()
                            .next_back()
                            .map_or(1, char::len_utf8)
                    });
                (paragraph, offset - previous)
            }
        } else {
            if paragraph + 1 >= self.paragraph_count()
                && offset >= self.word_document.rendered_paragraph_len(paragraph)
            {
                return Ok(());
            }
            (paragraph, offset)
        };
        self.apply(
            paragraph,
            HeadlessCommand::DeleteText {
                paragraph,
                offset,
                direction: if backwards {
                    HeadlessDeleteDirection::Backward
                } else {
                    HeadlessDeleteDirection::Forward
                },
                count: 1,
            },
            true,
        )?;
        // Forward Delete can advance past the text it marks as deleted.
        let caret = if backwards {
            caret
        } else {
            self.caret().unwrap_or(caret)
        };
        self.set_caret(caret.0, caret.1);
        Ok(())
    }

    /// Enter: splits the paragraph at the caret, after removing the
    /// selection — as one undoable step.
    pub fn insert_paragraph_break(&mut self) -> Result<(), String> {
        self.goal_x = None;
        if self.selection().is_some() {
            self.executor.begin_group();
            let result = self
                .replace_selection("")
                .and_then(|()| self.split_at_caret());
            self.executor.end_group();
            return result;
        }
        if let Some(result) = WordFormatting::enter_above_table(self) {
            let (paragraph, offset) = result?;
            self.set_caret(paragraph, offset);
            return Ok(());
        }
        self.split_at_caret()
    }

    /// Shift+Enter: a line break (`w:br`) at the caret, the line ending
    /// inside the paragraph — after removing the selection, as one undoable
    /// step. The break is one character of the paragraph's text, `\n`.
    pub fn insert_line_break(&mut self) -> Result<(), String> {
        self.goal_x = None;
        if self.selection().is_some() {
            self.executor.begin_group();
            let result = self
                .replace_selection("")
                .and_then(|()| self.insert_text("\n"));
            self.executor.end_group();
            return result;
        }
        self.insert_text("\n")
    }

    fn split_at_caret(&mut self) -> Result<(), String> {
        let (paragraph, offset) = self.caret().ok_or("no caret")?;
        self.apply(
            paragraph,
            HeadlessCommand::InsertParagraphBreak {
                paragraph,
                offset,
                count: 1,
            },
            true,
        )?;
        // The command puts the caret at the start of the new paragraph,
        // which is not always the next surface: the notes referenced before
        // the split keep their paragraphs between.
        let (next, _) = self.caret().unwrap_or((paragraph + 1, 0));
        self.set_caret(next, 0);
        Ok(())
    }

    /// Pastes `text` as typing would, its lines becoming paragraphs; one
    /// undo takes it all back.
    pub fn paste(&mut self, text: &str) -> Result<(), String> {
        self.typing_run = None;
        let text = text.replace("\r\n", "\n").replace('\r', "\n");
        let mut lines = text.split('\n');
        // Every line is a split and an insert, and each of those repainted
        // the document from its paragraph down: pasting n lines cost n
        // repaints of the rest of the document. They are all made first and
        // the document is repainted from the first paragraph they touched,
        // once.
        self.deferred_repaint = Some(usize::MAX);
        // One undo step, however many lines: counted per command, a paste of
        // more than a hundred lines outran the history's 200 entries and
        // could only be undone in part.
        self.executor.begin_group();
        let result = (|| {
            self.insert_text(lines.next().unwrap_or_default())?;
            for line in lines {
                self.split_at_caret()?;
                self.insert_text(line)?;
            }
            Ok(())
        })();
        self.executor.end_group();
        self.typing_run = None;
        let from = self
            .deferred_repaint
            .take()
            .filter(|&from| from != usize::MAX);
        let repainted = match from {
            Some(from) => self.repaint_from(from),
            None => Ok(()),
        };
        result.and(repainted)
    }

    /// Replaces the selection with `text`; the caret follows the text.
    fn replace_selection(&mut self, text: &str) -> Result<(), String> {
        let range = self
            .selection
            .filter(|range| !range.is_collapsed())
            .ok_or("no selection")?;
        let (start, end) = range.normalized();
        self.apply(
            start.paragraph,
            HeadlessCommand::ReplaceRange {
                start_paragraph: start.paragraph,
                start_offset: start.offset,
                end_paragraph: end.paragraph,
                end_offset: end.offset,
                text: text.to_string(),
            },
            true,
        )?;
        self.renderer.set_selection_range(self.selection);
        Ok(())
    }

    /// Shows an IME's composition at the caret in place of the previous one,
    /// off the undo history. A selection goes first, as typing over it would.
    pub fn set_composition(&mut self, text: &str) -> Result<(), String> {
        if self.composition.is_none() && self.selection().is_some() {
            self.replace_selection("")?;
        }
        let (paragraph, start, end) = match self.composition {
            Some(composition) => composition,
            None => {
                let (paragraph, offset) = self.caret().ok_or("no caret")?;
                (paragraph, offset, offset)
            }
        };
        self.apply(
            paragraph,
            HeadlessCommand::ReplaceRange {
                start_paragraph: paragraph,
                start_offset: start,
                end_paragraph: paragraph,
                end_offset: end,
                text: text.to_string(),
            },
            false,
        )?;
        self.composition = Some((paragraph, start, start + text.len()));
        self.set_caret(paragraph, start + text.len());
        Ok(())
    }

    /// Replaces the composition with the committed `text`, as one undoable
    /// edit.
    pub fn commit_composition(&mut self, text: &str) -> Result<(), String> {
        self.typing_run = None;
        if let Some((paragraph, start, end)) = self.composition.take() {
            self.apply(
                paragraph,
                HeadlessCommand::ReplaceRange {
                    start_paragraph: paragraph,
                    start_offset: start,
                    end_paragraph: paragraph,
                    end_offset: end,
                    text: String::new(),
                },
                false,
            )?;
            self.set_caret(paragraph, start);
        }
        if text.is_empty() {
            return Ok(());
        }
        let result = self.insert_text(text);
        self.typing_run = None;
        result
    }

    /// The composition in the text, if one is open: paragraph and byte
    /// range.
    pub fn composition(&self) -> Option<(usize, usize, usize)> {
        self.composition
    }

    pub fn can_undo(&self) -> bool {
        self.executor.can_undo()
    }

    pub fn can_redo(&self) -> bool {
        self.executor.can_redo()
    }

    pub fn undo(&mut self) -> Result<bool, String> {
        self.step_history(true)
    }

    pub fn redo(&mut self) -> Result<bool, String> {
        self.step_history(false)
    }

    fn step_history(&mut self, backwards: bool) -> Result<bool, String> {
        self.typing_run = None;
        self.composition = None;
        let mut selection = self.selection.take();
        let stepped = self.edit_in_place(|this| {
            let mut context = CommandContext::new(&mut this.word_document, &mut selection);
            if backwards {
                this.executor.undo(&mut context)
            } else {
                this.executor.redo(&mut context)
            }
            .map_err(|error| format!("history failed: {error:?}"))
        });
        self.selection = selection;
        if !stepped? {
            return Ok(false);
        }
        self.renderer.set_selection_range(self.selection);
        self.dirty = true;
        self.repaint_all()?;
        Ok(true)
    }

    /// Runs `edit` on the document with the renderer's hold on it let go,
    /// then points the renderer at the result.
    ///
    /// The renderer keeps the document it last laid out, so changing a
    /// paragraph through the shared `Rc` copied the whole document first —
    /// every paragraph, on every keystroke, a tenth of what typing cost. Let
    /// go of, the document is changed where it is. Letting go also forgets
    /// the paragraph hashes the renderer keys by address, which an edit in
    /// place would otherwise leave stale; the copy forgot them too.
    fn edit_in_place<R>(&mut self, edit: impl FnOnce(&mut Self) -> R) -> R {
        // What its passes draw wrong is new: the renderer counts afresh.
        self.renderer.note_style_reference_edit();
        self.renderer.drop_document_cache();
        let result = edit(self);
        if let Some(document) = &self.word_document.document {
            self.renderer.restore_document_cache(Rc::clone(document));
        }
        result
    }

    /// Applies `command` — recorded for undo when `recorded` — and repaints
    /// from `paragraph` down.
    fn apply(
        &mut self,
        paragraph: usize,
        command: HeadlessCommand,
        recorded: bool,
    ) -> Result<(), String> {
        self.typing_run = None;
        let paragraphs = self.paragraph_count();
        let replaces_paragraphs = matches!(
            &command,
            HeadlessCommand::ReplaceRange { start_paragraph, end_paragraph, .. }
                if start_paragraph != end_paragraph
        );
        // A heading a header's STYLEREF shows is shown on pages the pass may
        // not draw again: as it was, and as it is after the edit.
        let shown_before = self.renderer.first_page_showing_style_ref_of(paragraph);
        let request = HeadlessEditRequest {
            commands: vec![command],
        };
        self.edit_in_place(|this| {
            if recorded {
                this.selection = apply_headless_commands_with_executor_to_document(
                    &mut this.word_document,
                    &mut this.executor,
                    this.selection.take(),
                    &request,
                )
                .map_err(|error| format!("edit failed: {error:?}"))?;
            } else {
                apply_headless_commands_to_document(&mut this.word_document, &request)
                    .map_err(|error| format!("edit failed: {error:?}"))?;
            }
            Ok::<(), String>(())
        })?;
        self.dirty = true;
        let paragraph = if replaces_paragraphs {
            // A diagonal cell selection can start before either of its
            // supplied endpoints. The replacement leaves its caret there.
            self.caret()
                .map_or(paragraph, |(caret, _)| paragraph.min(caret))
        } else {
            paragraph
        };
        if let Some(from) = &mut self.deferred_repaint {
            *from = (*from).min(paragraph);
            return Ok(());
        }
        if replaces_paragraphs {
            // Even if the first cell keeps its height, other selected cells
            // can change the pages after it.
            self.repaint_through(paragraph, None, usize::MAX)?;
            let shown_after = self.renderer.first_page_showing_style_ref_of(paragraph);
            self.defer_settle(shown_before.into_iter().chain(shown_after).min());
            return Ok(());
        }
        // Most edits leave their paragraph's place and height alone, and then
        // nothing after it moves: the page it is on is all that changes, and
        // of that page only the paragraph's band — every other pixel stays on
        // the surfaces, which this host keeps between passes. So the first
        // pass stops at the paragraph's page; if the paragraph came out of it
        // where and as tall as it went in, that is all. Otherwise the rest of
        // the document is repainted after it.
        //
        // Only the paragraph's page, top and height place what follows it.
        // Its first line's left edge does not: a centred or right-aligned
        // line starts further left with every character typed into it, and
        // counting that as a move repainted every page after it on each key.
        let geometry = |renderer: &CanvasRenderer<TinySkiaPainter>| {
            (
                renderer.cached_paragraph_start_page(paragraph),
                renderer.cached_paragraph_height(paragraph),
                renderer
                    .paragraph_layout_origin(paragraph)
                    .map(|(page, _, top)| (page, top)),
            )
        };
        let before = geometry(&self.renderer);
        let pages = self.page_count();
        let page = self.paragraph_page(paragraph) + 1;
        self.renderer.set_band_redraw_enabled(true);
        let first = self.repaint_through(paragraph, Some(page - 1), page);
        self.renderer.set_band_redraw_enabled(false);
        first?;
        let held_still = before.1.is_some() && geometry(&self.renderer) == before;
        // A split or a join leaves its paragraph where it was but moves every
        // paragraph after it, so a changed count is never "held still".
        if !(held_still && self.page_count() == pages && self.paragraph_count() == paragraphs) {
            // The rest, from the paragraph after it: the first pass cached
            // the paragraph as it now is, so a pass from it would find it
            // unmoved and stop at its page, leaving the pages below as they
            // were.
            let from = if paragraph + 1 < self.paragraph_count() {
                paragraph + 1
            } else {
                paragraph
            };
            self.repaint_through(from, None, usize::MAX)?;
        }
        let shown_after = self.renderer.first_page_showing_style_ref_of(paragraph);
        let shown = match (shown_before, shown_after) {
            (Some(before), Some(after)) => Some(before.min(after)),
            (before, after) => before.or(after),
        };
        // Drawn again when the shell is idle: the pages from the heading on
        // are a whole-document pass, a thousand body keystrokes.
        self.defer_settle(shown);
        Ok(())
    }

    /// The renderer's incremental sequence, through every page: an edit can
    /// move content onto any page after it, and add pages — as many as it
    /// takes, so the bound is the document's new end, not one page past its
    /// old one (a paste of many lines, or one long line, adds several).
    fn repaint_from(&mut self, paragraph: usize) -> Result<(), String> {
        self.repaint_through(paragraph, None, usize::MAX)?;
        self.defer_settle(None);
        Ok(())
    }

    /// The incremental sequence from `paragraph` through page `last_page`
    /// (1-based); only a pass through every page may change the page count.
    ///
    /// With `draw_from` (a 0-based page), the pages before it are laid out
    /// but not drawn, and keep their pixels. The renderer otherwise repaints
    /// them whole on every pass, so a keystroke cost more the further down
    /// the document it was typed; a caller passes it when nothing before
    /// that page can have changed.
    fn repaint_through(
        &mut self,
        paragraph: usize,
        draw_from: Option<usize>,
        last_page: usize,
    ) -> Result<(), String> {
        let document = self
            .word_document
            .document
            .as_ref()
            .ok_or_else(|| "document went missing".to_string())?
            .clone();
        let first_page = self.paragraph_page(paragraph);
        self.refresh_field_display();
        self.repainted_from = Some(
            self.repainted_from
                .map_or(first_page, |page| page.min(first_page)),
        );
        self.pass_covers_whole_document
            .set(last_page > self.page_count());
        self.renderer
            .prepare_incremental_repaint(paragraph, last_page);
        // Pages past the bound keep their pixels: see `last_paintable_page`.
        self.last_paintable_page.set(last_page.saturating_sub(1));
        let drawn = drawn_pages(&self.resident.borrow(), draw_from);
        self.renderer.set_visible_page_range(drawn);
        let result = self.renderer.render_bounded_to_page_with_parts(
            document,
            &self.options,
            self.word_document.numbering_part.as_ref(),
            self.word_document.header_lines.as_deref(),
            self.word_document.footer_lines.as_deref(),
            Some(&self.word_document.comments),
            last_page,
        );
        self.last_paintable_page.set(usize::MAX);
        self.renderer.clear_visible_page_range();
        self.consume_dirty_regions(last_page.saturating_sub(1));
        result.map_err(|_| "repaint failed".to_string())?;
        if let Some(error) = self.renderer.take_render_error() {
            return Err(error);
        }
        Ok(())
    }

    /// Shows the pages on dark paper, or on the document's own, and repaints
    /// them if that changed anything. Returns whether they were repainted.
    ///
    /// Only the pages on screen change: the document keeps its colours, and
    /// [`Self::export_docx`] writes them.
    pub fn set_dark_paper(&mut self, on: bool) -> Result<bool, String> {
        if self.dark_paper.replace(on) == on {
            return Ok(false);
        }
        // The whole pool: a surface reused when the document grows must not
        // come back on the other paper.
        for page in self.pages.borrow().iter() {
            page.set_dark_paper(on);
        }
        self.repaint_all()?;
        Ok(true)
    }

    /// Sets the clock DATE and TIME fields show from the next repaint on.
    /// Without one they show the result Word saved.
    pub fn set_field_datetime(
        &mut self,
        datetime: Option<jade_office_model::word::fields::FieldDateTime>,
    ) {
        self.field_datetime = datetime;
    }

    /// フィールドの網かけ: which fields' text is drawn on Word's grey (on
    /// screen only). Repaints when it changed; whether it did.
    pub fn set_field_shading(
        &mut self,
        shading: jade_docx_editor::canvas_renderer::FieldShading,
    ) -> Result<bool, String> {
        if self.field_shading == shading {
            return Ok(false);
        }
        self.field_shading = shading.clone();
        self.renderer.set_field_shading(shading);
        self.repaint_all()?;
        Ok(true)
    }

    /// Which fields are drawn shaded.
    pub fn field_shading(&self) -> &jade_docx_editor::canvas_renderer::FieldShading {
        &self.field_shading
    }

    /// トリムマーク and 文字列の範囲 (Word 環境設定 › 表示): the corner marks
    /// and the dotted line round each page's text area. Repaints when they
    /// changed; whether they did.
    pub fn set_page_guides(
        &mut self,
        crop_marks: bool,
        text_boundaries: bool,
    ) -> Result<bool, String> {
        if self.page_guides() == (crop_marks, text_boundaries) {
            return Ok(false);
        }
        self.options.show_crop_marks = crop_marks;
        self.options.show_text_boundaries = text_boundaries;
        self.repaint_all()?;
        Ok(true)
    }

    /// Whether the crop marks and the text boundaries are drawn.
    pub fn page_guides(&self) -> (bool, bool) {
        (
            self.options.show_crop_marks,
            self.options.show_text_boundaries,
        )
    }

    /// Which fields show their codes.
    pub fn field_code_view(&self) -> &jade_docx_editor::fields::FieldCodeView {
        &self.field_codes
    }

    /// Shows the codes of the fields `view` names (⌥F9 every field, ⇧F9
    /// the selected ones) and repaints.
    pub fn set_field_code_view(
        &mut self,
        view: jade_docx_editor::fields::FieldCodeView,
    ) -> Result<(), String> {
        self.field_codes = view;
        self.renderer.set_field_code_display(None);
        self.repaint_all()
    }

    /// Gives the renderer the clock and, while codes are shown, what each
    /// field's runs show. Edits move runs, so the codes are found afresh.
    fn refresh_field_display(&mut self) {
        self.renderer
            .set_current_datetime(self.field_datetime.map(|datetime| {
                jade_docx_editor::canvas_renderer::FieldDateTime {
                    year: datetime.year,
                    month: datetime.month,
                    day: datetime.day,
                    hour: datetime.hour,
                    minute: datetime.minute,
                    second: datetime.second,
                    weekday: datetime.weekday,
                }
            }));
        if self.field_codes == jade_docx_editor::fields::FieldCodeView::default() {
            return;
        }
        let display =
            jade_docx_editor::fields::field_code_display(&self.word_document, &self.field_codes);
        self.renderer.set_field_code_display(Some(display));
    }

    /// Hides the top-level body elements under collapsed headings (Word's
    /// 見出しの折りたたみ) and repaints; empty shows them all again.
    pub fn set_collapsed_blocks(&mut self, blocks: Vec<usize>) -> Result<(), String> {
        self.options.set_collapsed_blocks(blocks);
        self.repaint_all()
    }

    /// Shows or hides Word's formatting marks (表示 → 編集記号) and
    /// repaints.
    pub fn set_formatting_marks(&mut self, show: bool) -> Result<(), String> {
        if self.options.show_formatting_marks == show {
            return Ok(());
        }
        self.options.show_formatting_marks = show;
        self.repaint_all()
    }

    /// Whether the formatting marks show.
    pub fn formatting_marks(&self) -> bool {
        self.options.show_formatting_marks
    }

    /// Shows the formatting marks of some kinds whatever the ¶ toggle says
    /// (Word のオプション → 表示 → 常に画面に表示する編集記号). Whether
    /// anything changed.
    pub fn set_formatting_mark_kinds(
        &mut self,
        kinds: jade_docx_editor::FormattingMarkKinds,
    ) -> Result<bool, String> {
        if self.options.formatting_mark_kinds() == kinds {
            return Ok(false);
        }
        self.options.set_formatting_mark_kinds(kinds);
        self.repaint_all()?;
        Ok(true)
    }

    /// The kinds shown beside the ¶ toggle.
    pub fn formatting_mark_kinds(&self) -> jade_docx_editor::FormattingMarkKinds {
        self.options.formatting_mark_kinds()
    }

    /// Lays the document out in a view's page box — Web レイアウト's strips
    /// the width of the window, 閲覧モード's columns, アウトライン's sheet —
    /// or, with `None`, in its sections' pages again: everything laid out
    /// anew, the pages' surfaces sized to the box. Whether it changed.
    pub fn set_view_geometry(&mut self, geometry: Option<ViewGeometry>) -> Result<bool, String> {
        if self.view.geometry == geometry {
            return Ok(false);
        }
        self.view.geometry = geometry;
        self.renderer.set_view_geometry(geometry);
        self.repaint_all()?;
        Ok(true)
    }

    /// The view's page box, while one is set.
    pub fn view_geometry(&self) -> Option<ViewGeometry> {
        self.view.geometry
    }

    /// Lays the document out again from `docx` — a change made to the
    /// package as a whole (互換モードの変換, a template attached or detached,
    /// pictures compressed, a layout option) — keeping the view's page box,
    /// the marks and the paper, the pages it keeps as pixels and the caret
    /// where it can. The undo history starts afresh; the document is
    /// unsaved.
    pub fn reload(&mut self, docx: &[u8]) -> Result<(), String> {
        let resident = self.resident.borrow().clone();
        let caret = self.caret();
        let mut fresh = Self::open_resident(
            docx,
            self.scale,
            Rc::clone(&self.fonts),
            Rc::clone(&self.measurer),
            resident,
        )?;
        fresh.dirty = true;
        fresh.field_codes = self.field_codes.clone();
        fresh.field_shading = self.field_shading.clone();
        fresh.renderer.set_field_shading(self.field_shading.clone());
        fresh.field_datetime = self.field_datetime;
        fresh.options.show_formatting_marks = self.options.show_formatting_marks;
        fresh.options.show_crop_marks = self.options.show_crop_marks;
        fresh.options.show_text_boundaries = self.options.show_text_boundaries;
        fresh
            .options
            .set_formatting_mark_kinds(self.options.formatting_mark_kinds());
        let dark = self.dark_paper.get();
        let view = self.view.clone();
        *self = fresh;
        if view.geometry.is_some() {
            self.set_view_geometry(view.geometry)?;
        }
        if view.indents.is_some() {
            self.set_outline_indents(view.indents.map(|indents| (*indents).clone()))?;
        }
        if dark {
            self.set_dark_paper(true)?;
        } else {
            self.repaint_all()?;
        }
        if let Some((paragraph, offset)) = caret {
            let paragraph = paragraph.min(self.paragraph_count().saturating_sub(1));
            let length = self.word_document.rendered_paragraph_len(paragraph);
            self.place_caret(paragraph, offset.min(length));
        }
        Ok(())
    }

    /// The page setup of the section page `page` (0-based) is in: what
    /// 下書き and 余白を表示しない cut each page to.
    pub fn page_section_layout(
        &self,
        page: usize,
    ) -> jade_docx_headless_api::HeadlessSectionLayout {
        let section = self.renderer.section_index_for_zero_based_page(page);
        self.word_document.section_layout(Some(section))
    }

    /// アウトライン: each paragraph set in by its outline level (CSS px
    /// from the margin), or `None` for its own indents. Whether it changed.
    pub fn set_outline_indents(
        &mut self,
        indents: Option<std::collections::HashMap<usize, f64>>,
    ) -> Result<bool, String> {
        let indents = indents.map(Rc::new);
        if self.view.indents == indents {
            return Ok(false);
        }
        self.view.indents = indents.clone();
        self.renderer.set_outline_indents(indents);
        self.repaint_all()?;
        Ok(true)
    }

    /// The top-level body elements collapsed headings hide.
    pub fn collapsed_blocks(&self) -> &[usize] {
        self.options.collapsed_blocks()
    }

    /// 変更内容の表示 and 変更履歴とコメントの表示: tracked changes marked up
    /// or not, the original shown in place of the final text, and the
    /// view's change bars, reviewer colours and filters. Only the pages
    /// change; repaints when anything did.
    pub fn set_revision_display(
        &mut self,
        markup: bool,
        original: bool,
        view: jade_docx_editor::revision_view::RevisionView,
    ) -> Result<bool, String> {
        let original = original && !markup;
        if self.options.render_changes == markup
            && self.options.render_original == original
            && *self.options.revision_view() == view
        {
            return Ok(false);
        }
        self.options.render_changes = markup;
        self.options.render_original = original;
        self.options.set_revision_view(view);
        self.repaint_all()?;
        Ok(true)
    }

    /// Spelling and grammar marks on the pages, on or off; each change
    /// starts afresh.
    pub fn set_proofing(&mut self, on: bool) -> Result<(), String> {
        let (_, generation) = self.renderer.spelling_state();
        self.renderer
            .configure_spelling(on, generation.wrapping_add(1));
        self.repaint_all()
    }

    pub fn proofing(&self) -> bool {
        self.renderer.spelling_state().0
    }

    /// Asks `check` about the spans drawn since the last call and draws its
    /// answers; returns whether the pages changed.
    #[allow(clippy::type_complexity)]
    pub fn proof_pending(
        &mut self,
        check: &mut dyn FnMut(
            &str,
            usize,
            usize,
            Option<&str>,
        ) -> Vec<jade_docx_editor::plugins::spelling::ProofingIssue>,
    ) -> Result<bool, String> {
        let (on, generation) = self.renderer.spelling_state();
        if !on {
            return Ok(false);
        }
        let mut changed = false;
        for request in self.renderer.take_pending_spelling() {
            let issues = check(
                &request.text,
                request.start,
                request.end,
                request.language.as_deref(),
            );
            changed |= self
                .renderer
                .apply_proofing_issues(generation, &request.key, &issues);
        }
        if changed {
            self.repaint_all()?;
        }
        Ok(changed)
    }

    /// Whether tracked changes are marked up, and whether the original is
    /// shown in place of the final text.
    pub fn revision_display(&self) -> (bool, bool) {
        (self.options.render_changes, self.options.render_original)
    }

    /// Every page from scratch: undo can change content anywhere.
    fn repaint_all(&mut self) -> Result<(), String> {
        // Whatever asked for it — an edit, an undo, a view that lays the
        // document out otherwise — may leave STYLEREFs wrong afresh.
        self.renderer.note_style_reference_edit();
        self.repainted_from = Some(0);
        let document = self
            .word_document
            .document
            .as_ref()
            .ok_or_else(|| "document went missing".to_string())?
            .clone();
        self.renderer.sync_word_document(&self.word_document);
        self.refresh_field_display();
        self.renderer.invalidate_paragraph_content_hash_cache();
        self.renderer.mark_full_repaint();
        self.pass_covers_whole_document.set(true);
        let drawn = drawn_pages(&self.resident.borrow(), None);
        self.renderer.set_visible_page_range(drawn);
        let rendered = self.renderer.render_with_numbering_rc(
            document,
            &self.options,
            self.word_document.numbering_part.as_ref(),
            self.word_document.header_lines.as_deref(),
            self.word_document.footer_lines.as_deref(),
            Some(&self.word_document.comments),
        );
        self.renderer.clear_visible_page_range();
        rendered.map_err(|_| "repaint failed".to_string())?;
        self.consume_dirty_regions(usize::MAX);
        if let Some(error) = self.renderer.take_render_error() {
            return Err(error);
        }
        self.follow_page_box()?;
        // This pass drew every resident page from the document as it is:
        // what an edit left for later is drawn by now, or flagged again.
        self.deferred_settle = DeferredSettle::default();
        self.settle_page_chrome(false, None)
    }

    /// When an edit has changed the page box — the page turned, another
    /// paper — the renderer is built again to it, as opening the document
    /// builds it. One built to another box went on laying the text out to
    /// that box's width: turned to landscape, the lines kept their portrait
    /// width and ran over each other on the wider pages.
    fn follow_page_box(&mut self) -> Result<(), String> {
        let size = self.renderer.layout_page_size();
        if size == self.built_for || size.0 <= 1.0 || size.1 <= 1.0 {
            return Ok(());
        }
        let resident = self.resident.borrow().clone();
        let Opened { renderer, host } = Self::render(
            &self.word_document,
            &self.options,
            &self.view,
            size,
            self.scale,
            (&self.fonts, &self.measurer),
            resident,
            self.field_datetime,
        )?;
        let dark = self.dark_paper.get();
        self.renderer = renderer;
        self.renderer.set_field_shading(self.field_shading.clone());
        self.pages = host.pages;
        self.rendered_pages = host.rendered;
        self.pass_covers_whole_document = host.whole;
        self.last_paintable_page = host.limit;
        self.dark_paper = host.dark;
        self.resident = host.resident;
        self.page_sizes = host.sizes;
        self.built_for = size;
        self.renderer.set_caret_affinity(self.affinity);
        self.renderer.set_selection_range(self.selection);
        self.repainted_from = Some(0);
        self.repainted_pages.extend(0..self.page_count());
        // Painted on the document's own paper: back on the paper on show.
        if dark {
            self.set_dark_paper(true)?;
        }
        Ok(())
    }

    // ---- pictures and shapes ------------------------------------------------

    /// The picture or shape under a point in document coordinates, as the
    /// last paint placed it: a press there takes hold of it rather than
    /// putting the caret behind it.
    pub fn object_at(&self, x: f64, document_y: f64) -> Option<PlacedObject> {
        self.renderer.hit_test_object(x, document_y).map(placed)
    }

    /// Where a picture or shape is on its page, as the last paint placed it.
    pub fn object_region(&self, target: FloatingObjectTarget) -> Option<PlacedObject> {
        self.renderer.object_region(target).map(placed)
    }

    // ---- saving -------------------------------------------------------------

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// A recovered snapshot still needs saving, even before the first edit.
    /// This changes save state without adding an edit to the undo history.
    pub fn mark_recovered(&mut self) {
        self.dirty = true;
    }

    /// The document's pages as a PDF, independent of screen layout, collapsed
    /// headings, editing marks, dark paper and display resolution. Rendering a
    /// separate snapshot also leaves the editor untouched if output fails.
    pub fn export_pdf(&mut self) -> Result<Vec<u8>, String> {
        self.export_pdf_from_docx(&self.word_docx()?)
    }

    fn export_pdf_from_docx(&self, bytes: &[u8]) -> Result<Vec<u8>, String> {
        let mut printed = self.open_for_output(bytes)?;
        let mut pages = Vec::with_capacity(printed.page_count());
        for index in 0..printed.page_count() {
            printed.set_resident_pages(index..index + 1)?;
            let page = printed
                .page(index)
                .ok_or_else(|| format!("page {} did not paint", index + 1))?;
            let (width, height) = printed
                .page_sizes
                .borrow()
                .get(index)
                .copied()
                .unwrap_or_else(|| printed.page_size());
            pages.push(crate::pdf::PdfPage {
                // CSS px to points.
                width_pt: width * 0.75,
                height_pt: height * 0.75,
                pixel_width: page.width(),
                pixel_height: page.height(),
                rgba: page.rgba_premultiplied(),
            });
        }
        crate::pdf::pdf_of_pages(&pages)
    }

    /// The document as `.docx` bytes, every edit in it, without marking it
    /// saved: what a copy in another format is made from.
    pub fn word_docx(&self) -> Result<Vec<u8>, String> {
        self.word_document
            .export_docx()
            .map_err(|error| format!("cannot save: {error:?}"))
    }

    /// The document as `.docx` bytes, every edit in it; marks it saved.
    pub fn export_docx(&mut self) -> Result<Vec<u8>, String> {
        self.export_docx_with(Ok)
    }

    /// Marks the document saved only after the format conversion or protection
    /// step succeeds. A failed save must retain the unsaved state and undo history.
    pub fn export_docx_with(
        &mut self,
        finish: impl FnOnce(Vec<u8>) -> Result<Vec<u8>, String>,
    ) -> Result<Vec<u8>, String> {
        let bytes = finish(self.word_docx()?)?;
        self.dirty = false;
        Ok(bytes)
    }
}

/// A picture or shape as the renderer placed it.
fn placed(info: jade_docx_editor::canvas_renderer::ObjectDebugInfo) -> PlacedObject {
    PlacedObject {
        target: FloatingObjectTarget {
            paragraph_index: info.paragraph_index,
            run_index: info.run_index,
            kind: info.kind,
        },
        page: info.page.saturating_sub(1),
        x: info.x,
        y: info.y,
        width: info.width,
        height: info.height,
    }
}

/// A renderer just built, and the handles on its host's state.
struct Opened {
    renderer: CanvasRenderer<TinySkiaPainter>,
    host: HostHandles,
}

/// The host's state the document reads and sets after the renderer has
/// taken the host.
struct HostHandles {
    pages: Rc<RefCell<Vec<TinySkiaPainter>>>,
    rendered: Rc<Cell<usize>>,
    whole: Rc<Cell<bool>>,
    limit: Rc<Cell<usize>>,
    dark: Rc<Cell<bool>>,
    resident: Rc<RefCell<Range<usize>>>,
    sizes: Rc<RefCell<Vec<(f64, f64)>>>,
}

/// The pages a pass may draw on, 1-based as the renderer counts them: the
/// resident ones, from `draw_from` (0-based) on. `None` for every page.
fn drawn_pages(resident: &Range<usize>, draw_from: Option<usize>) -> Option<RangeInclusive<usize>> {
    let start = resident.start.max(draw_from.unwrap_or(0));
    if start == 0 && resident.end == usize::MAX {
        return None;
    }
    if start >= resident.end {
        // Nothing to draw: a page past any document's end.
        return Some(usize::MAX..=usize::MAX);
    }
    Some((start + 1)..=resident.end)
}
