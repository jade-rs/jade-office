//! Translates HTML's omitted rowspan cells to the rectangular clipboard grid.

use std::collections::BTreeMap;
use std::ops::Range;

use super::{attribute, css_color, ClipParagraph};
use crate::word::clipboard::{ClipRow, ClipTable};

/// Limits work introduced by expanding untrusted HTML span attributes.
const MAX_GRID_CELLS: usize = 100_000;
const MAX_COLUMN_SPAN: usize = 1_000;

struct Cell {
    paragraphs: Range<usize>,
    columns: usize,
    rows: usize,
    color: Option<String>,
    width: Option<f32>,
}

impl Cell {
    fn new(tag: &str, first: usize) -> Self {
        let span = |name, limit| {
            attribute(tag, name)
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, limit)
        };
        Self {
            paragraphs: first..first,
            columns: span("colspan", MAX_COLUMN_SPAN),
            rows: span("rowspan", MAX_GRID_CELLS),
            color: property(tag, "background-color")
                .or_else(|| attribute(tag, "bgcolor"))
                .and_then(|value| css_color(&value))
                .map(|color| format!("#{color}")),
            width: width(tag),
        }
    }
}

fn property(tag: &str, name: &str) -> Option<String> {
    attribute(tag, "style")?
        .split(';')
        .filter_map(|entry| entry.split_once(':'))
        .filter(|(key, _)| key.trim().eq_ignore_ascii_case(name))
        .map(|(_, value)| {
            value
                .trim()
                .trim_end_matches("!important")
                .trim()
                .to_string()
        })
        .last()
}

fn width(tag: &str) -> Option<f32> {
    fn points(value: &str, pixels_by_default: bool) -> Option<f32> {
        let value = value.trim().to_ascii_lowercase();
        let (number, scale) = if let Some(number) = value.strip_suffix("pt") {
            (number, 1.0)
        } else if let Some(number) = value.strip_suffix("px") {
            (number, 0.75)
        } else if pixels_by_default {
            (value.as_str(), 0.75)
        } else {
            return None;
        };
        let width = number.trim().parse::<f32>().ok()? * scale;
        (width.is_finite() && width > 0.0).then_some(width)
    }

    property(tag, "width")
        .and_then(|value| points(&value, false))
        .or_else(|| attribute(tag, "width").and_then(|value| points(&value, true)))
}

#[derive(Default)]
struct Row {
    cells: Vec<Cell>,
    header: bool,
}

pub(super) struct Import {
    first: usize,
    depth: usize,
    nested: bool,
    rows: Vec<Row>,
    row_open: bool,
    header: bool,
    columns: Vec<Option<f32>>,
    cell: Option<Cell>,
}

impl Import {
    pub(super) fn new(first: usize) -> Self {
        Self {
            first,
            depth: 1,
            nested: false,
            rows: Vec::new(),
            row_open: false,
            header: false,
            columns: Vec::new(),
            cell: None,
        }
    }

    pub(super) fn start_nested(&mut self) {
        self.depth += 1;
        self.nested = true;
    }

    pub(super) fn end_nested(&mut self) {
        self.depth -= 1;
    }

    pub(super) fn is_outer(&self) -> bool {
        self.depth == 1
    }

    pub(super) fn header(&mut self, header: bool) {
        self.header = header;
    }

    pub(super) fn column(&mut self, tag: &str) {
        let span = attribute(tag, "span")
            .and_then(|value| value.parse::<usize>().ok())
            .unwrap_or(1)
            .clamp(1, MAX_COLUMN_SPAN);
        if self.columns.len() + span > MAX_COLUMN_SPAN {
            return;
        }
        self.columns.resize(self.columns.len() + span, width(tag));
    }

    pub(super) fn start_row(&mut self) {
        self.rows.push(Row {
            header: self.header,
            ..Row::default()
        });
        self.row_open = true;
    }

    pub(super) fn end_row(&mut self) {
        self.row_open = false;
    }

    pub(super) fn start_cell(&mut self, tag: &str, first: usize) {
        if !self.row_open {
            self.start_row();
        }
        self.cell = Some(Cell::new(tag, first));
    }

    pub(super) fn cell_start(&self) -> Option<usize> {
        self.cell.as_ref().map(|cell| cell.paragraphs.start)
    }

    pub(super) fn end_cell(&mut self, last: usize) {
        if let Some(mut cell) = self.cell.take() {
            cell.paragraphs.end = last;
            if let Some(row) = self.rows.last_mut() {
                row.cells.push(cell);
            }
        }
    }

    /// Reorder an imported table only after its paragraph coverage and grid have been validated.
    pub(super) fn finish(self, paragraphs: &mut Vec<ClipParagraph>) -> Option<ClipTable> {
        if self.nested || self.rows.is_empty() {
            return None;
        }
        let mut source = self.first;
        for cell in self.rows.iter().flat_map(|row| &row.cells) {
            if cell.paragraphs.start != source || cell.paragraphs.is_empty() {
                return None;
            }
            source = cell.paragraphs.end;
        }
        if source != paragraphs.len() || source == self.first {
            return None;
        }

        // Each active span occupies columns in this and later rows. Keep its
        // continuation as one physical cell, even when it spans columns.
        let mut active = BTreeMap::<usize, (usize, usize)>::new();
        let mut grid = Vec::new();
        let mut widths = self.columns;
        let mut columns = widths.len();
        let mut merges = Vec::new();
        let mut shading = Vec::new();
        let mut headers = Vec::new();
        let row_count = self.rows.len();
        for (row, imported) in self.rows.into_iter().enumerate() {
            if imported.header {
                headers.push(ClipRow {
                    row,
                    header: true,
                    cant_split: false,
                    height: None,
                });
            }
            active.retain(|_, (_, end_row)| row < *end_row);
            let mut placements: BTreeMap<_, _> = active
                .iter()
                .map(|(&column, &(span, _))| (column, (span, None)))
                .collect();
            let mut next = 0;
            for cell in imported.cells {
                while let Some(&(span, _)) = placements.get(&next) {
                    next += span;
                }
                let end = next + cell.columns;
                if end > MAX_COLUMN_SPAN || placements.range(next..end).next().is_some() {
                    return None;
                }
                // Clamp a rowspan at the last row of the HTML table.
                let rows = cell.rows.min(row_count - row);
                if cell.columns > 1 || rows > 1 {
                    merges.push((row, next, cell.columns, rows));
                }
                if rows > 1 {
                    active.insert(next, (cell.columns, row + rows));
                }
                if let Some(width) = cell.width.filter(|_| cell.columns == 1) {
                    if widths.len() < end {
                        widths.resize(end, None);
                    }
                    widths[next].get_or_insert(width);
                }
                if let Some(color) = cell.color {
                    shading.push((row, next, color));
                }
                placements.insert(next, (cell.columns, Some(cell.paragraphs)));
                next = end;
            }
            if let Some((&last, &(span, _))) = placements.last_key_value() {
                columns = columns.max(last + span);
            }
            if row + 1 > MAX_GRID_CELLS / columns.max(1) {
                return None;
            }
            grid.push(placements);
        }
        if columns == 0 || grid.len() > MAX_GRID_CELLS / columns {
            return None;
        }

        let mut incoming = paragraphs.drain(self.first..).map(Some).collect::<Vec<_>>();
        let mut counts = Vec::new();
        let mut spans = Vec::new();
        for row in grid {
            let mut column = 0;
            for (at, (span, range)) in row {
                while column < at {
                    paragraphs.push(ClipParagraph::default());
                    spans.push(1);
                    counts.push(1);
                    column += 1;
                }
                spans.push(span);
                if let Some(range) = range {
                    counts.push(range.len());
                    paragraphs.extend(range.map(|index| {
                        incoming[index - self.first]
                            .take()
                            .expect("validated cell paragraph")
                    }));
                } else {
                    counts.push(1);
                    paragraphs.push(ClipParagraph::default());
                }
                column += span;
            }
            while column < columns {
                paragraphs.push(ClipParagraph::default());
                spans.push(1);
                counts.push(1);
                column += 1;
            }
        }
        let widths = if widths.len() == columns {
            widths
                .into_iter()
                .collect::<Option<Vec<_>>>()
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        Some(ClipTable {
            first: self.first,
            cells: paragraphs.len() - self.first,
            columns,
            cell_paragraphs: omit_ones(counts),
            cell_spans: omit_ones(spans),
            merges,
            shading,
            widths,
            rows: headers,
            ..ClipTable::default()
        })
    }
}

fn omit_ones(values: Vec<usize>) -> Vec<usize> {
    if values.iter().all(|&value| value == 1) {
        Vec::new()
    } else {
        values
    }
}

struct ExportCell {
    column: usize,
    span: usize,
    paragraphs: Range<usize>,
}

/// Writes a clipboard grid without duplicating the covered cells of a rowspan.
pub(super) fn write_html(
    table: &ClipTable,
    paragraphs: &[ClipParagraph],
    html: &mut String,
    write_paragraph: impl Fn(&ClipParagraph, &mut String),
) -> bool {
    use std::fmt::Write;

    if table.nested_grid.is_some()
        || table.columns == 0
        || table.columns > MAX_COLUMN_SPAN
        || paragraphs.is_empty()
    {
        return false;
    }
    // Plan the cells first so invalid external clip metadata falls back to
    // paragraphs without leaving a half-written table in the fragment.
    let cell_count = if table.cell_paragraphs.is_empty() {
        paragraphs.len()
    } else {
        table.cell_paragraphs.len()
    };
    let mut rows = vec![Vec::<ExportCell>::new()];
    let mut column = 0;
    let mut first = 0usize;
    for cell in 0..cell_count {
        let count = table.cell_paragraphs.get(cell).copied().unwrap_or(1);
        let span = table.cell_spans.get(cell).copied().unwrap_or(1);
        let Some(last) = first.checked_add(count) else {
            return false;
        };
        if count == 0 || last > paragraphs.len() || span == 0 || span > table.columns - column {
            return false;
        }
        if column == 0 && !rows.last().expect("a row").is_empty() {
            rows.push(Vec::new());
        }
        rows.last_mut().expect("a row").push(ExportCell {
            column,
            span,
            paragraphs: first..last,
        });
        column = (column + span) % table.columns;
        first = last;
    }
    if first != paragraphs.len() || column != 0 {
        return false;
    }

    let merges: BTreeMap<_, _> = table
        .merges
        .iter()
        .map(|&(row, column, columns, rows)| ((row, column), (columns, rows)))
        .collect();
    let colors: BTreeMap<_, _> = table
        .shading
        .iter()
        .filter_map(|(row, column, color)| Some(((*row, *column), css_color(color)?)))
        .collect();

    html.push_str("<table style=\"border-collapse:collapse\">");
    if table.widths.len() == table.columns {
        html.push_str("<colgroup>");
        for &width in &table.widths {
            if width.is_finite() && width > 0.0 {
                let _ = write!(html, "<col style=\"width:{width}pt\">");
            } else {
                html.push_str("<col>");
            }
        }
        html.push_str("</colgroup>");
    }
    let mut covered_until = vec![0; table.columns];
    let headers = table
        .rows
        .iter()
        .take_while(|row| row.header)
        .enumerate()
        .take_while(|(index, row)| *index == row.row)
        .count()
        .min(rows.len());
    // HTML row groups cannot share a spanning cell.
    let headers = if merges
        .iter()
        .any(|(&(row, _), &(_, rowspan))| row < headers && row.saturating_add(rowspan) > headers)
    {
        0
    } else {
        headers
    };
    let has_body = headers < rows.len();
    if headers > 0 {
        html.push_str("<thead>");
    }
    for (row, cells) in rows.into_iter().enumerate() {
        if row == headers {
            if headers > 0 {
                html.push_str("</thead>");
            }
            html.push_str("<tbody>");
        }
        html.push_str("<tr>");
        for ExportCell {
            column,
            span,
            paragraphs: range,
        } in cells
        {
            if covered_until[column] > row {
                continue;
            }
            let rowspan = merges
                .get(&(row, column))
                .filter(|&&(width, _)| width == span)
                .map_or(1, |&(_, height)| height);
            html.push_str("<td");
            if span > 1 {
                let _ = write!(html, " colspan=\"{span}\"");
            }
            if rowspan > 1 {
                let _ = write!(html, " rowspan=\"{rowspan}\"");
                covered_until[column..column + span].fill(row.saturating_add(rowspan));
            }
            if let Some(color) = colors.get(&(row, column)) {
                let _ = write!(html, " style=\"background-color:#{color}\"");
            }
            html.push('>');
            for paragraph in &paragraphs[range] {
                write_paragraph(paragraph, html);
            }
            html.push_str("</td>");
        }
        html.push_str("</tr>");
    }
    html.push_str(if has_body { "</tbody>" } else { "</thead>" });
    html.push_str("</table>");
    true
}
