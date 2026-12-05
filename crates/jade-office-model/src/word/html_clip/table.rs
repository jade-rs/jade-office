//! Translates HTML's omitted rowspan cells to the rectangular clipboard grid.

use std::collections::BTreeMap;
use std::ops::Range;

use jade_docx_reader::document::{
    BodyElement, Paragraph, Table, TableCell, TableColumn, TableLayoutMode, TableRow,
};

use super::{attribute, css_color, ClipParagraph, IncomingParagraph};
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
        .rfind(|(key, _)| key.trim().eq_ignore_ascii_case(name))
        .map(|(_, value)| {
            value
                .trim()
                .trim_end_matches("!important")
                .trim()
                .to_string()
        })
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

struct ChildTable {
    end: usize,
    table: Table,
}

struct Placement {
    span: usize,
    paragraphs: Option<Range<usize>>,
    vertical_merge: Option<&'static str>,
    color: Option<String>,
}

impl Placement {
    fn empty(span: usize, vertical_merge: Option<&'static str>) -> Self {
        Self {
            span,
            vertical_merge,
            paragraphs: None,
            color: None,
        }
    }
}

pub(super) struct Imported {
    pub(super) clip: ClipTable,
    pub(super) layout: Option<Table>,
}

pub(super) struct Import {
    first: usize,
    children: BTreeMap<usize, ChildTable>,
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
            children: BTreeMap::new(),
            rows: Vec::new(),
            row_open: false,
            header: false,
            columns: Vec::new(),
            cell: None,
        }
    }

    pub(super) fn add_child(&mut self, paragraphs: Range<usize>, table: Table) {
        self.children.insert(
            paragraphs.start,
            ChildTable {
                end: paragraphs.end,
                table,
            },
        );
    }

    pub(super) fn cell_ends_with_table(&self, paragraphs: Range<usize>) -> bool {
        self.children
            .range(paragraphs.clone())
            .next_back()
            .is_some_and(|(_, child)| child.end == paragraphs.end)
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
    pub(super) fn finish(
        mut self,
        paragraphs: &mut Vec<IncomingParagraph>,
        nested: bool,
    ) -> Option<Imported> {
        if self.rows.is_empty() {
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
        let layout_needed = nested || !self.children.is_empty();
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
                .map(|(&column, &(span, _))| (column, Placement::empty(span, Some("continue"))))
                .collect();
            let mut next = 0;
            for cell in imported.cells {
                while let Some(cell) = placements.get(&next) {
                    next += cell.span;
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
                if let Some(color) = &cell.color {
                    shading.push((row, next, color.clone()));
                }
                placements.insert(
                    next,
                    Placement {
                        span: cell.columns,
                        paragraphs: Some(cell.paragraphs),
                        vertical_merge: (rows > 1).then_some("restart"),
                        color: cell.color,
                    },
                );
                next = end;
            }
            if let Some((&last, cell)) = placements.last_key_value() {
                columns = columns.max(last + cell.span);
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
        let mut layout = layout_needed.then(Vec::new);
        let mut headers_iter = headers.iter().peekable();
        for (row_index, row) in grid.into_iter().enumerate() {
            let mut model_row = layout_needed.then(|| TableRow {
                is_header: headers_iter
                    .peek()
                    .is_some_and(|header| header.row == row_index),
                ..TableRow::default()
            });
            if model_row.as_ref().is_some_and(|row| row.is_header) {
                headers_iter.next();
            }
            let mut append = |cell: Placement| {
                spans.push(cell.span);
                if let Some(row) = &mut model_row {
                    row.cells.push(layout_cell(&cell, &mut self.children));
                }
                if let Some(range) = cell.paragraphs {
                    counts.push(range.len());
                    paragraphs.extend(range.map(|index| {
                        incoming[index - self.first]
                            .take()
                            .expect("validated cell paragraph")
                    }));
                } else {
                    counts.push(1);
                    paragraphs.push(IncomingParagraph::default());
                }
            };
            let mut column = 0;
            for (at, cell) in row {
                while column < at {
                    append(Placement::empty(1, None));
                    column += 1;
                }
                column += cell.span;
                append(cell);
            }
            while column < columns {
                append(Placement::empty(1, None));
                column += 1;
            }
            if let (Some(layout), Some(row)) = (&mut layout, model_row) {
                layout.push(row);
            }
        }
        let layout = layout.map(|rows| Table {
            rows,
            columns: (0..columns)
                .map(|column| TableColumn {
                    width: widths.get(column).copied().flatten(),
                })
                .collect(),
            table_layout: Some(TableLayoutMode::Fixed),
            ..Table::default()
        });
        let widths = if widths.len() == columns {
            widths
                .into_iter()
                .collect::<Option<Vec<_>>>()
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let clip = ClipTable {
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
        };
        Some(Imported { clip, layout })
    }
}

fn layout_cell(cell: &Placement, children: &mut BTreeMap<usize, ChildTable>) -> TableCell {
    let mut model = TableCell {
        span: (cell.span > 1).then_some(cell.span as u32),
        vertical_merge: cell.vertical_merge.map(str::to_string),
        ..TableCell::default()
    };
    if let Some(color) = &cell.color {
        model.style.insert("background-color".into(), color.clone());
    }
    let range = cell.paragraphs.clone().unwrap_or(0..1);
    let mut paragraph = range.start;
    while paragraph < range.end {
        if cell.paragraphs.is_some()
            && children
                .get(&paragraph)
                .is_some_and(|child| child.end <= range.end)
        {
            let child = children
                .remove(&paragraph)
                .expect("a child inside the current cell");
            paragraph = child.end;
            model.blocks.push(BodyElement::from_table(child.table));
        } else {
            model.blocks.push(BodyElement::from_paragraph(Paragraph {
                runs: Vec::new(),
                properties: None,
                node_id: None,
                comment_ranges: Vec::new(),
                comment_markers: Vec::new(),
            }));
            paragraph += 1;
        }
    }
    model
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
    write_paragraph: impl Fn(usize, &ClipParagraph, &mut String),
) -> bool {
    use std::fmt::Write;

    if let Some(grid) = &table.nested_grid {
        let start = html.len();
        let mut paragraphs = paragraphs.iter().enumerate();
        if write_nested(grid.layout(), &mut paragraphs, html, &write_paragraph, true).is_some()
            && paragraphs.len() == 0
        {
            return true;
        }
        html.truncate(start);
        return false;
    }
    if table.columns == 0 || table.columns > MAX_COLUMN_SPAN || paragraphs.is_empty() {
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
            for index in range {
                write_paragraph(index, &paragraphs[index], html);
            }
            html.push_str("</td>");
        }
        html.push_str("</tr>");
    }
    html.push_str(if has_body { "</tbody>" } else { "</thead>" });
    html.push_str("</table>");
    true
}

fn write_nested(
    table: &Table,
    paragraphs: &mut std::iter::Enumerate<std::slice::Iter<'_, ClipParagraph>>,
    html: &mut String,
    write_paragraph: &impl Fn(usize, &ClipParagraph, &mut String),
    visible: bool,
) -> Option<()> {
    use std::fmt::Write;

    let mut headers = table.rows.iter().take_while(|row| row.is_header).count();
    if table.rows.get(headers).is_some_and(|row| {
        row.cells
            .iter()
            .any(|cell| cell.vertical_merge.as_deref() == Some("continue"))
    }) {
        // A rowspan may not cross an HTML row group boundary.
        headers = 0;
    }
    if visible {
        html.push_str("<table style=\"border-collapse:collapse\">");
        if table.columns.iter().any(|column| column.width.is_some()) {
            html.push_str("<colgroup>");
            for column in &table.columns {
                if let Some(width) = column
                    .width
                    .filter(|width| width.is_finite() && *width > 0.0)
                {
                    let _ = write!(html, "<col style=\"width:{width}pt\">");
                } else {
                    html.push_str("<col>");
                }
            }
            html.push_str("</colgroup>");
        }
        html.push_str(if headers > 0 { "<thead>" } else { "<tbody>" });
    }
    for (row_index, row) in table.rows.iter().enumerate() {
        let mut column = row.grid_before.unwrap_or(0) as usize;
        let after = row.grid_after.unwrap_or(0) as usize;
        if column > MAX_COLUMN_SPAN || after > MAX_COLUMN_SPAN {
            return None;
        }
        if visible {
            if row_index == headers && headers > 0 {
                html.push_str("</thead><tbody>");
            }
            html.push_str("<tr>");
            for _ in 0..column {
                html.push_str("<td></td>");
            }
        }
        for cell in &row.cells {
            let span = cell.span.unwrap_or(1).max(1) as usize;
            let show_cell = visible && cell.vertical_merge.as_deref() != Some("continue");
            if show_cell {
                let rowspan = if cell.vertical_merge.as_deref() == Some("restart") {
                    table.rows[row_index + 1..]
                        .iter()
                        .take_while(|row| {
                            cell_at(row, column).is_some_and(|next| {
                                next.vertical_merge.as_deref() == Some("continue")
                                    && next.span.unwrap_or(1).max(1) as usize == span
                            })
                        })
                        .count()
                        + 1
                } else {
                    1
                };
                html.push_str("<td");
                if span > 1 {
                    let _ = write!(html, " colspan=\"{span}\"");
                }
                if rowspan > 1 {
                    let _ = write!(html, " rowspan=\"{rowspan}\"");
                }
                if let Some(color) = cell
                    .style
                    .get("background-color")
                    .and_then(|value| css_color(value))
                {
                    let _ = write!(html, " style=\"background-color:#{color}\"");
                }
                html.push('>');
            }
            for block in &cell.blocks {
                match block {
                    BodyElement::Paragraph(_) => {
                        let (index, paragraph) = paragraphs.next()?;
                        if show_cell {
                            write_paragraph(index, paragraph, html);
                        } else if paragraph.runs.iter().any(|run| !run.text.is_empty()) {
                            // An authored continuation can contain hidden text.
                            // Keep it in the paragraph fallback.
                            return None;
                        }
                    }
                    BodyElement::Table(table) => {
                        write_nested(table, paragraphs, html, write_paragraph, show_cell)?;
                    }
                    BodyElement::Math(_) => return None,
                }
            }
            if show_cell {
                html.push_str("</td>");
            }
            column = column
                .checked_add(span)
                .filter(|end| *end <= MAX_COLUMN_SPAN)?;
        }
        if visible {
            for _ in 0..after {
                html.push_str("<td></td>");
            }
            html.push_str("</tr>");
        }
    }
    if visible {
        html.push_str(if headers > 0 && headers == table.rows.len() {
            "</thead></table>"
        } else {
            "</tbody></table>"
        });
    }
    Some(())
}

fn cell_at(row: &TableRow, column: usize) -> Option<&TableCell> {
    let mut next = row.grid_before.unwrap_or(0) as usize;
    for cell in &row.cells {
        if next == column {
            return Some(cell);
        }
        if next > column {
            return None;
        }
        next = next.checked_add(cell.span.unwrap_or(1).max(1) as usize)?;
    }
    None
}
