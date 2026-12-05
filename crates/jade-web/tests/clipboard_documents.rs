//! Copy and paste that keep the formatting, on the browser build's Word
//! document, as the native app does it too: bold, a size and a heading's
//! style come along; the paste is one undo step.

mod common;
use common::{contract, typed};
use jade_web::editing::{CharacterFormat, WordFormatting, WordSession};
use jade_web::word::clipboard::WordClipboard;

#[test]
fn a_paste_keeps_the_runs_formatting() {
    let mut document = contract();
    let paragraph = typed(&mut document, "Bold plain ");
    document.select((paragraph, 0), (paragraph, 4)).unwrap();
    document.toggle_format(CharacterFormat::Bold).unwrap();
    document.set_font_size(20.0).unwrap();
    assert!(document.format_state().bold);

    document
        .select((paragraph, 0), (paragraph, "Bold plain".len()))
        .unwrap();
    let clip = document.copy_rich().unwrap();
    assert_eq!(clip.plain_text(), "Bold plain");
    assert_eq!(document.selected_text().as_deref(), Some("Bold plain"));

    // At the paragraph's end, where plain text would be plain.
    let end = document.paragraph_text(paragraph).unwrap().len();
    document.place_caret(paragraph, end);
    let after = document.paste_rich(&clip).unwrap();
    assert_eq!(after, (paragraph, end + "Bold plain".len()));
    let text = document.paragraph_text(paragraph).unwrap();
    assert!(text.ends_with("Bold plain"), "{text}");
    let bold = document.run_style_at((paragraph, end + 1)).unwrap();
    assert_eq!(bold.bold, Some(true));
    assert_eq!(bold.font_size, Some(20.0));
    let plain = document.run_style_at((paragraph, end + 6)).unwrap();
    assert_ne!(plain.bold, Some(true));

    document.undo().unwrap();
    assert_eq!(document.paragraph_text(paragraph).unwrap().len(), end);
}

#[test]
fn a_paragraph_copied_with_its_mark_keeps_its_style() {
    let mut document = contract();
    let paragraph = typed(&mut document, "Title ");
    document.place_caret(paragraph, 0);
    document.set_paragraph_style(Some("Heading1")).unwrap();
    document.place_caret(paragraph, 1);
    let heading = document.format_state().style_id;
    assert!(heading.is_some());
    let below = document.paragraph_text(paragraph + 1).unwrap();
    // The whole heading, its mark included.
    document.select((paragraph, 0), (paragraph + 1, 0)).unwrap();
    let clip = document.copy_rich().unwrap();
    assert_eq!(clip.paragraphs.len(), 2);

    let count = document.paragraph_count();
    document.place_caret(paragraph + 1, 0);
    document.paste_rich(&clip).unwrap();
    assert_eq!(document.paragraph_count(), count + 1);
    document.place_caret(paragraph + 1, 1);
    assert_eq!(document.format_state().style_id, heading);
    // What was below goes on in its own paragraph, as it was.
    assert_eq!(document.paragraph_text(paragraph + 2).unwrap(), below);
}

/// 形式を選択して貼り付け → HTML 形式 with a copy from another application:
/// its paragraphs and formatting go in, one undo step.
#[test]
fn html_from_another_application_pastes_with_its_formatting() {
    use jade_web::word::clipboard::{PasteMode, RichClip};
    let mut document = contract();
    let paragraph = typed(&mut document, "Here: ");
    let end = "Here: ".len();
    document.place_caret(paragraph, end);
    let count = document.paragraph_count();
    let clip = RichClip::from_html(
        "<p><b>Bold</b> and <span style=\"color:#C00000\">red</span></p><p>Second</p>",
    );
    document.paste_as(&clip, PasteMode::KeepSource).unwrap();
    assert_eq!(document.paragraph_count(), count + 1);
    let text = document.paragraph_text(paragraph).unwrap();
    assert!(text.starts_with("Here: Bold and red"), "{text}");
    let bold = document.run_style_at((paragraph, end + 1)).unwrap();
    assert_eq!(bold.bold, Some(true));
    let red = document
        .run_style_at((paragraph, end + "Bold and r".len()))
        .unwrap();
    assert_eq!(
        red.color
            .as_deref()
            .map(|color| color.trim_start_matches('#').to_ascii_uppercase())
            .as_deref(),
        Some("C00000")
    );
    assert!(document
        .paragraph_text(paragraph + 1)
        .unwrap()
        .starts_with("Second"));
    // Text only drops it.
    document.undo().unwrap();
    assert_eq!(document.paragraph_count(), count);
    document.place_caret(paragraph, end);
    document.paste_as(&clip, PasteMode::TextOnly).unwrap();
    let plain = document.run_style_at((paragraph, end + 1)).unwrap();
    assert_ne!(plain.bold, Some(true));
}

#[test]
fn html_soft_breaks_paste_without_splitting_the_document_paragraph() {
    use jade_web::word::clipboard::{PasteMode, RichClip};
    let mut document = contract();
    let paragraph = typed(&mut document, "Here: ");
    let before = document.paragraph_text(paragraph).unwrap();
    let count = document.paragraph_count();
    let clip = RichClip::from_html("<p>First<br><b>Second</b><br><br>Last</p>");
    document.place_caret(paragraph, 6);
    let end = document.paste_as(&clip, PasteMode::KeepSource).unwrap();
    assert_eq!(end, (paragraph, 6 + "First\nSecond\n\nLast".len()));
    assert_eq!(document.paragraph_count(), count);
    let after = document.paragraph_text(paragraph).unwrap();
    assert!(
        after.starts_with("Here: First\nSecond\n\nLast"),
        "{after:?}"
    );
    assert_eq!(
        document
            .run_style_at((paragraph, 6 + "First\n".len()))
            .unwrap()
            .bold,
        Some(true)
    );
    document.undo().unwrap();
    assert_eq!(document.paragraph_count(), count);
    assert_eq!(document.paragraph_text(paragraph).unwrap(), before);
    document.redo().unwrap();
    assert_eq!(document.paragraph_count(), count);
    assert_eq!(document.paragraph_text(paragraph).unwrap(), after);
    document.select((paragraph, 6), end).unwrap();
    let copied = document.copy_rich().unwrap();
    let restored = RichClip::from_html(&copied.to_html());
    assert_eq!(restored.plain_text(), "First\nSecond\n\nLast");
    assert_eq!(restored.paragraphs.len(), 1);
}

#[test]
fn html_unicode_spaces_survive_paste_copy_and_history() {
    use jade_web::word::clipboard::{PasteMode, RichClip};
    let mut document = contract();
    let paragraph = typed(&mut document, "Here: ");
    let before = document.paragraph_text(paragraph).unwrap();
    let text = "10\u{202f}000\u{a0}円　　end\u{2009}";
    let clip = RichClip::from_html("<p><b>10&#x202f;000&nbsp;円</b>　　end&#x2009;</p>");
    document.place_caret(paragraph, 6);
    let end = document.paste_as(&clip, PasteMode::KeepSource).unwrap();
    assert_eq!(end, (paragraph, 6 + text.len()));
    let after = document.paragraph_text(paragraph).unwrap();
    assert!(after.starts_with(&format!("Here: {text}")), "{after:?}");
    assert_eq!(
        document.run_style_at((paragraph, 6)).unwrap().bold,
        Some(true)
    );
    document.select((paragraph, 6), end).unwrap();
    let copied = document.copy_rich().unwrap();
    assert_eq!(copied.plain_text(), text);
    assert_eq!(RichClip::from_html(&copied.to_html()).plain_text(), text);
    document.undo().unwrap();
    assert_eq!(document.paragraph_text(paragraph).unwrap(), before);
    document.redo().unwrap();
    assert_eq!(document.paragraph_text(paragraph).unwrap(), after);
}

#[test]
fn html_attribute_values_do_not_leak_into_pasted_text_or_formatting() {
    use jade_web::word::clipboard::{PasteMode, RichClip};
    let mut document = contract();
    let paragraph = typed(&mut document, "Here: ");
    let before = document.paragraph_text(paragraph).unwrap();
    let clip = RichClip::from_html(
        "<p title=\"a > b style='font-weight:bold'\">plain<span title='x > y' style='color:#123456'>色</span></p>",
    );
    document.place_caret(paragraph, 6);
    let end = document.paste_as(&clip, PasteMode::KeepSource).unwrap();
    assert_eq!(end, (paragraph, 6 + "plain色".len()));
    let after = document.paragraph_text(paragraph).unwrap();
    assert!(after.starts_with("Here: plain色"), "{after:?}");
    assert_ne!(
        document.run_style_at((paragraph, 6)).unwrap().bold,
        Some(true)
    );
    assert_eq!(
        document
            .run_style_at((paragraph, 11))
            .unwrap()
            .color
            .as_deref(),
        Some("#123456")
    );
    document.select((paragraph, 6), end).unwrap();
    assert_eq!(document.copy_rich().unwrap().plain_text(), "plain色");
    document.undo().unwrap();
    assert_eq!(document.paragraph_text(paragraph).unwrap(), before);
    document.redo().unwrap();
    assert_eq!(document.paragraph_text(paragraph).unwrap(), after);
}

/// ルビ and 囲い文字 come along with their text, as Word pastes them.
#[test]
fn a_paste_keeps_a_guide_and_an_enclosed_character() {
    use jade_docx_editor::document::RunFieldKind;
    use jade_web::editing::{EditableDocument, WordSession};
    use jade_web::word::headless::{HeadlessCommand, HeadlessRuby};
    let mut document = contract();
    let paragraph = typed(&mut document, "漢字A ");
    document
        .apply_commands(
            vec![
                HeadlessCommand::SetRuby {
                    paragraph,
                    start_offset: 0,
                    end_offset: "漢字".len(),
                    ruby: Some(HeadlessRuby {
                        text: "かんじ".into(),
                        align: Some("distributeSpace".into()),
                        size: None,
                        raise: None,
                        font: None,
                    }),
                },
                HeadlessCommand::InsertEnclosedCharacter {
                    start_paragraph: paragraph,
                    start_offset: "漢字".len(),
                    end_paragraph: paragraph,
                    end_offset: "漢字A".len(),
                    text: "A".into(),
                    enclosure: "○".into(),
                },
            ],
            false,
        )
        .unwrap();
    let count = |document: &EditableDocument| {
        let runs = &document.word_document().paragraph(paragraph).unwrap().runs;
        let guides = runs
            .iter()
            .filter(|run| {
                run.properties
                    .as_ref()
                    .and_then(|properties| properties.ruby.as_ref())
                    .is_some_and(|ruby| ruby.text == "かんじ")
            })
            .count();
        let enclosed = runs
            .iter()
            .filter(|run| {
                run.field
                    .as_ref()
                    .is_some_and(|field| matches!(field.kind, RunFieldKind::EqEnclosed { .. }))
            })
            .count();
        (guides, enclosed)
    };
    assert_eq!(count(&document), (1, 1));

    let end = document.caret_text(paragraph).unwrap().find(' ').unwrap();
    document.select((paragraph, 0), (paragraph, end)).unwrap();
    let clip = document.copy_rich().unwrap();
    document.place_caret(paragraph, end);
    document.paste_rich(&clip).unwrap();
    assert!(document
        .caret_text(paragraph)
        .unwrap()
        .starts_with("漢字A漢字A "));
    assert_eq!(count(&document), (2, 2));
    document.undo().unwrap();
    assert_eq!(count(&document), (1, 1));
}

/// A paragraph's mark carries its formatting: pasted list items stay
/// numbered at their levels with their indents, and the paste does not
/// take on the indent of the paragraph it lands in. One undo takes it back.
#[test]
fn a_paste_keeps_the_paragraphs_numbering_and_indents() {
    use jade_web::editing::{EditableDocument, WordSession};
    use jade_web::word::lists::WordLists;
    let mut document = contract();
    let first = typed(&mut document, "one");
    document.place_caret(first, 3);
    document.insert_paragraph_break().unwrap();
    document.insert_text("two").unwrap();
    document.select((first, 0), (first + 1, 3)).unwrap();
    document.apply_list_format("decimal", "%1.", None).unwrap();
    document.place_caret(first + 1, 0);
    document.step_indent(true).unwrap();
    let format = |document: &EditableDocument, index: usize| {
        let properties = document
            .word_document()
            .paragraph(index)
            .unwrap()
            .properties
            .clone()
            .unwrap_or_default();
        (
            properties
                .numbering
                .map(|numbering| (numbering.id, numbering.level)),
            properties.indent.and_then(|indent| indent.left),
        )
    };
    let copied = [format(&document, first), format(&document, first + 1)];
    assert!(copied[0].0.is_some() && copied[1].0.is_some());
    let landing = first + 2;
    assert_ne!(format(&document, landing), copied[0]);

    // Both items with their marks.
    document.select((first, 0), (landing, 0)).unwrap();
    let clip = document.copy_rich().unwrap();
    let count = document.paragraph_count();
    document.place_caret(landing, 0);
    document.paste_rich(&clip).unwrap();
    assert_eq!(document.paragraph_count(), count + 2);
    assert_eq!(
        [format(&document, landing), format(&document, landing + 1)],
        copied
    );
    document.undo().unwrap();
    assert_eq!(document.paragraph_count(), count);
    assert_ne!(format(&document, landing), copied[0]);
}

#[test]
fn clipboard_html_import_pastes_table_cells_and_column_spans() {
    use jade_web::word::clipboard::{PasteMode, RichClip};
    use jade_web::word::new::{blank_document, Blank};

    let html = concat!(
        "<html><body><table class='MsoTableGrid'>",
        "<tr><td colspan='2'><p><b>Quarter</b></p></td></tr>",
        "<tr><td width='100'><p>Q1</p></td><td style='width:110pt'><p>120</p></td></tr>",
        "<tr><td><p><br></p></td><td><p>130</p></td></tr>",
        "</table></body></html>"
    );
    let clip = RichClip::from_html(html);
    let mut target = common::open_bytes(&blank_document(Blank::Japanese));
    let original = target.export_docx().unwrap();
    target.place_caret(0, 0);
    target.paste_as(&clip, PasteMode::KeepSource).unwrap();
    let pasted = target.export_docx().unwrap();
    let reopened = common::open_bytes(&pasted);
    let table = reopened
        .word_document()
        .table_by_order(0)
        .expect("formatted HTML paste should keep the table");
    assert_eq!(table.rows.len(), 3);
    assert_eq!(table.columns.len(), 2);
    assert_eq!(table.rows[0].cells[0].span, Some(2));
    assert_eq!(table.columns[0].width, Some(75.0));
    assert_eq!(table.columns[1].width, Some(110.0));
    let contents = |row: usize, cell: usize| -> String {
        table.rows[row].cells[cell]
            .blocks
            .iter()
            .filter_map(|block| block.as_paragraph())
            .flat_map(|paragraph| &paragraph.runs)
            .map(|run| run.text.as_str())
            .collect()
    };
    assert_eq!(contents(0, 0), "Quarter");
    assert_eq!(contents(1, 0), "Q1");
    assert_eq!(contents(1, 1), "120");
    assert_eq!(contents(2, 0), "");
    assert_eq!(contents(2, 1), "130");
    target.undo().unwrap();
    assert_eq!(target.export_docx().unwrap(), original);
    target.redo().unwrap();
    assert_eq!(target.export_docx().unwrap(), pasted);
}

#[test]
fn clipboard_html_export_round_trips_table_structure() {
    use jade_office_model::word::table::{TablePart, WordTables};
    use jade_web::word::clipboard::RichClip;
    use jade_web::word::new::{blank_document, Blank};

    let mut source = common::open_bytes(&blank_document(Blank::Japanese));
    source.place_caret(0, 0);
    let cell = source.insert_table(2, 2).unwrap();
    source.place_caret(cell.0, cell.1);
    source.insert_text("before copy").unwrap();
    source.place_caret(cell.0, 0);
    source.select_table_part(TablePart::Table).unwrap();
    let copied = source.copy_rich().unwrap();
    assert_eq!(copied.tables.len(), 1);
    let html = copied.to_html();
    assert!(html.contains("<table"), "{html}");
    let restored = RichClip::from_html(&html);
    let mut target = common::open_bytes(&blank_document(Blank::Japanese));
    target.place_caret(0, 0);
    target.paste_rich(&restored).unwrap();
    assert_eq!(target.word_document().table_dimensions(0), Some((2, 2)));
}

#[test]
fn clipboard_html_round_trips_vertical_merges_and_cell_paragraphs() {
    use jade_web::word::clipboard::RichClip;
    use jade_web::word::new::{blank_document, Blank};

    let html = concat!(
        "<table><colgroup><col style='width:80pt'><col style='width:90pt'></colgroup>",
        "<tr><td rowspan='2' style='background-color:#08c'><p>Name</p><p>Detail</p></td>",
        "<td><p>First</p></td></tr><tr><td>Second</td></tr></table>"
    );
    let imported = RichClip::from_html(html);
    let exported = imported.to_html();
    assert!(exported.contains("rowspan=\"2\""));
    assert_eq!(exported.matches("<td").count(), 3);
    let round_tripped = RichClip::from_html(&exported);

    let mut target = common::open_bytes(&blank_document(Blank::Japanese));
    target.place_caret(0, 0);
    target.paste_rich(&round_tripped).unwrap();
    let reopened = common::open_bytes(&target.export_docx().unwrap());
    let table = reopened.word_document().table_by_order(0).unwrap();
    assert_eq!(table.rows.len(), 2);
    assert_eq!(table.columns[0].width, Some(80.0));
    assert_eq!(table.columns[1].width, Some(90.0));
    let origin = &table.rows[0].cells[0];
    assert_eq!(origin.vertical_merge.as_deref(), Some("restart"));
    assert_eq!(
        origin.style.get("background-color").map(String::as_str),
        Some("#0088CC")
    );
    let paragraphs: Vec<String> = origin
        .blocks
        .iter()
        .filter_map(|block| block.as_paragraph())
        .map(|paragraph| paragraph.runs.iter().map(|run| run.text.as_str()).collect())
        .collect();
    assert_eq!(paragraphs, ["Name", "Detail"]);
    assert_eq!(
        table.rows[1].cells[0].vertical_merge.as_deref(),
        Some("continue")
    );
    assert_eq!(
        table.rows[1].cells[1].blocks[0]
            .as_paragraph()
            .unwrap()
            .runs[0]
            .text,
        "Second"
    );
}

#[test]
fn clipboard_html_accepts_implicit_cell_and_row_ends() {
    use jade_web::word::clipboard::RichClip;

    let clip = RichClip::from_html("<table><tr><th>Header<td>Body<tr><td>Plain<td>Last</table>");
    assert_eq!(clip.tables.len(), 1);
    assert_eq!(clip.tables[0].columns, 2);
    assert_eq!(clip.tables[0].cells, 4);
    assert_eq!(clip.plain_text(), "Header\nBody\nPlain\nLast");
    assert_eq!(clip.paragraphs[0].runs[0].style.bold, Some(true));
    assert_ne!(clip.paragraphs[1].runs[0].style.bold, Some(true));
    assert_ne!(clip.paragraphs[2].runs[0].style.bold, Some(true));
}

#[test]
fn clipboard_html_round_trips_a_table_nested_between_cell_paragraphs() {
    use jade_web::word::clipboard::RichClip;
    use jade_web::word::new::{blank_document, Blank};

    let html = concat!(
        "<p>Before</p><table><tr><td><p>First</p>",
        "<table><thead><tr><td style='background-color:#def;width:48pt'><p>Inner</p></td>",
        "<td><p>Right</p></td></tr></thead></table>",
        "<p>Last</p></td></tr></table><p>After</p>"
    );
    let clip = RichClip::from_html(html);
    let exported = clip.to_html();
    assert_eq!(exported.matches("<table").count(), 2, "{exported}");
    assert!(exported.contains("<thead>"), "{exported}");
    let reparsed = RichClip::from_html(&exported);

    let mut target = common::open_bytes(&blank_document(Blank::Japanese));
    target.place_caret(0, 0);
    target.paste_rich(&reparsed).unwrap();
    let reopened = common::open_bytes(&target.export_docx().unwrap());
    assert_eq!(reopened.word_document().table_dimensions(0), Some((1, 1)));
    assert_eq!(reopened.word_document().table_dimensions(1), Some((1, 2)));
    let outer = reopened.word_document().table_by_order(0).unwrap();
    let blocks = &outer.rows[0].cells[0].blocks;
    assert_eq!(blocks.len(), 3);
    assert_eq!(blocks[0].as_paragraph().unwrap().runs[0].text, "First");
    let inner = reopened.word_document().table_by_order(1).unwrap();
    assert!(inner.rows[0].is_header);
    assert_eq!(inner.columns[0].width, Some(48.0));
    assert_eq!(
        inner.rows[0].cells[0].blocks[0]
            .as_paragraph()
            .unwrap()
            .runs[0]
            .text,
        "Inner"
    );
    assert_eq!(
        inner.rows[0].cells[0]
            .style
            .get("background-color")
            .map(String::as_str),
        Some("#DDEEFF")
    );
    assert_eq!(blocks[2].as_paragraph().unwrap().runs[0].text, "Last");
    assert_eq!(reopened.paragraph_text(0).as_deref(), Some("Before"));
    assert_eq!(
        reopened
            .paragraph_text(reopened.paragraph_count() - 1)
            .as_deref(),
        Some("After")
    );
}

#[test]
fn clipboard_html_adds_the_word_cell_paragraph_after_a_trailing_nested_table() {
    use jade_web::word::clipboard::RichClip;
    use jade_web::word::new::{blank_document, Blank};

    let html = concat!(
        "<table><tr><td><table>",
        "<tr><td rowspan='2' colspan='2'>Merged</td><td>A</td></tr>",
        "<tr><td>B</td></tr>",
        "</table></td></tr></table>"
    );
    let exported = RichClip::from_html(html).to_html();
    assert!(
        exported.contains("colspan=\"2\" rowspan=\"2\""),
        "{exported}"
    );
    let reparsed = RichClip::from_html(&exported);
    let mut target = common::open_bytes(&blank_document(Blank::Japanese));
    target.place_caret(0, 0);
    target.paste_rich(&reparsed).unwrap();
    let reopened = common::open_bytes(&target.export_docx().unwrap());
    let outer = reopened.word_document().table_by_order(0).unwrap();
    let inner = reopened.word_document().table_by_order(1).unwrap();
    let blocks = &outer.rows[0].cells[0].blocks;
    assert_eq!(blocks.len(), 2);
    assert!(blocks[1].as_paragraph().unwrap().runs.is_empty());
    assert_eq!(inner.rows[0].cells[0].span, Some(2));
    assert_eq!(
        inner.rows[1].cells[0].vertical_merge.as_deref(),
        Some("continue")
    );
    assert_eq!(
        inner.rows[1].cells[1].blocks[0]
            .as_paragraph()
            .unwrap()
            .runs[0]
            .text,
        "B"
    );
}

#[test]
fn clipboard_html_import_keeps_a_link_after_table_cell_padding() {
    use jade_web::editing::WordLinks;
    use jade_web::word::clipboard::RichClip;
    use jade_web::word::new::{blank_document, Blank};

    let html = concat!(
        "<table><tr><td rowspan='2'>Left</td><td>Top</td></tr>",
        "<tr><td><p>前 <a href='https://example.org/?a=1&amp;b=2' title='詳細'>",
        "<strong>日本</strong> 語</a> 後</p></td></tr></table>"
    );
    let clip = RichClip::from_html(html);
    let reparsed = RichClip::from_html(&clip.to_html());
    assert_eq!(reparsed.links, clip.links);
    let mut target = common::open_bytes(&blank_document(Blank::Japanese));
    target.place_caret(0, 0);
    target.paste_rich(&reparsed).unwrap();
    let reopened = common::open_bytes(&target.export_docx().unwrap());
    let paragraph = (0..reopened.paragraph_count())
        .find(|&index| reopened.paragraph_text(index).as_deref() == Some("前 日本 語 後"))
        .unwrap();
    let link = reopened
        .hyperlink_at((paragraph, "前 ".len()))
        .expect("linked text survives grid normalization and DOCX reopen");
    assert_eq!((link.start, link.end), ("前 ".len(), "前 日本 語".len()));
    assert_eq!(link.address, "https://example.org/?a=1&b=2");
    assert_eq!(link.tooltip.as_deref(), Some("詳細"));
}

#[test]
fn clipboard_html_export_links_can_cross_run_boundaries() {
    use jade_web::word::clipboard::{ClipLink, RichClip};

    let mut clip = RichClip::from_html("<p>前 <b>日本</b> 語 後</p>");
    clip.links.push(ClipLink {
        paragraph: 0,
        offset: "前 ".len(),
        len: "日本 語".len(),
        address: "https://example.org/?a=1&b=2".into(),
        tooltip: Some("詳細".into()),
    });
    let exported = clip.to_html();
    assert!(exported.contains("href=\"https://example.org/?a=1&amp;b=2\""));
    assert_eq!(exported.matches("<a ").count(), 1);
    let reopened = RichClip::from_html(&exported);
    assert_eq!(reopened.links, clip.links);
    assert_eq!(reopened.plain_text(), clip.plain_text());
}

#[test]
fn clipboard_html_round_trips_an_inline_picture_in_a_merged_row() {
    use jade_web::word::clipboard::{PasteMode, RichClip};
    use jade_web::word::new::{blank_document, Blank};

    let source = concat!(
        "<table><tr><td rowspan='2'>左</td><td>上</td></tr>",
        "<tr><td><p>前 <img width='14' style='width:9pt' alt='説明 &amp; 詳細' title='印'",
        " src='data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII='> 後",
        "<img src='https://example.org/external.png'>",
        "</p></td></tr></table>"
    );
    let clip = RichClip::from_html(source);
    assert_eq!(clip.pictures.len(), 1);
    let picture = &clip.pictures[0];
    assert_eq!((picture.width, picture.height), (12.0, 12.0));
    assert_eq!(picture.offset, "前 ".len());
    assert_eq!(picture.description.as_deref(), Some("説明 & 詳細"));

    let exported = clip.to_html();
    assert!(exported.contains("<img src=\"data:image/png;base64,"));
    let reparsed = RichClip::from_html(&exported);
    assert_eq!(reparsed.pictures, clip.pictures);
    let mut target = common::open_bytes(&blank_document(Blank::Japanese));
    target.place_caret(0, 0);
    target.paste_rich(&reparsed).unwrap();
    let saved = target.export_docx().unwrap();
    let reopened = common::open_bytes(&saved);
    let word = reopened.word_document();
    let paragraph = (0..reopened.paragraph_count())
        .find(|&index| word.rendered_paragraph_text(index) == "前 \u{fffc} 後")
        .expect("the picture stays between the surrounding text");
    let image = word
        .paragraph(paragraph)
        .unwrap()
        .runs
        .iter()
        .find_map(|run| run.image.as_ref())
        .unwrap();
    assert_eq!(image.title.as_deref(), Some("印"));
    assert_eq!(image.description.as_deref(), Some("説明 & 詳細"));
    assert_eq!(image.width_px, Some(12.0));
    assert_eq!(word.table_dimensions(0), Some((2, 2)));
    let package = jade_opc::OpcPackage::open(&saved).unwrap();
    let media = package
        .part_names()
        .iter()
        .find(|name| name.starts_with("word/media/"))
        .unwrap();
    assert_eq!(package.part(media).unwrap(), picture.bytes);

    let mut text_only = common::open_bytes(&blank_document(Blank::Japanese));
    text_only.place_caret(0, 0);
    text_only.paste_as(&reparsed, PasteMode::TextOnly).unwrap();
    let word = text_only.word_document();
    assert!(word.table_by_order(0).is_none());
    let pasted: Vec<_> = (0..text_only.paragraph_count())
        .map(|index| word.rendered_paragraph_text(index))
        .collect();
    assert!(pasted.iter().any(|text| text == "前  後"), "{pasted:?}");
    assert!(pasted.iter().all(|text| !text.contains('\u{fffc}')));
}

#[test]
fn clipboard_html_exports_a_picture_only_word_selection() {
    use jade_web::word::clipboard::{PasteMode, RichClip};
    use jade_web::word::new::{blank_document, Blank};
    use jade_web::word::picture::WordPicture;

    let mut source = common::open_bytes(&blank_document(Blank::Japanese));
    source.place_caret(0, 0);
    let mut picture = Vec::new();
    image::RgbaImage::from_pixel(2, 1, image::Rgba([0, 28, 144, 255]))
        .write_to(
            &mut std::io::Cursor::new(&mut picture),
            image::ImageFormat::Png,
        )
        .unwrap();
    source.insert_picture(picture.clone()).unwrap();
    let mut second = Vec::new();
    image::RgbImage::from_pixel(1, 2, image::Rgb([144, 28, 0]))
        .write_to(
            &mut std::io::Cursor::new(&mut second),
            image::ImageFormat::Jpeg,
        )
        .unwrap();
    source.place_caret(0, '\u{fffc}'.len_utf8());
    source.insert_picture(second.clone()).unwrap();
    source
        .select((0, 0), (0, 2 * '\u{fffc}'.len_utf8()))
        .unwrap();
    let source_formats = source
        .word_document()
        .paragraph(0)
        .unwrap()
        .runs
        .iter()
        .filter_map(|run| run.image.as_ref()?.data_uri.as_deref())
        .map(|uri| {
            uri.strip_prefix("data:")
                .unwrap()
                .split(';')
                .next()
                .unwrap()
        })
        .collect::<Vec<_>>();
    let exported = source.copy_rich().unwrap().to_html();
    let clip = RichClip::from_html(&exported);
    assert_eq!(clip.paragraphs.len(), 1);
    assert_eq!(clip.pictures.len(), 2, "{exported}");
    assert_eq!(
        clip.pictures
            .iter()
            .map(|picture| picture.mime.as_str())
            .collect::<Vec<_>>(),
        source_formats
    );
    let before = source.export_docx().unwrap();
    source.paste_as(&clip, PasteMode::TextOnly).unwrap();
    assert!(source.export_docx().unwrap() == before);
    for restored in clip.pictures {
        let (bytes, size) = match restored.mime.as_str() {
            "image/png" => (&picture, (2.0, 1.0)),
            "image/jpeg" => (&second, (1.0, 2.0)),
            mime => panic!("unexpected picture type {mime}"),
        };
        assert_eq!(&restored.bytes, bytes);
        assert_eq!((restored.width, restored.height), size);
    }
}
