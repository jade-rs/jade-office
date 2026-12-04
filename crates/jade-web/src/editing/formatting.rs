//! The ribbon's commands on the browser build's Word document: it is a
//! [`WordSession`], so it gets `jade-office-model`'s [`WordFormatting`] — the
//! same formatting, style and table commands the native app runs.

use jade_docx_editor::commands::{Command, CommandContext};
use jade_docx_editor::headless_api::apply_headless_commands_with_executor_to_document;
use jade_docx_editor::word_document::WordDocument;
use jade_docx_headless_api::{HeadlessCommand, HeadlessEditRequest};
pub use jade_office_model::word::{
    style_gallery, CellLayout, CellStep, CharacterFormat, FindOptions, FormatState, Found,
    GalleryStyle, Hyperlink, LinkDraft, LinkTarget, ListKind, ParagraphBorders, ParagraphStyle,
    TableBorders, TableCell, TableCommand, WordFind, WordFormatting, WordLinks, WordSession,
};
use jade_selection::SelectionRange;

use super::EditableDocument;

impl WordSession for EditableDocument {
    fn word_document(&self) -> &WordDocument {
        &self.word_document
    }

    fn selection_range(&self) -> Option<SelectionRange> {
        self.selection
    }

    fn set_selection_range(&mut self, range: Option<SelectionRange>) {
        self.typing_run = None;
        self.selection = range;
        self.renderer.set_selection_range(range);
    }

    fn apply_command(
        &mut self,
        command: HeadlessCommand,
        keep_selection: bool,
    ) -> Result<(), String> {
        self.typing_run = None;
        let before = self.selection;
        let after = apply_headless_commands_with_executor_to_document(
            &mut self.word_document,
            &mut self.executor,
            self.selection.take(),
            &HeadlessEditRequest {
                commands: vec![command],
            },
        );
        let after = match after {
            Ok(after) => after,
            Err(error) => {
                self.selection = before;
                return Err(format!("edit failed: {error:?}"));
            }
        };
        self.finish_command(before, after, keep_selection)
    }

    fn apply_commands(
        &mut self,
        commands: Vec<HeadlessCommand>,
        keep_selection: bool,
    ) -> Result<(), String> {
        if commands.is_empty() {
            return Ok(());
        }
        self.typing_run = None;
        let before = self.selection;
        self.executor.begin_group();
        let after = apply_headless_commands_with_executor_to_document(
            &mut self.word_document,
            &mut self.executor,
            self.selection.take(),
            &HeadlessEditRequest { commands },
        );
        let after = match after {
            Ok(after) => {
                self.executor.end_group();
                after
            }
            Err(error) => {
                // The ones that ran come back off: the batch is one action.
                let mut selection = before;
                let mut context = CommandContext::new(&mut self.word_document, &mut selection);
                self.executor.abort_group(&mut context);
                self.selection = before;
                self.repaint_all()?;
                return Err(format!("edit failed: {error:?}"));
            }
        };
        self.finish_command(before, after, keep_selection)
    }

    fn execute_command(
        &mut self,
        command: Box<dyn Command>,
        keep_selection: bool,
    ) -> Result<(), String> {
        self.typing_run = None;
        let before = self.selection;
        let mut selection = self.selection;
        let mut context = CommandContext::new(&mut self.word_document, &mut selection);
        self.executor
            .execute(command, &mut context)
            .map_err(|error| format!("edit failed: {error:?}"))?;
        self.finish_command(before, selection, keep_selection)
    }

    fn begin_edit_group(&mut self) -> usize {
        self.executor.begin_group();
        0
    }

    fn end_edit_group(&mut self, _mark: usize) {
        self.executor.end_group();
    }

    fn cell_id_for_paragraph(&self, paragraph: usize) -> Option<usize> {
        self.renderer.cell_id_for_paragraph(paragraph)
    }

    fn cell_layout(&self, cell_id: usize) -> Option<&CellLayout> {
        self.renderer.cell_layout(cell_id)
    }

    fn cell_layouts(&self) -> &[CellLayout] {
        self.renderer.cell_layouts_debug_ref()
    }

    fn table_order_for(&self, table_id: usize) -> Option<usize> {
        self.renderer.table_order_for(table_id)
    }

    fn hyperlink_regions(&self) -> Vec<jade_docx_editor::canvas_renderer::HyperlinkRegion> {
        self.renderer
            .derive_hyperlink_regions_from_document(&self.word_document)
    }

    fn text_regions(
        &self,
        start: (usize, usize),
        end: (usize, usize),
    ) -> Vec<jade_docx_editor::canvas_renderer::TextRegion> {
        self.renderer.text_range_regions(
            jade_selection::TextPosition::new(start.0, start.1),
            jade_selection::TextPosition::new(end.0, end.1),
        )
    }

    fn explicitly_selected_cell(&self) -> Option<usize> {
        let (anchor, focus) = self.renderer.selection_manager().cell_selection_span()?;
        (anchor == focus).then_some(anchor)
    }

    fn select_cells(&mut self, anchor_cell: usize, focus_cell: usize) -> Result<(), String> {
        let range = self
            .renderer
            .cell_selection_range(anchor_cell, focus_cell)
            .ok_or_else(|| "the cells are not in one table".to_string())?;
        self.composition = None;
        self.selection = Some(range);
        self.renderer.set_selection_range(Some(range));
        self.renderer.set_cell_selection(anchor_cell, focus_cell);
        Ok(())
    }

    fn page_count(&self) -> Option<usize> {
        Some(EditableDocument::page_count(self))
    }

    fn position_metrics(
        &self,
        (paragraph, offset): jade_office_model::word::Position,
    ) -> Option<(f64, f64, f64)> {
        self.renderer
            .caret_metrics_at(jade_selection::TextPosition::new(paragraph, offset))
            .map(|metrics| (metrics.x, metrics.absolute_top, metrics.height))
    }

    fn paragraph_page(&self, paragraph: usize) -> Option<usize> {
        self.renderer
            .caret_metrics_at(jade_selection::TextPosition::new(paragraph, 0))
            .map(|metrics| self.page_and_offset(metrics.absolute_top).0 + 1)
            .or_else(|| self.renderer.cached_paragraph_start_page(paragraph))
    }

    fn page_label(&self, page: usize) -> Option<jade_docx_editor::fields::PageLabel> {
        let index = page
            .checked_sub(1)
            .filter(|&index| index < self.page_count())?;
        self.renderer.displayed_page_labels().get(index).cloned()
    }

    /// One pass over the renderer: `page_label` rebuilds the list each call.
    fn displayed_page_labels(&self) -> Vec<jade_docx_editor::fields::PageLabel> {
        let mut labels = self.renderer.displayed_page_labels();
        labels.truncate(self.page_count());
        labels
    }

    fn has_page_labels(&self) -> bool {
        self.renderer.has_page_labels()
    }

    /// A bounded pass (a keystroke's band redraw) can leave the layout
    /// short of the document's end: one full pass then gives every page
    /// its number.
    fn complete_layout(&mut self) -> bool {
        if self.renderer.last_layout_complete() {
            return true;
        }
        self.repaint_all().is_ok() && self.renderer.last_layout_complete()
    }

    fn math_zones(&self) -> Vec<jade_docx_editor::canvas_renderer::MathZone> {
        self.renderer.math_zones().to_vec()
    }

    fn paragraph_origin(&self, paragraph: usize) -> Option<(usize, f64, f64)> {
        self.renderer.paragraph_layout_origin(paragraph)
    }

    fn object_region(&self, paragraph: usize, run: usize) -> Option<(usize, f64, f64, f64, f64)> {
        use jade_docx_editor::word_document::{FloatingObjectKind, FloatingObjectTarget};
        self.renderer
            .object_region(FloatingObjectTarget {
                paragraph_index: paragraph,
                run_index: run,
                kind: FloatingObjectKind::Image,
            })
            .map(|region| {
                (
                    region.page.saturating_sub(1),
                    region.x,
                    region.y,
                    region.width,
                    region.height,
                )
            })
    }
}

impl EditableDocument {
    /// The tail of a ribbon command: the selection it leaves, and the whole
    /// document repainted — a format can move every line after it, and a
    /// table edit every paragraph, as undo repaints it.
    fn finish_command(
        &mut self,
        before: Option<SelectionRange>,
        after: Option<SelectionRange>,
        keep_selection: bool,
    ) -> Result<(), String> {
        self.composition = None;
        self.dirty = true;
        self.selection = if keep_selection {
            before
        } else {
            after.or(before)
        };
        self.renderer.set_selection_range(self.selection);
        self.repaint_all()
    }
}

/// The browser build's pages show tracked changes as the markup views say.
impl jade_office_model::word::markup::WordMarkupDisplay for EditableDocument {
    fn set_revision_display(
        &mut self,
        markup: bool,
        original: bool,
        view: jade_docx_editor::revision_view::RevisionView,
    ) -> Result<bool, String> {
        EditableDocument::set_revision_display(self, markup, original, view)
    }
}

/// The browser build's pages show proofing marks from any checker.
impl jade_office_model::word::proofing::WordProofingDisplay for EditableDocument {
    fn set_proofing(&mut self, on: bool) -> Result<(), String> {
        EditableDocument::set_proofing(self, on)
    }

    fn proofing(&self) -> bool {
        EditableDocument::proofing(self)
    }

    fn proof_with(
        &mut self,
        checker: &mut dyn jade_office_model::word::proofing::SpellChecker,
    ) -> Result<bool, String> {
        EditableDocument::proof_pending(self, &mut |text, start, end, language| {
            checker.check(text, start, end, language)
        })
    }
}

/// The browser build's document can be opened read-only.
impl jade_office_model::word::protection::WordReadOnly for EditableDocument {
    fn set_opened_read_only(&mut self, read_only: bool) {
        self.word_document.set_opened_read_only(read_only);
    }

    fn opened_read_only(&self) -> bool {
        self.word_document.opened_read_only()
    }
}
