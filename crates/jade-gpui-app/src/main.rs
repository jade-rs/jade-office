//! jade office: Word, Excel and PowerPoint files in one native app, no
//! browser anywhere.
//!
//! Usage: `jade-gpui-app [file.docx|file.xlsx|file.pptx ...]`
//!
//! Each file opens in the window its format wants (see `shell`); with no
//! arguments the app shows its start window. The rest of this file is the
//! document (DOCX) window.
//!
//! The pages come from `jade-docx-editor`'s own renderer via `jade-docx-native-render`,
//! so what is on screen is the same layout the browser produces. gpui's only
//! job here is to own the window and put the pixels on it.
//!
//! ## Why the pages are rasterised up front
//!
//! Rendering happens once, before the window opens, and gpui then scrolls
//! finished images. That is deliberate for a first app: it separates "can the
//! renderer drive a native window at all" from "can it repaint at interactive
//! rates", and only the first question is being answered here. Live repaint —
//! and with it editing and IME — needs the renderer driven from gpui's own
//! paint cycle, which is the next step, not this one.

mod autorecover;
mod deck;
mod deck_show_anim;
mod editor;
mod fit;
mod i18n;
mod keyboard_access;
mod layer;
mod native_print;
mod ribbon;
mod screen_reader;
mod shell;
mod tooltip;
mod word_accessibility;
mod word_alignment_tab;
mod word_characters;
mod word_compare;
mod word_compat;
mod word_controls;
mod word_design;
mod word_dialog;
mod word_dialogs;
mod word_draw;
mod word_equation;
mod word_fields;
mod word_files;
mod word_fit_text;
mod word_fonts;
mod word_form;
mod word_frame;
mod word_hyphenation;
mod word_immersive;
mod word_inspect;
mod word_lists;
mod word_mailings;
mod word_manuscript;
mod word_master;
mod word_objects;
mod word_objects_diagrams;
mod word_objects_panels;
mod word_objects_ribbon;
mod word_ole;
mod word_page;
mod word_page_setup;
mod word_paragraph;
mod word_print;
mod word_proofing;
mod word_protection;
mod word_read_aloud;
mod word_references;
mod word_reveal;
mod word_review;
mod word_review_tools;
mod word_revisions;
mod word_ruler;
mod word_save_options;
#[cfg(test)]
mod word_shortcut_tests;
mod word_signatures;
mod word_spin;
mod word_story;
mod word_styles;
mod word_table;
mod word_templates;
mod word_text_from_file;
mod word_thesaurus;
mod word_tools;
mod word_versions;
mod word_views;
mod word_watermark;
mod workbook;
mod workspace;
mod workspace_files;

use editor::Editor;
use i18n::text as t;
use tooltip::Tooltip;

/// "yes"/"no" in the live language, for the details panel.
fn yes_no(value: bool) -> &'static str {
    t(if value { "doc.info.yes" } else { "doc.info.no" })
}

use gpui::{
    actions, canvas, div, img, point, prelude::*, px, size, AnyElement, App, Application, Bounds,
    ClipboardItem, Context, ElementInputHandler, EntityInputHandler, FocusHandle, Focusable,
    KeyBinding, KeyDownEvent, Menu, MenuItem, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, RenderImage, ScrollHandle, SharedString, UTF16Selection, Window,
};
use jade_docx_native_render::{CaretAffinity, CaretRect, FontFace, NativeDocument, ObjectHit};
use jade_office_model::word::clipboard::{RichClip, WordClipboard};
use jade_office_model::word::page::WordPage;
use jade_office_model::word::picture::{ObjectTarget, PlacedObject, WordPicture, Wrap};
use jade_office_model::word::review::WordReview;
use jade_office_model::word::{
    CharacterFormat, FindOptions, FormatState, Found, TableCommand, WordFind, WordFormatting,
};
use jade_office_model::word::{NoteKind, WordReferences};
use ribbon::{Action, RunEffect};
use std::cell::RefCell;
use std::ops::Range;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

// Every command the menu offers, and every shortcut that is not plain typing.
//
// These are actions rather than arms of the key handler because a menu item and
// a shortcut have to be the same thing: gpui reads the shortcut to display from
// the keymap, so a menu built on anything else would show the wrong key, or
// none. Keys that only make sense while typing — arrows, backspace, the find
// bar's own keys — stay in the key handler, where there is nothing to show.
actions!(
    jade,
    [
        Quit,
        UserInformation,
        FocusRibbon,
        NewDocument,
        NewFromTemplate,
        Open,
        CloseWindow,
        StartSlideshow,
        ToggleInspector,
        ToggleExplorer,
        ToggleTheme,
        ThemeSystem,
        ThemeLight,
        ThemeDark,
        ToggleDarkPages,
        OpenFolder,
        Save,
        SaveAs,
        Print,
        ExportPdf,
        Undo,
        Redo,
        Cut,
        Copy,
        Paste,
        SelectAll,
        SelectParagraph,
        ToggleFormattingMarks,
        GrowFont,
        ShrinkFont,
        SmallCaps,
        AllCaps,
        DoubleUnderline,
        WordUnderline,
        HiddenText,
        SingleSpacing,
        OneAndHalfSpacing,
        DoubleSpacing,
        HangingIndent,
        ReduceHangingIndent,
        ClearCharacterFormatting,
        ApplyNormalStyle,
        ApplyHeading1,
        ApplyHeading2,
        ApplyHeading3,
        CycleCase,
        Strikethrough,
        AlignDistribute,
        NextPage,
        PreviousPage,
        FindAndReplace,
        FindSelection,
        FindNext,
        Replace,
        ReplaceAll,
        Bold,
        Italic,
        Underline,
        AlignLeft,
        AlignCenter,
        AlignRight,
        AlignJustify,
        Bullets,
        Subscript,
        Superscript,
        InsertPageBreak,
        InsertColumnBreak,
        FontSizeDialog,
        IndentMore,
        IndentLess,
        InsertTableRow,
        DeleteTableRow,
        AddComment,
        ToggleChangeTracking,
        SpellingAndGrammar,
        InsertHyperlink,
        InsertFootnote,
        InsertEndnote,
        ParagraphFormat,
        CopyFormat,
        PasteFormat,
        ZoomIn,
        ZoomOut,
        ZoomActual,
        ZoomFit,
        FontDialog,
        TypographyDialog,
        PasteSpecial,
        PasteMatchFormatting,
        InsertSymbol,
        InsertDateTime,
        InsertField,
        EditField,
        UpdateFields,
        ToggleFieldCodes,
        ToggleFieldCode,
        LockFields,
        UnlockFields,
        UnlinkFields,
        DocumentProperties,
    ]
);

/// The shortcuts, in one place, so the menu and the keyboard cannot disagree.
///
/// The context is the document view's, so a shortcut does nothing while the
/// window has no document focused rather than firing into an empty app.
fn key_bindings() -> Vec<KeyBinding> {
    const CONTEXT: Option<&str> = Some("Document");
    let mut bindings = vec![
        KeyBinding::new("cmd-q", Quit, None),
        // 環境設定 → 保存. ⌘, itself is Word のオプション (`word_views`), as
        // Word for Mac's 環境設定 is.
        KeyBinding::new("cmd-alt-,", word_files::SavePreferences, CONTEXT),
        // ユーザー情報: ⌘, is Word のオプション, which Word for Mac's 環境設定
        // is; this goes straight to its user page.
        KeyBinding::new("cmd-ctrl-,", UserInformation, CONTEXT),
        // F6: to the ribbon and back, as Word moves between its areas.
        KeyBinding::new("f6", FocusRibbon, CONTEXT),
        // Opening and closing belong to the app, not to one kind of window:
        // they work from the start window and from every view.
        KeyBinding::new("cmd-n", NewDocument, None),
        // Word for Mac's 新規テンプレートから.
        // ⇧⌘P is the font size in a Word document (Word for Mac).
        KeyBinding::new("cmd-alt-n", NewFromTemplate, None),
        KeyBinding::new("cmd-o", Open, None),
        KeyBinding::new("cmd-w", CloseWindow, None),
        KeyBinding::new("cmd-shift-o", OpenFolder, None),
        KeyBinding::new("cmd-alt-e", ToggleExplorer, None),
        KeyBinding::new("cmd-alt-i", ToggleInspector, None),
        KeyBinding::new("cmd-alt-t", ToggleTheme, None),
        KeyBinding::new("cmd-ctrl-alt-s", ThemeSystem, None),
        KeyBinding::new("cmd-ctrl-alt-l", ThemeLight, None),
        KeyBinding::new("cmd-ctrl-alt-d", ThemeDark, None),
        KeyBinding::new("cmd-ctrl-alt-p", ToggleDarkPages, None),
        // Saving, history and the clipboard mean something in more than one
        // kind of tab; each view that has them answers with its own handler.
        KeyBinding::new("cmd-s", Save, None),
        KeyBinding::new("cmd-shift-s", SaveAs, None),
        // コピーを保存 and テンプレートとして保存.
        KeyBinding::new("ctrl-cmd-s", word_files::SaveCopy, CONTEXT),
        // バージョン履歴 has no key in Word; one so the menu item has one.
        KeyBinding::new("cmd-ctrl-alt-h", word_versions::VersionHistory, CONTEXT),
        // 挿入 › オブジェクト…: Word for Mac has no key for it.
        KeyBinding::new("cmd-ctrl-alt-o", word_ole::InsertObject, CONTEXT),
        KeyBinding::new("ctrl-cmd-t", word_files::SaveAsTemplate, CONTEXT),
        // 互換性チェック and 変換 (互換モードの文書を現在の形式に).
        KeyBinding::new("ctrl-cmd-k", word_compat::CheckCompatibility, CONTEXT),
        KeyBinding::new("ctrl-cmd-u", word_compat::ConvertDocument, CONTEXT),
        // テンプレートとアドイン.
        KeyBinding::new("ctrl-cmd-a", word_templates::TemplatesAndAddIns, CONTEXT),
        // ファイル サイズの圧縮.
        KeyBinding::new("ctrl-cmd-z", word_save_options::CompressPictures, CONTEXT),
        // Unscoped so each view that can print answers it with its own
        // handler; a view without one leaves it alone.
        KeyBinding::new("cmd-p", Print, None),
        KeyBinding::new("cmd-alt-p", ExportPdf, CONTEXT),
        KeyBinding::new("f5", StartSlideshow, Some("Deck")),
        KeyBinding::new("cmd-z", Undo, None),
        KeyBinding::new("cmd-shift-z", Redo, None),
        KeyBinding::new("cmd-x", Cut, None),
        KeyBinding::new("cmd-c", Copy, None),
        KeyBinding::new("cmd-v", Paste, None),
        KeyBinding::new("cmd-a", SelectAll, None),
        KeyBinding::new("cmd-alt-a", SelectParagraph, CONTEXT),
        // Word for Mac's 編集記号の表示/非表示.
        KeyBinding::new("cmd-8", ToggleFormattingMarks, CONTEXT),
        // Page Down / Page Up rather than ⌘↓ / ⌘↑: those two mean "end of
        // document" and "start of document" on macOS, and taking them for
        // paging would be taking them from where the caret goes.
        KeyBinding::new("pagedown", NextPage, CONTEXT),
        KeyBinding::new("pageup", PreviousPage, CONTEXT),
        KeyBinding::new("cmd-f", FindAndReplace, CONTEXT),
        // ⌘E is Word for Mac's 中央揃え; Find Selection moves aside.
        KeyBinding::new("ctrl-cmd-e", FindSelection, CONTEXT),
        KeyBinding::new("cmd-g", FindNext, CONTEXT),
        // Word for Mac's ⌃H: ⌥⌘F is 脚注の挿入 there.
        KeyBinding::new("ctrl-h", Replace, CONTEXT),
        KeyBinding::new("cmd-alt-shift-f", ReplaceAll, CONTEXT),
        KeyBinding::new("cmd-b", Bold, CONTEXT),
        KeyBinding::new("cmd-i", Italic, CONTEXT),
        KeyBinding::new("cmd-u", Underline, CONTEXT),
        // Word for Mac's paragraph keys: ⌘L / ⌘E / ⌘R / ⌘J align, ⇧⌘L
        // bullets (箇条書き), ⇧⌘E track changes, ⌘= / ⇧⌘= sub- and
        // superscript, ⇧⌘↩ column break, ⇧⌘P font size.
        KeyBinding::new("cmd-l", AlignLeft, CONTEXT),
        KeyBinding::new("cmd-e", AlignCenter, CONTEXT),
        KeyBinding::new("cmd-r", AlignRight, CONTEXT),
        KeyBinding::new("cmd-j", AlignJustify, CONTEXT),
        KeyBinding::new("cmd-shift-l", Bullets, CONTEXT),
        KeyBinding::new("cmd-shift-e", ToggleChangeTracking, CONTEXT),
        KeyBinding::new("cmd-=", Subscript, CONTEXT),
        KeyBinding::new("cmd-shift-=", Superscript, CONTEXT),
        KeyBinding::new("cmd-+", Superscript, CONTEXT),
        KeyBinding::new("cmd-shift-enter", InsertColumnBreak, CONTEXT),
        // ⌘↩ (改ページ) is bound so the 挿入 menu shows it; the key handler
        // does the same for a view without the bindings.
        KeyBinding::new("cmd-enter", InsertPageBreak, CONTEXT),
        KeyBinding::new("cmd-shift-p", FontSizeDialog, CONTEXT),
        KeyBinding::new("cmd-]", IndentMore, CONTEXT),
        KeyBinding::new("cmd-[", IndentLess, CONTEXT),
        KeyBinding::new("cmd-alt-enter", InsertTableRow, CONTEXT),
        KeyBinding::new("cmd-shift-backspace", DeleteTableRow, CONTEXT),
        KeyBinding::new("cmd-m", AddComment, CONTEXT),
        // Word for Mac's own keys (Word Help › Keyboard shortcuts).
        KeyBinding::new("cmd-y", Redo, None),
        KeyBinding::new("cmd->", GrowFont, CONTEXT),
        KeyBinding::new("cmd-<", ShrinkFont, CONTEXT),
        KeyBinding::new("cmd-shift-k", SmallCaps, CONTEXT),
        KeyBinding::new("cmd-shift-a", AllCaps, CONTEXT),
        KeyBinding::new("cmd-shift-d", DoubleUnderline, CONTEXT),
        KeyBinding::new("cmd-shift-w", WordUnderline, CONTEXT),
        KeyBinding::new("cmd-shift-h", HiddenText, CONTEXT),
        KeyBinding::new("cmd-1", SingleSpacing, CONTEXT),
        KeyBinding::new("cmd-5", OneAndHalfSpacing, CONTEXT),
        KeyBinding::new("cmd-2", DoubleSpacing, CONTEXT),
        KeyBinding::new("cmd-t", HangingIndent, CONTEXT),
        KeyBinding::new("cmd-shift-t", ReduceHangingIndent, CONTEXT),
        KeyBinding::new("ctrl-space", ClearCharacterFormatting, CONTEXT),
        KeyBinding::new("cmd-shift-n", ApplyNormalStyle, CONTEXT),
        KeyBinding::new("cmd-alt-1", ApplyHeading1, CONTEXT),
        KeyBinding::new("cmd-alt-2", ApplyHeading2, CONTEXT),
        KeyBinding::new("cmd-alt-3", ApplyHeading3, CONTEXT),
        KeyBinding::new("shift-f3", CycleCase, CONTEXT),
        KeyBinding::new("cmd-shift-x", Strikethrough, CONTEXT),
        KeyBinding::new("cmd-shift-j", AlignDistribute, CONTEXT),
        // Word for Mac's スペル チェックと文章校正.
        KeyBinding::new("alt-cmd-l", SpellingAndGrammar, CONTEXT),
        // Word for Mac's 挿入 menu.
        KeyBinding::new("cmd-k", InsertHyperlink, CONTEXT),
        KeyBinding::new("cmd-alt-f", InsertFootnote, CONTEXT),
        KeyBinding::new("cmd-alt-d", InsertEndnote, CONTEXT),
        // Word for Mac's 書式 → 段落.
        KeyBinding::new("cmd-alt-m", ParagraphFormat, CONTEXT),
        // Word for Mac's 書式のコピー / 書式の貼り付け.
        KeyBinding::new("cmd-shift-c", CopyFormat, CONTEXT),
        KeyBinding::new("cmd-shift-v", PasteFormat, CONTEXT),
        // Word for Mac's フォント… (書式 menu).
        KeyBinding::new("cmd-d", FontDialog, CONTEXT),
        // 体裁 (the 段落 dialog's Japanese typography).
        KeyBinding::new("cmd-alt-shift-k", TypographyDialog, CONTEXT),
        // Word for Mac's 形式を選択して貼り付け and 貼り付けて書式を合わせる.
        KeyBinding::new("ctrl-cmd-v", PasteSpecial, CONTEXT),
        KeyBinding::new("alt-shift-cmd-v", PasteMatchFormatting, CONTEXT),
        // 挿入's 記号と特殊文字 and 日付と時刻 (Word for Mac's ⌃⇧D).
        KeyBinding::new("cmd-alt-shift-s", InsertSymbol, CONTEXT),
        KeyBinding::new("ctrl-shift-d", InsertDateTime, CONTEXT),
        // Zoom belongs to the workspace, which steps whichever editor is in
        // front, so these work in every kind of tab.
        // ⌘= is Word's subscript, so zoom is on ⌥⌘= / ⌥⌘-.
        KeyBinding::new("cmd-alt-=", ZoomIn, None),
        KeyBinding::new("cmd-alt--", ZoomOut, None),
        KeyBinding::new("cmd-0", ZoomActual, None),
        KeyBinding::new("cmd-9", ZoomFit, None),
        // Word's field keys: ⌘F9 a new field, F9 update, ⌥F9 every code,
        // ⇧F9 the selected ones', ⌘F11/⌘⇧F11 lock and unlock, ⌘⇧F9 unlink.
        KeyBinding::new("cmd-f9", InsertField, CONTEXT),
        KeyBinding::new("ctrl-f9", EditField, CONTEXT),
        KeyBinding::new("f9", UpdateFields, CONTEXT),
        KeyBinding::new("alt-f9", ToggleFieldCodes, CONTEXT),
        KeyBinding::new("shift-f9", ToggleFieldCode, CONTEXT),
        KeyBinding::new("cmd-f11", LockFields, CONTEXT),
        KeyBinding::new("cmd-shift-f11", UnlockFields, CONTEXT),
        KeyBinding::new("cmd-shift-f9", UnlinkFields, CONTEXT),
        // プロパティ: Word has no key for it, and ⌥⇧⌘I is 引用文の登録
        // (`word_references`).
        KeyBinding::new("cmd-alt-shift-p", DocumentProperties, CONTEXT),
    ];
    // 参考資料's and ジャンプ's keys (`word_references`).
    bindings.extend(word_references::key_bindings());
    // 表示, ツール and the input aids' keys (`word_views`).
    bindings.extend(word_views::key_bindings());
    bindings
}

/// The menu bar.
///
/// Everything the shell can do is here. It was all keyboard-only, which meant a
/// feature nobody had been told about did not exist.
/// A menu label with a check in front when `mode` is the one in use: gpui's
/// menus have no checked state of their own, so the menus are rebuilt when
/// the mode changes.
fn checked(mode: theme::Mode, key: &'static str) -> String {
    let mark = if theme::mode() == mode {
        "✓ "
    } else {
        "    "
    };
    format!("{mark}{}", t(key))
}

/// Switches to `mode`, remembers it for next time, and repaints.
fn apply_theme(mode: theme::Mode, cx: &mut App) {
    theme::set_mode(mode);
    theme::save(mode);
    cx.set_menus(menus());
    cx.refresh_windows();
}

fn menus() -> Vec<Menu> {
    vec![
        Menu {
            name: "jade".into(),
            items: vec![
                MenuItem::action(t("menu.app.save_preferences"), word_files::SavePreferences),
                MenuItem::action(t("menu.app.user_info"), UserInformation),
                MenuItem::separator(),
                MenuItem::action(t("menu.app.quit"), Quit),
            ],
        },
        Menu {
            name: t("menu.file").into(),
            items: vec![
                MenuItem::action(t("menu.file.new"), NewDocument),
                MenuItem::action(t("menu.file.new_from_template"), NewFromTemplate),
                MenuItem::separator(),
                MenuItem::action(t("menu.file.open"), Open),
                MenuItem::action(t("menu.file.open_folder"), OpenFolder),
                MenuItem::action(t("menu.file.close_tab"), CloseWindow),
                MenuItem::separator(),
                MenuItem::action(t("menu.file.save"), Save),
                MenuItem::action(t("menu.file.save_as"), SaveAs),
                MenuItem::action(t("menu.file.save_copy"), word_files::SaveCopy),
                MenuItem::action(t("menu.file.save_template"), word_files::SaveAsTemplate),
                MenuItem::action(t("versions.menu"), word_versions::VersionHistory),
                MenuItem::separator(),
                MenuItem::action(
                    t("menu.file.check_compatibility"),
                    word_compat::CheckCompatibility,
                ),
                MenuItem::action(t("menu.file.convert"), word_compat::ConvertDocument),
                MenuItem::action(t("menu.file.templates"), word_templates::TemplatesAndAddIns),
                MenuItem::action(t("menu.file.compress"), word_save_options::CompressPictures),
                MenuItem::separator(),
                MenuItem::action(t("menu.file.print"), Print),
                MenuItem::action(t("menu.file.export_pdf"), ExportPdf),
                MenuItem::separator(),
                MenuItem::action(t("menu.file.properties"), DocumentProperties),
            ],
        },
        Menu {
            name: t("menu.edit").into(),
            items: vec![
                MenuItem::action(t("menu.edit.undo"), Undo),
                MenuItem::action(t("menu.edit.redo"), Redo),
                MenuItem::separator(),
                MenuItem::action(t("menu.edit.cut"), Cut),
                MenuItem::action(t("menu.edit.copy"), Copy),
                MenuItem::action(t("menu.edit.paste"), Paste),
                MenuItem::action(t("menu.edit.paste_special"), PasteSpecial),
                MenuItem::action(t("menu.edit.paste_match"), PasteMatchFormatting),
                MenuItem::action(t("menu.edit.select_all"), SelectAll),
                MenuItem::action(t("menu.edit.select_paragraph"), SelectParagraph),
                MenuItem::separator(),
                MenuItem::action(t("menu.edit.find_replace"), FindAndReplace),
                MenuItem::action(t("menu.edit.find_selection"), FindSelection),
                MenuItem::action(t("menu.edit.find_next"), FindNext),
                MenuItem::action(t("menu.edit.replace"), Replace),
                MenuItem::action(t("menu.edit.replace_all"), ReplaceAll),
                MenuItem::action(t("find.menu"), word_views::AdvancedFind),
                MenuItem::action(t("goto.menu"), word_references::GoTo),
            ],
        },
        Menu {
            name: t("menu.format").into(),
            items: vec![
                MenuItem::action(t("menu.format.bold"), Bold),
                MenuItem::action(t("menu.format.italic"), Italic),
                MenuItem::action(t("menu.format.underline"), Underline),
                MenuItem::action(t("menu.format.strikethrough"), Strikethrough),
                MenuItem::action(t("menu.format.font"), FontDialog),
                MenuItem::action(t("menu.format.typography"), TypographyDialog),
                MenuItem::action(t("menu.format.change_case"), CycleCase),
                MenuItem::separator(),
                MenuItem::action(t("menu.format.align_left"), AlignLeft),
                MenuItem::action(t("menu.format.center"), AlignCenter),
                MenuItem::action(t("menu.format.align_right"), AlignRight),
                MenuItem::action(t("menu.format.justify"), AlignJustify),
                MenuItem::action(t("menu.format.bullets"), Bullets),
                MenuItem::separator(),
                MenuItem::action(t("menu.format.subscript"), Subscript),
                MenuItem::action(t("menu.format.superscript"), Superscript),
                MenuItem::separator(),
                MenuItem::action(t("menu.format.indent_more"), IndentMore),
                MenuItem::action(t("menu.format.indent_less"), IndentLess),
                MenuItem::separator(),
                MenuItem::action(t("menu.format.paragraph"), ParagraphFormat),
                MenuItem::separator(),
                MenuItem::action(t("menu.format.copy_format"), CopyFormat),
                MenuItem::action(t("menu.format.paste_format"), PasteFormat),
            ],
        },
        // One 挿入 menu, as Word for Mac has.
        Menu {
            name: t("menu.insert").into(),
            items: vec![
                MenuItem::action(t("menu.insert.page_break"), InsertPageBreak),
                MenuItem::action(t("menu.insert.column_break"), InsertColumnBreak),
                MenuItem::separator(),
                MenuItem::action(t("menu.insert.hyperlink"), InsertHyperlink),
                MenuItem::action(t("bookmark.menu"), word_references::InsertBookmark),
                MenuItem::separator(),
                MenuItem::action(t("menu.insert.footnote"), InsertFootnote),
                MenuItem::action(t("menu.insert.endnote"), InsertEndnote),
                MenuItem::action(t("index.mark.menu"), word_references::MarkIndexEntry),
                MenuItem::action(t("toa.mark.menu"), word_references::MarkCitation),
                MenuItem::separator(),
                MenuItem::action(t("menu.insert.symbol"), InsertSymbol),
                MenuItem::action(t("menu.insert.date_time"), InsertDateTime),
                MenuItem::action(t("object.menu"), word_ole::InsertObject),
                MenuItem::separator(),
                MenuItem::action(t("menu.insert.field"), InsertField),
                MenuItem::action(t("menu.insert.edit_field"), EditField),
                MenuItem::separator(),
                MenuItem::action(t("menu.insert.update_fields"), UpdateFields),
                MenuItem::action(t("menu.insert.toggle_field_codes"), ToggleFieldCodes),
                MenuItem::action(t("menu.insert.toggle_field_code"), ToggleFieldCode),
                MenuItem::action(t("menu.insert.lock_fields"), LockFields),
                MenuItem::action(t("menu.insert.unlock_fields"), UnlockFields),
                MenuItem::action(t("menu.insert.unlink_fields"), UnlinkFields),
            ],
        },
        Menu {
            name: t("menu.table").into(),
            items: vec![
                MenuItem::action(t("menu.table.insert_row"), InsertTableRow),
                MenuItem::action(t("menu.table.delete_row"), DeleteTableRow),
            ],
        },
        Menu {
            name: t("menu.review").into(),
            items: vec![
                MenuItem::action(t("menu.review.add_comment"), AddComment),
                MenuItem::action(t("menu.review.track_changes"), ToggleChangeTracking),
                MenuItem::action(t("menu.review.spelling"), SpellingAndGrammar),
            ],
        },
        Menu {
            name: t("menu.view").into(),
            items: vec![
                MenuItem::action(t("menu.view.explorer"), ToggleExplorer),
                MenuItem::action(t("menu.view.details"), ToggleInspector),
                MenuItem::action(t("nav.menu"), word_references::ToggleNavigation),
                MenuItem::submenu(Menu {
                    name: t("menu.view.appearance").into(),
                    items: vec![
                        MenuItem::action(
                            checked(theme::Mode::System, "menu.view.appearance.system"),
                            ThemeSystem,
                        ),
                        MenuItem::action(
                            checked(theme::Mode::Light, "menu.view.appearance.light"),
                            ThemeLight,
                        ),
                        MenuItem::action(
                            checked(theme::Mode::Dark, "menu.view.appearance.dark"),
                            ThemeDark,
                        ),
                        MenuItem::separator(),
                        MenuItem::action(
                            format!(
                                "{}{}",
                                if theme::dark_pages_wanted() {
                                    "✓ "
                                } else {
                                    "    "
                                },
                                t("menu.view.appearance.dark_pages")
                            ),
                            ToggleDarkPages,
                        ),
                        MenuItem::separator(),
                        MenuItem::action(t("menu.view.theme"), ToggleTheme),
                    ],
                }),
                MenuItem::separator(),
                MenuItem::action(t("menu.view.next_page"), NextPage),
                MenuItem::action(t("menu.view.previous_page"), PreviousPage),
                MenuItem::separator(),
                MenuItem::action(t("menu.view.zoom_in"), ZoomIn),
                MenuItem::action(t("menu.view.zoom_out"), ZoomOut),
                MenuItem::action(t("menu.view.zoom_actual"), ZoomActual),
                MenuItem::action(t("menu.view.zoom_fit"), ZoomFit),
            ],
        },
        word_views::tools_menu(),
        Menu {
            name: t("menu.slideshow").into(),
            items: vec![MenuItem::action(
                t("menu.slideshow.from_beginning"),
                StartSlideshow,
            )],
        },
    ]
}

/// The font the shell draws its own labels in.
///
/// gpui's default is `.SystemUIFont`, which carries no Japanese: every label
/// here would be blank. `JADE_FONT_PROBE=1` reports what a family is missing.
pub(crate) const UI_FONT_FAMILY: &str = "Hiragino Sans";

/// The page box to open with. The document's own section properties win — this
/// is only what `open` starts from before it finds out what the document wants,
/// so nothing else in the shell should use it.
/// Pages drawn before a document is shown; the rest are painted later.
const INITIAL_PAINT_PAGES: usize = 3;
const INITIAL_PAGE_WIDTH_PX: f64 = 816.0;
const INITIAL_PAGE_HEIGHT_PX: f64 = 1056.0;

/// Families a document is likely to name, aliased onto the bundled face.
///
/// Real font matching is its own problem; without this the first render is
/// blank, which would look like a renderer failure rather than a missing font.
/// Where typed text lands until there is a caret.
///
/// It has to be on the page the repaint is bounded to. Paragraph 30 is on page
/// 2 of the sample contract, and typing there while bounding layout to page 1
/// produced a full, correct-looking repaint of page 1 that never changed —
/// timings and all.
const INSERT_PARAGRAPH: usize = 6;

/// A face carrying the arrows Word uses for formatting marks.
const SYMBOL_FALLBACK: &str = "/System/Library/Fonts/Apple Symbols.ttf";

const ALIASED_FAMILIES: &[&str] = &[
    "Noto Sans JP",
    "Times New Roman",
    "Yu Mincho",
    "MS Mincho",
    "MS Gothic",
    "serif",
];

fn bundled_font(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../jade-core/fonts/Noto_Sans_JP/static")
        .join(name)
}

/// The bundled Noto Sans Thai, which Thai text falls back to.
fn thai_font() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../jade-core/fonts")
        .join(jade_office_model::THAI_FONT)
}

fn arabic_font() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../jade-core/fonts")
        .join(jade_office_model::ARABIC_FONT)
}

fn korean_font() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../fonts")
        .join(jade_office_model::KOREAN_FONT)
}

/// The Skia backend the shared editing models (`jade-office-model`) paint
/// with: the bundled faces under every alias, parsed once per process and
/// shared by every workbook and deck view.
pub(crate) fn skia_backend() -> Result<jade_office_model::skia::SkiaBackend, String> {
    thread_local! {
        static BACKEND: RefCell<Option<jade_office_model::skia::SkiaBackend>> =
            const { RefCell::new(None) };
    }
    BACKEND.with(|backend| {
        if let Some(backend) = backend.borrow().as_ref() {
            return Ok(backend.clone());
        }
        let read = |name: &str| {
            std::fs::read(bundled_font(name))
                .map(Arc::new)
                .map_err(|error| format!("{name}: {error}"))
        };
        let mut faces = jade_office_model::aliased_faces(
            read("NotoSansJP-Regular.ttf")?,
            Some(read("NotoSansJP-Bold.ttf")?),
        );
        // Thai — BAHTTEXT's words among it — falls back to Noto Sans Thai.
        let thai = thai_font();
        faces.push(jade_office_model::thai_face(Arc::new(
            std::fs::read(&thai).map_err(|error| format!("{}: {error}", thai.display()))?,
        )));
        let korean = korean_font();
        faces.push(jade_office_model::korean_face(Arc::new(
            std::fs::read(&korean).map_err(|error| format!("{}: {error}", korean.display()))?,
        )));
        let arabic = arabic_font();
        faces.push(jade_office_model::arabic_face(Arc::new(
            std::fs::read(&arabic).map_err(|error| format!("{}: {error}", arabic.display()))?,
        )));
        let mut made = jade_office_model::skia::SkiaBackend::new(&faces)?;
        if use_installed_fonts() {
            made = made.with_installed_fonts();
        }
        *backend.borrow_mut() = Some(made.clone());
        Ok(made)
    })
}

/// Whether documents are drawn in their own fonts where those are
/// installed — Office's own faces first, then the system's — as Office draws
/// them. `JADE_FONTS=bundled` draws everything in the bundled faces instead,
/// as the tests do, so they lay out the same on every machine.
pub(crate) fn use_installed_fonts() -> bool {
    !cfg!(test) && std::env::var("JADE_FONTS").map_or(true, |value| value != "bundled")
}

/// `.docx` bytes, painted and ready to be edited — and to be read: the
/// round-trip tree the engine leaves out of the first paint is built, so
/// content controls, fields, cross-references and the rest read as saved.
/// Every open but a document view's own uses this; that one builds the tree
/// after its first frame ([`DocumentView::prepare_for_editing`]).
fn open_document_bytes(bytes: &[u8]) -> Result<NativeDocument, String> {
    let mut document = open_document_bytes_for_first_paint(bytes)?;
    document.ensure_roundtrip_xml()?;
    Ok(document)
}

/// [`open_document_bytes`] without the round-trip tree, for a document view
/// whose first frame should not wait for it.
fn open_document_bytes_for_first_paint(bytes: &[u8]) -> Result<NativeDocument, String> {
    let regular = bundled_font("NotoSansJP-Regular.ttf");
    let bold = bundled_font("NotoSansJP-Bold.ttf");
    let face = |family: &str, weight: u16, path: &PathBuf| FontFace {
        family: family.to_string(),
        weight,
        italic: false,
        path: path.clone(),
        index: 0,
    };
    let installed = use_installed_fonts();
    // The bundled face first: it is what text no other face covers falls
    // back to. Without the installed fonts, the families documents name are
    // pointed at it too, so a first render is never blank.
    let mut faces = Vec::new();
    let families: &[&str] = if installed {
        &["Noto Sans JP"]
    } else {
        ALIASED_FAMILIES
    };
    for family in families {
        faces.push(face(family, 400, &regular));
        faces.push(face(family, 700, &bold));
    }
    // Word's line- and page-break marks are U+21B5 and U+21D3, which a Japanese
    // text face does not carry. Registered so the painter's per-character
    // fallback has somewhere to go; without it those marks draw as tofu, which
    // is why they used to be switched off entirely.
    let symbols = PathBuf::from(SYMBOL_FALLBACK);
    if symbols.exists() {
        faces.push(face("Symbol Fallback", 400, &symbols));
    }
    faces.push(face("Noto Sans Thai", 400, &thai_font()));
    faces.push(face(
        jade_office_model::KOREAN_FONT_FAMILY,
        400,
        &korean_font(),
    ));
    // Complex-script text (Hebrew, Arabic) falls back to a system face that
    // carries it, as Thai does to the bundled one; without it every letter
    // was a tofu box.
    if let Some(path) = word_characters::complex_script_fallback() {
        faces.push(face("Complex Script Fallback", 400, &path));
    }
    faces.push(face(
        jade_office_model::ARABIC_FONT_FAMILY,
        400,
        &arabic_font(),
    ));
    // Lay every page out but draw only the first screenful; the rest are
    // painted as they come into view or when the shell is idle.
    let open = if installed {
        NativeDocument::open_with_system_fonts_and_paint_window
    } else {
        NativeDocument::open_with_font_faces_and_paint_window
    };
    open(
        bytes,
        INITIAL_PAGE_WIDTH_PX,
        INITIAL_PAGE_HEIGHT_PX,
        &faces,
        0..INITIAL_PAINT_PAGES,
    )
}

/// Reports what the text system resolves the shell's labels to.
///
/// Text that does not appear is either a font that did not resolve or glyphs
/// the resolved font does not carry, and neither is visible from the outside:
/// gpui logs nothing and draws nothing.
fn probe_fonts(cx: &mut App) {
    use gpui::{Font, FontFeatures, FontStyle, FontWeight};

    /// Every character the shell puts on screen itself. The document's own text
    /// is drawn by jade, not by gpui, so this is the whole set that has to have
    /// glyphs in the UI font.
    const LABELS: &str = "貼付切取複写大小下上文字色蛍光書式解除箇条書き段落番号\
        字下げ－＋左中央右両端戻すやり直し検索表空白ページ改行コメント目次記録\
        すべて反映取消編集記号縮拡等倍前へ次ホーム挿入レイアウト参照設定校閲表示\
        クリップボードスタイル游明朝ゴシック置換見出し標準検索置換フィールド\
        Word 出力 0123456789×%.:¶";

    let names = cx.text_system().all_font_names();
    println!("system knows {} font names", names.len());

    for family in [".SystemUIFont", UI_FONT_FAMILY] {
        let font = Font {
            family: family.into(),
            features: FontFeatures::default(),
            fallbacks: None,
            weight: FontWeight::default(),
            style: FontStyle::default(),
        };
        let font_id = cx.text_system().resolve_font(&font);
        let resolved = cx
            .text_system()
            .get_font_for_id(font_id)
            .map(|font| font.family.to_string())
            .unwrap_or_else(|| "?".to_string());
        // A font that resolves is not a font that has the glyph, and a missing
        // glyph is exactly what an empty label looks like from the outside.
        let missing: String = LABELS
            .chars()
            .filter(|ch| !ch.is_whitespace())
            .filter(|ch| cx.text_system().advance(font_id, px(14.0), *ch).is_err())
            .collect();
        println!(
            "{family:>16} -> {resolved:<20} missing: {}",
            if missing.is_empty() {
                "none".to_string()
            } else {
                missing
            },
        );
    }
}

/// Turns a page's pixels into something gpui can draw.
///
/// `RenderImage` holds BGRA, which is why the surface is read in that order
/// rather than swapped here.
fn page_image(document: &NativeDocument, page_index: usize) -> Option<Arc<RenderImage>> {
    let (bgra, width, height) = document.page_pixels(page_index)?;
    let buffer = image::ImageBuffer::from_raw(width as u32, height as u32, bgra)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(buffer)])))
}

thread_local! {
    /// The last copy's formatting, for a paste in any document view that
    /// finds the copy's text still on the clipboard.
    static RICH_CLIP: RefCell<Option<RichClip>> = const { RefCell::new(None) };
}

/// A picture or shape a click found, as the shared commands address it.
fn placed_object(object: &ObjectHit) -> PlacedObject {
    PlacedObject {
        target: ObjectTarget {
            paragraph_index: object.paragraph,
            run_index: object.run,
            kind: object.kind,
        },
        page: object.page.saturating_sub(1),
        x: object.x,
        y: object.y,
        width: object.width,
        height: object.height,
    }
}

pub(crate) fn wrap_label(wrap: Wrap) -> &'static str {
    t(match wrap {
        Wrap::Inline => "picture.wrap.inline",
        Wrap::Square => "picture.wrap.square",
        Wrap::Tight => "picture.wrap.tight",
        Wrap::Through => "picture.wrap.through",
        Wrap::TopAndBottom => "picture.wrap.top_bottom",
        Wrap::BehindText => "picture.wrap.behind",
        Wrap::InFrontOfText => "picture.wrap.front",
    })
}

/// The palette, in one place, so a colour is named by its job rather than
/// repeated as a literal at each use.
///
/// The values are jade-ide's (`packages/jade-ide/src/styles/theme.css` in
/// jlsi/jade): zinc neutrals with an indigo primary, in a dark and a light
/// set. Which set is live is a process-wide switch; flipping it and
/// refreshing the windows repaints every view, since each reads its colours
/// per frame.
pub(crate) mod theme {
    use gpui::{rgb, Rgba, WindowAppearance};
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

    /// What the user picked: follow macOS, or keep one palette regardless.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Mode {
        System,
        Light,
        Dark,
    }

    impl Mode {
        fn name(self) -> &'static str {
            match self {
                Mode::System => "system",
                Mode::Light => "light",
                Mode::Dark => "dark",
            }
        }

        pub fn parse(text: &str) -> Option<Mode> {
            match text.trim() {
                "system" => Some(Mode::System),
                "light" => Some(Mode::Light),
                "dark" => Some(Mode::Dark),
                _ => None,
            }
        }

        fn to_u8(self) -> u8 {
            self as u8
        }

        fn from_u8(value: u8) -> Mode {
            match value {
                1 => Mode::Light,
                2 => Mode::Dark,
                _ => Mode::System,
            }
        }
    }

    static MODE: AtomicU8 = AtomicU8::new(0);
    /// The palette in use: the mode's, or the system's while following it.
    static DARK: AtomicBool = AtomicBool::new(true);
    /// What macOS last said, kept so that going back to System needs no
    /// window to ask.
    static SYSTEM_DARK: AtomicBool = AtomicBool::new(true);

    pub fn is_dark() -> bool {
        DARK.load(Ordering::Relaxed)
    }

    pub fn mode() -> Mode {
        Mode::from_u8(MODE.load(Ordering::Relaxed))
    }

    pub fn set_mode(mode: Mode) {
        MODE.store(mode.to_u8(), Ordering::Relaxed);
        resolve();
    }

    /// Records the system appearance; the palette follows it in System mode.
    pub fn set_system(appearance: WindowAppearance) {
        let dark = matches!(
            appearance,
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        );
        SYSTEM_DARK.store(dark, Ordering::Relaxed);
        resolve();
    }

    fn resolve() {
        let dark = match mode() {
            Mode::System => SYSTEM_DARK.load(Ordering::Relaxed),
            Mode::Light => false,
            Mode::Dark => true,
        };
        DARK.store(dark, Ordering::Relaxed);
    }

    /// Whether the dark palette should show documents on dark paper too.
    /// Wanted by default, as in Word; the light palette always shows paper.
    static DARK_PAGES: AtomicBool = AtomicBool::new(true);

    /// Whether the pages are shown on dark paper right now.
    pub fn dark_pages() -> bool {
        is_dark() && dark_pages_wanted()
    }

    pub fn dark_pages_wanted() -> bool {
        DARK_PAGES.load(Ordering::Relaxed)
    }

    pub fn set_dark_pages_wanted(wanted: bool) {
        DARK_PAGES.store(wanted, Ordering::Relaxed);
    }

    fn store() -> Option<PathBuf> {
        settings_file("theme.txt")
    }

    fn settings_file(name: &str) -> Option<PathBuf> {
        // Tests switch themes too, and must not rewrite the user's choice.
        if cfg!(test) {
            return None;
        }
        let home = std::env::var_os("HOME")?;
        Some(
            PathBuf::from(home)
                .join("Library/Application Support/jade-office")
                .join(name),
        )
    }

    /// The dark-pages choice saved last time, or on.
    pub fn load_dark_pages() -> bool {
        settings_file("dark-pages.txt")
            .and_then(|store| std::fs::read_to_string(store).ok())
            .map(|text| text.trim() != "off")
            .unwrap_or(true)
    }

    pub fn save_dark_pages(wanted: bool) {
        let Some(store) = settings_file("dark-pages.txt") else {
            return;
        };
        if let Some(directory) = store.parent() {
            std::fs::create_dir_all(directory).ok();
        }
        std::fs::write(store, if wanted { "on" } else { "off" }).ok();
    }

    /// The mode saved last time, or System.
    pub fn load() -> Mode {
        store()
            .and_then(|store| std::fs::read_to_string(store).ok())
            .and_then(|text| Mode::parse(&text))
            .unwrap_or(Mode::System)
    }

    pub fn save(mode: Mode) {
        let Some(store) = store() else {
            return;
        };
        if let Some(directory) = store.parent() {
            std::fs::create_dir_all(directory).ok();
        }
        std::fs::write(store, mode.name()).ok();
    }

    fn pick(dark: u32, light: u32) -> Rgba {
        rgb(if is_dark() { dark } else { light })
    }

    /// `--background`: the window body and the title bar.
    pub fn window() -> Rgba {
        pick(0x09090b, 0xffffff)
    }
    /// `--sidebar`: the activity bar and the explorer.
    pub fn sidebar() -> Rgba {
        pick(0x0a0a0c, 0xf8fafc)
    }
    /// The well the white pages and slides sit in.
    pub fn canvas() -> Rgba {
        pick(0x141416, 0xeef0f4)
    }
    /// `--card`: tab strips, panels, the status bar.
    pub fn panel() -> Rgba {
        pick(0x0d0d0f, 0xffffff)
    }
    /// `--border`.
    pub fn border() -> Rgba {
        pick(0x27272a, 0xe2e8f0)
    }
    /// `--accent`: what is selected.
    pub fn selected() -> Rgba {
        pick(0x1f1f23, 0xede9fe)
    }
    /// `--muted`: what the pointer is over.
    pub fn hovered() -> Rgba {
        pick(0x18181b, 0xf1f5f9)
    }
    /// `--foreground`.
    pub fn text() -> Rgba {
        pick(0xe4e4e7, 0x1a1a2e)
    }
    /// `--muted-foreground`.
    pub fn text_dim() -> Rgba {
        pick(0xa1a1aa, 0x64748b)
    }
    pub fn text_faint() -> Rgba {
        pick(0x71717a, 0x94a3b8)
    }
    /// `--primary`.
    pub fn accent() -> Rgba {
        pick(0x818cf8, 0x6366f1)
    }
    /// The second stop of the IDE's gradients (`purple-400` / `purple-500`).
    pub fn accent_alt() -> Rgba {
        pick(0xc084fc, 0xa855f7)
    }
    /// The "Ready" dot in the status bar (`emerald-400` / `emerald-500`).
    pub fn ready() -> Rgba {
        pick(0x34d399, 0x10b981)
    }
    /// Solid, and the opposite of the paper it sits on rather than of the
    /// app chrome: dark on white pages, light on dark ones.
    pub fn caret() -> Rgba {
        rgb(if dark_pages() { 0xe4e4e7 } else { 0x1b1b1f })
    }
    /// The page behind a thumbnail, before its image is in.
    pub fn paper() -> Rgba {
        if dark_pages() {
            let [r, g, b] = jade_painter::paper::to_dark_paper_u8([0xff, 0xff, 0xff]);
            rgb(u32::from_be_bytes([0, r, g, b]))
        } else {
            rgb(0xffffff)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn modes_round_trip_through_their_names() {
            for mode in [Mode::System, Mode::Light, Mode::Dark] {
                assert_eq!(Mode::parse(mode.name()), Some(mode));
                assert_eq!(Mode::from_u8(mode.to_u8()), mode);
            }
            assert_eq!(Mode::parse(" dark\n"), Some(Mode::Dark));
            assert_eq!(Mode::parse("sepia"), None);
        }

        #[test]
        fn system_mode_follows_the_appearance_and_the_others_do_not() {
            set_mode(Mode::System);
            set_system(WindowAppearance::Light);
            assert!(!is_dark());
            set_system(WindowAppearance::VibrantDark);
            assert!(is_dark());
            set_mode(Mode::Light);
            assert!(!is_dark());
            set_system(WindowAppearance::Dark);
            assert!(!is_dark(), "an explicit choice outlasts the system's");
            set_mode(Mode::System);
            assert!(is_dark(), "going back to System picks up what it said");
            set_mode(Mode::Dark);
        }

        #[test]
        fn dark_pages_need_the_wish_as_well_as_the_dark_palette() {
            // Only the wish is switched here: the palette is shared with the
            // test above, which runs alongside.
            set_dark_pages_wanted(false);
            assert!(!dark_pages(), "the paper stays white when not wanted");
            set_dark_pages_wanted(true);
        }
    }
}

/// The shell's icons, compiled in. Each is a 24×24 stroke drawing in the
/// style of the IDE's icon set, drawn for this app; gpui tints them with the
/// element's text colour.
pub(crate) struct Assets;

impl gpui::AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        macro_rules! icons {
            ($($name:literal),* $(,)?) => {
                match path {
                    $(concat!("icons/", $name, ".svg") => Some(include_bytes!(concat!(
                        env!("CARGO_MANIFEST_DIR"), "/assets/icons/", $name, ".svg"
                    )).as_slice()),)*
                    _ => None,
                }
            };
        }
        let bytes = icons!(
            "a-arrow-down",
            "a-arrow-up",
            "align-bottom",
            "align-center",
            "align-distribute",
            "align-justify",
            "align-left",
            "align-middle",
            "align-right",
            "align-top",
            "arrow-down-right",
            "arrow-down-to-line",
            "arrow-left-to-line",
            "arrow-right-to-line",
            "arrow-up-to-line",
            "baseline",
            "blocks",
            "bold",
            "borders",
            "chart-column",
            "check",
            "chevron-down",
            "chevron-left",
            "chevron-right",
            "chevrons-up-down",
            "clock",
            "ellipsis",
            "eraser",
            "eye-off",
            "file",
            "file-plus",
            "file-text",
            "files",
            "filter",
            "folder",
            "folder-open",
            "folder-plus",
            "highlighter",
            "image",
            "indent-decrease",
            "indent-increase",
            "italic",
            "life-buoy",
            "list",
            "list-ordered",
            "list-tree",
            "lock",
            "merge",
            "moon",
            "mouse-pointer",
            "paint-bucket",
            "paintbrush",
            "palette",
            "panel-right",
            "panels-top-left",
            "pilcrow",
            "pin",
            "play",
            "presentation",
            "printer",
            "redo",
            "replace",
            "ruler",
            "search",
            "settings-2",
            "shapes",
            "sheet",
            "sort-a-z",
            "sparkles",
            "split",
            "square",
            "strikethrough",
            "subscript",
            "sun",
            "superscript",
            "table",
            "text-select",
            "trash-2",
            "type",
            "type-plus",
            "underline",
            "undo",
            "wrap-text",
            "x",
            "zap",
        );
        Ok(bytes.map(std::borrow::Cow::Borrowed))
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

/// The ribbon's tabs, in Word's order.
///
/// The browser shell shows these seven, and a tab that is present but empty is
/// worse than one that is not: each of these has something under it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RibbonTab {
    Home,
    Insert,
    /// 描画 (`word_draw`).
    Draw,
    Design,
    Layout,
    References,
    /// 差し込み文書: mail merge (`word_mailings`).
    Mailings,
    Review,
    View,
    /// テーブル デザイン and テーブル レイアウト: while the caret is in a table.
    TableDesign,
    TableLayout,
    /// ヘッダーとフッター, shown while a header or footer is open.
    HeaderFooter,
    /// 図の形式 / 図形の書式: shown while a picture or shape is selected.
    ObjectFormat,
    /// 開発: content controls and forms (`word_controls`).
    Developer,
    /// 数式, while an equation is being edited.
    Equation,
    /// アウトライン, shown in the アウトライン view (`word_views`).
    Outlining,
}

impl RibbonTab {
    const ALL: [RibbonTab; 10] = [
        RibbonTab::Home,
        RibbonTab::Insert,
        RibbonTab::Draw,
        RibbonTab::Design,
        RibbonTab::Layout,
        RibbonTab::References,
        RibbonTab::Mailings,
        RibbonTab::Review,
        RibbonTab::View,
        RibbonTab::Developer,
    ];

    fn label(self) -> &'static str {
        match self {
            RibbonTab::Home => t("doc.tab.home"),
            RibbonTab::Insert => t("doc.tab.insert"),
            RibbonTab::Draw => t("draw.tab"),
            RibbonTab::Design => t("doc.tab.design"),
            RibbonTab::Layout => t("doc.tab.layout"),
            RibbonTab::References => t("doc.tab.references"),
            RibbonTab::Mailings => t("mail.tab"),
            RibbonTab::Review => t("doc.tab.review"),
            RibbonTab::View => t("doc.tab.view"),
            RibbonTab::TableDesign => t("doc.tab.table_design"),
            RibbonTab::TableLayout => t("doc.tab.table_layout"),
            RibbonTab::HeaderFooter => t("story.tab"),
            RibbonTab::ObjectFormat => t("objects.tab.shape_format"),
            RibbonTab::Developer => t("cc.tab"),
            RibbonTab::Equation => t("equation.tab"),
            RibbonTab::Outlining => t("outline.tab"),
        }
    }
}

/// The find bar's two fields.
///
/// The bar is a real text field rather than "search for the selection": the
/// query can be something that is not in the document yet, which is exactly
/// what replace needs.
#[derive(Default)]
struct FindBar {
    query: String,
    replacement: String,
    /// Which field typing lands in. Tab moves between them.
    editing_replacement: bool,
    /// The composition in progress inside the focused field, as a byte range.
    /// The IME works here the same as it does in the document.
    marked: Option<Range<usize>>,
    /// Word's two options: 大文字と小文字を区別する, 完全に一致する単語だけ.
    options: FindOptions,
    /// The match the last search landed on, which 置換 replaces.
    current: Option<Found>,
}

impl FindBar {
    /// The field being typed into.
    fn field(&self) -> &String {
        if self.editing_replacement {
            &self.replacement
        } else {
            &self.query
        }
    }

    fn field_mut(&mut self) -> &mut String {
        if self.editing_replacement {
            &mut self.replacement
        } else {
            &mut self.query
        }
    }
}

/// The caret, the selection and the edit count the ribbon's formatting was
/// read for.
type FormatKey = (
    (usize, usize),
    Option<((usize, usize), (usize, usize))>,
    u64,
);

struct DocumentView {
    /// The 描画 tab's tools and the drawing under way (`word_draw`).
    draw: word_draw::DrawSession,
    path: SharedString,
    file_size: u64,
    /// The document, or the header or footer open over it (`word_story`).
    document: word_story::WordDoc,
    /// One image per page, rebuilt only for the page an edit touched.
    images: Vec<Arc<RenderImage>>,
    /// Skia generation of each displayed image, when it comes from one raster.
    image_generations: Vec<Option<u32>>,
    /// Where to write the session when `JADE_DUMP_PAGE` names a directory,
    /// resolved once at startup rather than looked up on every repaint.
    ///
    /// It stays in the release binary deliberately: the window cannot be
    /// captured from outside it, so when something is drawn wrong this is the
    /// only way to see what the shell drew — and that is never the moment to
    /// discover the diagnostic was compiled out.
    dump_directory: Option<PathBuf>,
    /// What the shell has asked the document to do, most recent last, while
    /// dumping. A page shows what went wrong; this shows which call did it, and
    /// with the exported document it is enough to replay the session in a test.
    call_log: Vec<String>,
    /// Images that have been replaced and are waiting to be dropped from gpui's
    /// texture atlas. Dropping needs the window, which an edit does not have,
    /// so they are collected here and released at the next render.
    retired_images: Vec<Arc<RenderImage>>,
    /// Where typed text goes, as a paragraph and a byte offset. Set by
    /// clicking; starts at a paragraph on the first page so typing works before
    /// the first click.
    insert_at: (usize, usize),
    /// The file the last save went to, shown so a save is visibly a save.
    saved_to: Option<SharedString>,
    /// A new document, not saved anywhere yet: `path` is only its name,
    /// and ⌘S asks where to save it.
    untitled: bool,
    /// Why the last table command did nothing, if it did nothing.
    table_status: Option<SharedString>,
    /// The last search query and where it got to, shown in the panel.
    find_query: Option<String>,
    find_status: Option<SharedString>,
    /// Which ribbon tab is showing.
    ribbon_tab: RibbonTab,
    /// The ribbon's open list, table picker and style gallery.
    ribbon: ribbon::Ribbon,
    /// Bumped whenever the pages are repainted, so the formatting the ribbon
    /// shows is read again after an edit.
    edits: u64,
    /// The formatting at the caret, and the caret, selection and edit it was
    /// read for: reading it runs queries, so not on every frame.
    format: Option<(FormatKey, FormatState)>,
    /// The status bar's 文字カウント and what it was counted for: counting
    /// reads every paragraph, so not on every frame.
    word_count: RefCell<Option<(FormatKey, SharedString)>>,
    /// The find bar, while it is open. Open, it takes the keyboard: typing goes
    /// into its field rather than into the document.
    find_bar: Option<FindBar>,
    /// A header or footer being typed, in its bar over the pages; it takes
    /// the keyboard as the find bar does.
    story_bar: Option<word_page::StoryBar>,
    /// A comment being typed — new, a reply, an edit — in its bar.
    comment_bar: Option<word_review::CommentBar>,
    /// A dialog — a link, a note, the paragraph's format — over the pages;
    /// it takes the keyboard as the bars do.
    dialog: Option<word_dialogs::Dialog>,
    /// 書式のコピー/貼り付け: the format taken up, and whether it keeps
    /// painting (a double-click on the brush) until Escape.
    painter: Option<(jade_office_model::word::CopiedFormat, bool)>,
    /// The format ⌘⇧C took up, for ⌘⇧V.
    copied_format: Option<jade_office_model::word::CopiedFormat>,
    /// The ページ設定, 段組み or ページ番号の書式 dialog, while one is open.
    page_dialog: Option<word_page_setup::PageDialogState>,
    /// Whether the comments pane is open beside the pages.
    show_comments: bool,
    /// The table tabs' dialogs, pen and tools, and a border being dragged.
    tables: word_table::TableUi,
    /// The フォント dialog and the other character tools' dialogs.
    characters: word_characters::Characters,
    /// The spin box with the keyboard, in whichever dialog (`word_spin`).
    spin: Option<word_spin::SpinFocus>,
    /// The paragraph, list, style and design tools' dialog, rulers and pane.
    tools: word_tools::WordTools,
    /// 参考資料's dialogs, the navigation pane and ブックマーク表示.
    references: word_references::References,
    /// The 開発 tab's content controls and form fields: their dialogs, the
    /// list or calendar dropped under one.
    controls: word_controls::ControlsUi,
    /// The 差し込み文書 tab's merge: its recipients, the record previewed,
    /// its dialogs.
    mailings: jade_office_model::word::mailings::MailMerge,
    /// The equation being edited, if one is (`word_equation`).
    equation: word_equation::EquationUi,
    /// The 校閲 tab's markup views, filters and dialogs.
    review: word_review_tools::ReviewTools,
    /// Display scale. The pages are rasterised at their own size and drawn
    /// scaled, so zooming costs a layout pass in gpui rather than a re-render —
    /// at the price of resampling rather than re-rasterising crisply.
    zoom: f32,
    /// The window's backing scale the pages were last rasterised at. A page
    /// painted at 1x and shown on a 2x screen is stretched, and its text goes
    /// soft; following the window keeps one page pixel per screen pixel.
    raster_scale: f32,
    /// Whether the pages were last painted on dark paper. Followed per frame,
    /// like `raster_scale`, so a theme change from anywhere repaints them.
    dark_pages: bool,
    /// Where a shift-extended selection is anchored. Separate from
    /// `drag_anchor`: a keyboard selection outlives the mouse being down.
    selection_anchor: Option<(usize, usize)>,
    /// Word's ScreenTip over a note's reference: its text, and where the
    /// pointer is.
    note_tip: Option<(String, gpui::Point<Pixels>)>,
    /// Where a drag started, while the mouse is down. Selection is anchored
    /// here and extended to wherever the pointer is.
    drag_anchor: Option<(usize, usize)>,
    /// The picture or shape last clicked, which 文字列の折り返し acts on and
    /// an outline shows.
    selected_object: Option<ObjectHit>,
    /// The object tools' state: other selected objects, a drag on a handle,
    /// cropping, the panels and the shape being drawn (`word_objects`).
    objects: word_objects::ObjectTools,
    /// The byte range of the composition in the current paragraph, while one is
    /// in progress. The IME replaces it in place as the reading changes.
    marked: Option<Range<usize>>,
    /// Where to draw the caret, in document coordinates, or `None` if the
    /// insertion point has no geometry (an empty or unlaid paragraph).
    caret: Option<CaretRect>,
    /// Each page's on-screen rectangle, recorded during paint so a click can be
    /// turned into a point on the page. gpui reports a click in window
    /// coordinates and the renderer hit-tests in document ones.
    page_bounds: Rc<RefCell<Vec<Option<Bounds<Pixels>>>>>,
    /// How long the last repaint took, shown so the cost of a keystroke is
    /// visible rather than claimed.
    last_repaint: Option<Duration>,
    typed: usize,
    current_page: usize,
    /// Whether the details panel on the right is open.
    show_inspector: bool,
    /// 書式の詳細 is open beside the pages (`word_reveal`).
    reveal_formatting: bool,
    /// Whether there are edits since the document was opened or saved.
    dirty: bool,
    /// The Field, prompt and Properties dialogs, and the user information.
    fields: word_fields::FieldsUi,
    /// The file's format and encoding, and the dialogs about them.
    files: word_files::Files,
    /// マスター文書: the subdocuments' boxes (`word_master`).
    master: word_master::Master,
    /// The 自動回復 copy of the unsaved edits.
    recovery: autorecover::Recovery,
    /// 自動保存 and バージョン履歴 (`word_versions`).
    versions: word_versions::Versions,
    /// The 印刷 panel, while it is open.
    printing: Option<word_print::PrintPanel>,
    /// 表示: the view, page movement, zoom fit, grid and white space.
    views: word_views::Views,
    scroll: ScrollHandle,
    focus: FocusHandle,
    /// Draws the pages a whole-document repaint left stale, once editing
    /// pauses: see [`Self::paint_pages_in_view`].
    stale_painter: Option<gpui::Task<()>>,
    /// Whether the round-trip tree has been asked for after the first frame
    /// ([`Self::prepare_for_editing`]).
    prepare_scheduled: bool,
    /// Whether [`Self::prepare_for_editing`] has read again what the open
    /// read without the tree: once, however the tree came to be built.
    prepared: bool,
    /// Whether building the tree failed and was reported; it is not again.
    prepare_failed: bool,
}

/// Pages drawn at once around the ones in view: the view's own, two before
/// and six after, which covers a zoomed-out view and a page scrolled to.
const PAINT_WINDOW_BEFORE: usize = 2;
const PAINT_WINDOW_AFTER: usize = 6;
/// Stale pages drawn per pass once editing pauses, and how long it has to.
const STALE_PAGES_PER_PASS: usize = 24;
const STALE_PAINT_DELAY: Duration = Duration::from_millis(250);

impl DocumentView {
    /// The page most of the viewport is showing, from the scroll offset.
    ///
    /// The sidebar highlight followed clicks only, so scrolling left it
    /// pointing at wherever you last clicked.
    fn page_from_scroll(&self) -> usize {
        // Wherever the view laid the pages out — several across, side by
        // side, cropped — the page under the viewport.
        if let Some(page) = word_views::page_in_view(&self.scroll, self.images.len()) {
            return page;
        }
        // Scroll is in screen pixels and the pitch is in document pixels.
        let offset = -f64::from(self.scroll.offset().y) / f64::from(self.zoom);
        // Half a page in, so the highlight changes when a page takes over the
        // view rather than the moment its top edge appears.
        let (page, _) = self
            .document
            .page_and_offset(offset + self.document.layout_page_size().1 / 2.0);
        page.min(self.images.len().saturating_sub(1))
    }

    /// The page the caret is on, 1-based.
    ///
    /// A repaint is bounded to this, so it has to follow the caret: bounding to
    /// page 1 while editing page 2 gives a repaint that runs, reports a time,
    /// and draws an unchanged page 1.
    fn caret_page_1idx(&self) -> usize {
        self.caret
            .map(|caret| self.document.page_and_offset(caret.document_y).0 + 1)
            .unwrap_or(1)
    }

    /// Refreshes the image for the page the caret is on. The others are
    /// untouched by an edit bounded to it.
    /// Re-reads the page the caret is on, and the one after it.
    ///
    /// An edit that makes a line wrap — a table cell growing a second line, a
    /// paragraph gaining a line — moves everything below it, and the bottom of
    /// that movement is on the next page. Refreshing only the caret's page
    /// leaves the top of the next one showing what used to be there.
    /// `set_page_image` checks the raster generation before reading pixels.
    fn refresh_caret_page_image(&mut self) {
        self.edits += 1;
        self.dump_page_if_asked();
        let page = self.caret_page_1idx().saturating_sub(1);
        self.set_page_image(page);
        if page + 1 < self.images.len() {
            self.set_page_image(page + 1);
        }
    }

    /// Writes the page the caret is on to `$JADE_DUMP_PAGE/app-page.png`.
    ///
    /// The window cannot be captured from outside it, so this is how what the
    /// app actually draws gets looked at: set the variable, reproduce whatever
    /// is wrong, and the page is on disk.
    /// Records one document call for the dump. Free when the dump is off.
    fn log_call(&mut self, call: impl FnOnce(&Self) -> String) {
        if self.dump_directory.is_none() {
            return;
        }
        if self.call_log.len() >= 200 {
            self.call_log.remove(0);
        }
        self.call_log.push(call(self));
    }

    fn dump_page_if_asked(&self) {
        let Some(directory) = self.dump_directory.as_ref().map(|path| path.display()) else {
            return;
        };
        let page = self.caret_page_1idx().saturating_sub(1);
        let Some((bgra, width, height)) = self.document.page_pixels(page) else {
            return;
        };
        let mut rgba = Vec::with_capacity(bgra.len());
        for pixel in bgra.chunks_exact(4) {
            rgba.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
        }
        let Some(buffer) = image::RgbaImage::from_raw(width as u32, height as u32, rgba) else {
            return;
        };
        let path = format!("{directory}/app-page.png");
        if let Err(error) = buffer.save(&path) {
            eprintln!("dump failed: {error}");
        }

        // The page alone says what is wrong; this says what produced it. The
        // same document API a test drives, so the two can be compared call for
        // call.
        let state = format!(
            "caret paragraph {:?}\ncaret cell {:?}\ncaret rect {:?}\n             paragraph text {:?}\npages {} bound {}\nzoom {}\n             marks {}\ntable {:#?}\n",
            self.insert_at,
            self.document.caret_table_cell(),
            self.caret,
            self.document.paragraph_text(self.insert_at.0),
            self.document.page_count(),
            self.caret_page_1idx(),
            self.zoom,
            self.document.formatting_marks(),
            self.document.table_snapshot(0),
        );
        if let Err(error) = std::fs::write(
            format!("{directory}/app-state.txt"),
            format!("{state}\ncalls:\n{}\n", self.call_log.join("\n")),
        ) {
            eprintln!("state dump failed: {error}");
        }
        // The document itself, so what the shell is looking at can be opened
        // and rendered somewhere the window is not in the way.
        if let Ok(bytes) = self.document.export_docx() {
            let _ = std::fs::write(format!("{directory}/app-document.docx"), bytes);
        }
    }

    /// Re-reads one page, unless it is unchanged.
    ///
    /// Every replacement is a texture for gpui to upload and an old one to
    /// retire, and most repaints leave most pages exactly as they were —
    /// comparing the pixels costs a fraction of what uploading them does.
    fn set_page_image(&mut self, index: usize) {
        let generation = self.document.page_raster_generation(index);
        if generation.is_some() && self.image_generations.get(index) == Some(&generation) {
            return;
        }
        let Some((bgra, width, height)) = self.document.page_pixels(index) else {
            return;
        };
        if let Some(current) = self.images.get(index) {
            let size = current.size(0);
            if (size.width.0, size.height.0) == (width, height)
                && current.as_bytes(0) == Some(bgra.as_slice())
            {
                self.image_generations[index] = generation;
                return;
            }
        }
        let Some(buffer) = image::ImageBuffer::from_raw(width as u32, height as u32, bgra) else {
            return;
        };
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
        if let Some(slot) = self.images.get_mut(index) {
            self.image_generations[index] = generation;
            // The replaced texture stays in gpui's atlas until it is dropped,
            // and a page-sized one is megabytes. Left to accumulate — which is
            // what a keystroke used to do — the atlas grows without bound.
            let retired = std::mem::replace(slot, image);
            self.retired_images.push(retired);
        } else if index == self.images.len() {
            self.images.push(image);
            self.image_generations.push(generation);
        }
    }

    /// Keys that are not text.
    ///
    /// Typed characters arrive through the input handler instead — that is what
    /// lets a composition exist — so this only handles the keys an IME never
    /// sees.
    fn handle_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        self.prepare_for_editing(cx);
        // The mini toolbar goes at the first key, as Word's does, and with
        // it any ranges selected beside the selection.
        self.views.mini = false;
        self.views.extra_ranges.clear();
        // 閲覧モード's keys turn its columns.
        if !self.views.is_open()
            && word_views::layout::read_key(self, event.keystroke.key.as_str(), cx)
        {
            return;
        }
        // 閲覧: nothing the keyboard does changes the document.
        if word_views::modes::read_only(self)
            && word_views::modes::is_edit_key(event.keystroke.key.as_str())
            && !self.views.is_open()
        {
            return;
        }
        // A composition owns the keyboard while it is running; letting these
        // through would edit around the preedit.
        if self.marked.is_some() {
            return;
        }
        // A spin box with the keyboard takes its keys first; Enter and
        // Escape go on to its dialog once it has let go.
        match self.spin_key(event, cx) {
            Some(word_spin::SpinKeyOutcome::Taken) => return cx.stop_propagation(),
            Some(word_spin::SpinKeyOutcome::Typing) => return,
            Some(word_spin::SpinKeyOutcome::PassOn) | None => {}
        }
        // The 印刷 panel takes every key while it is open.
        if word_print::handle_key(self, event.keystroke.key.as_str(), cx) {
            cx.stop_propagation();
            return;
        }
        // A file dialog is modal: it takes every key while it is open.
        if word_files::handle_key(self, event.keystroke.key.as_str(), cx) {
            cx.stop_propagation();
            return;
        }
        // A control or mail-merge dialog takes the keyboard: its own keys
        // stop here, and typing goes on to the input handler, into its field.
        if self.mailings.is_open() {
            if self.mailings_key(
                event.keystroke.key.as_str(),
                event.keystroke.modifiers.shift,
                cx,
            ) {
                cx.stop_propagation();
            }
            return;
        }
        if self.controls.is_open() {
            if self.controls_key(
                event.keystroke.key.as_str(),
                event.keystroke.modifiers.shift,
                cx,
            ) {
                cx.stop_propagation();
            }
            return;
        }
        // A dialog is modal: it takes every key while it is open.
        if self.page_dialog.is_some() && self.page_dialog_key(event, cx) {
            cx.stop_propagation();
            return;
        }
        // A dialog owns the keyboard while it is open: its own keys stop
        // here, and typing goes on to the input handler, into its field.
        if self.characters.is_open() {
            if word_characters::handle_key(self, event.keystroke.key.as_str(), cx) {
                cx.stop_propagation();
            }
            return;
        }
        if self.review.is_open() {
            if word_review_tools::handle_key(self, event.keystroke.key.as_str(), cx) {
                cx.stop_propagation();
            }
            return;
        }
        // A dialog over the pages has every key while it is open.
        if self.tools.dialog.is_some() {
            if self.handle_tool_dialog_key(event, cx) {
                cx.stop_propagation();
            }
            // Nothing reaches the document while a dialog is open.
            return;
        }
        if self.views.is_open() {
            if word_views::handle_key(self, event.keystroke.key.as_str(), cx) {
                cx.stop_propagation();
            }
            return;
        }
        if self.references.is_open() || self.references.searching {
            let shift = event.keystroke.modifiers.shift;
            if word_references::handle_key(self, event.keystroke.key.as_str(), shift, cx) {
                cx.stop_propagation();
            }
            return;
        }
        // The bar owns the keyboard while it is open, so Enter means "next
        // match" and Backspace edits the query rather than the document.
        if self.dialog.is_some() && self.handle_dialog_key(event, cx) {
            cx.stop_propagation();
            return;
        }
        if self.tables.dialog.is_some() && self.handle_table_dialog_key(event, cx) {
            cx.stop_propagation();
            return;
        }
        // 代替テキスト's boxes: typing goes on to the input handler.
        if word_table::alt_text_field(self).is_some() {
            return;
        }
        if self.fields.dialog.is_some() {
            if self.handle_fields_key(event, cx) {
                cx.stop_propagation();
            }
            return;
        }
        if self.comment_bar.is_some() && self.handle_comment_bar_key(event, cx) {
            cx.stop_propagation();
            return;
        }
        if self.story_bar.is_some() && self.handle_story_bar_key(event, cx) {
            cx.stop_propagation();
            return;
        }
        if self.find_bar.is_some() && self.handle_find_bar_key(event, cx) {
            // Taken: the platform must not also type it (Tab, Enter) into
            // the field through the input handler.
            cx.stop_propagation();
            return;
        }
        // The layout dialog and a Selection Pane rename own the keyboard
        // like the bars; then the selected object takes Delete, the arrows
        // and Escape (`word_objects`).
        let key = event.keystroke.key.as_str();
        if self.object_tools_key(
            key,
            event.keystroke.modifiers.shift,
            event.keystroke.modifiers.alt,
            cx,
        ) {
            cx.stop_propagation();
            return;
        }
        // An equation being edited takes its keys: arrows walk its
        // structure, Backspace edits it, Escape leaves it.
        if word_equation::handle_key(self, event, cx) {
            cx.stop_propagation();
            return;
        }
        // Every command with a menu item is an action, bound in `key_bindings`
        // and handled on the root element. gpui dispatches a matched binding
        // before the key handler and stops there, so an arm for one of them
        // here would be dead — and, if it ever ran, would run it twice.

        // A selection is what backspace and delete act on when there is one:
        // removing a character next to it instead would leave the selection
        // behind and surprise anyone who just dragged over a phrase.
        // A locked subdocument takes no edits (`word_master`).
        if matches!(
            event.keystroke.key.as_str(),
            "backspace" | "delete" | "enter" | "tab"
        ) && self.refuse_locked_edit(cx)
        {
            cx.stop_propagation();
            return;
        }
        if self.document.selection().is_some()
            && matches!(event.keystroke.key.as_str(), "backspace" | "delete")
        {
            // Selected cells: whole rows, columns or the table go on
            // Backspace, other cells are emptied, as in Word.
            let backwards = event.keystroke.key == "backspace";
            let document: &mut NativeDocument = &mut self.document;
            if let Some(moved) = WordFormatting::delete_selected_cells(document, backwards) {
                self.selection_anchor = None;
                return self.ribbon_moved(moved, cx);
            }
            let page = self.caret_page_1idx();
            match self.document.replace_selection("", page) {
                Ok(caret) => {
                    self.insert_at = caret;
                    self.caret = self.document.place_caret(caret.0, caret.1);
                    self.rebuild_after_edit();
                    cx.notify();
                }
                Err(error) => eprintln!("delete failed: {error}"),
            }
            return;
        }

        let (paragraph, offset) = self.insert_at;
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if key == "escape" && self.painter.take().is_some() {
            cx.notify();
            return;
        }
        match key {
            // ⌥⌫ and ⌥⌦ take a word, ⌘⌫ the line up to the caret, as on a
            // Mac: what goes is selected, then deleted, in one edit.
            "backspace" | "delete"
                if modifiers.alt || (modifiers.platform && key == "backspace") =>
            {
                let to = if modifiers.platform {
                    self.line_edge(false)
                } else {
                    self.word_step((paragraph, offset), key == "delete")
                };
                if to != self.insert_at {
                    let page = self.caret_page_1idx();
                    let edited = self
                        .document
                        .select(self.insert_at, to, page)
                        .and_then(|()| self.document.replace_selection("", page));
                    match edited {
                        Ok(caret) => {
                            self.selection_anchor = None;
                            self.insert_at = caret;
                            self.caret = self.document.place_caret(caret.0, caret.1);
                            self.rebuild_after_edit();
                            cx.notify();
                        }
                        Err(error) => eprintln!("delete failed: {error}"),
                    }
                }
            }
            "backspace" if offset > 0 => {
                // The caret's offset counts the note marks the paragraph's
                // text does not hold.
                let removed = word_references::removed_before(self, (paragraph, offset));
                if let Some(removed) = removed {
                    let page = self.caret_page_1idx();
                    let result = self.document.delete_text(paragraph, offset, true, 1, page);
                    self.after_edit(result, (paragraph, offset - removed), cx);
                }
            }
            // At a paragraph's start, Backspace joins it to the one before.
            "backspace" if paragraph > 0 => {
                let joined_at = self
                    .document
                    .caret_text(paragraph - 1)
                    .map_or(0, |text| text.len());
                let page = self.caret_page_1idx();
                let result = self.document.delete_text(paragraph, 0, true, 1, page);
                self.rebuild_all_images();
                self.after_edit(result, (paragraph - 1, joined_at), cx);
            }
            "delete" => {
                let page = self.caret_page_1idx();
                let result = self.document.delete_text(paragraph, offset, false, 1, page);
                let caret = self
                    .document
                    .selection_range()
                    .map_or((paragraph, offset), |range| {
                        (range.focus.paragraph, range.focus.offset)
                    });
                self.after_edit(result, caret, cx);
            }
            // ⇧Enter: a line break (`w:br`) inside the paragraph, as in Word.
            // The break is one character of the paragraph's text; the lines
            // after it move down, so every page is re-read.
            "enter" if modifiers.shift && !modifiers.platform => {
                // Taken here: the platform would also type the `\n` through
                // the input handler.
                cx.stop_propagation();
                // Bounded to the last page, as a split is: the new line can
                // push text onto any page after it.
                let page = self.document.page_count().max(1);
                let result = if self.document.selection().is_some() {
                    self.document
                        .replace_selection("\n", page)
                        .map(|caret| (caret, Duration::ZERO))
                } else {
                    self.document
                        .insert_text(paragraph, offset, "\n", page)
                        .map(|elapsed| ((paragraph, offset + 1), elapsed))
                };
                self.selection_anchor = None;
                self.rebuild_after_edit();
                match result {
                    Ok((caret, elapsed)) => self.after_edit(Ok(elapsed), caret, cx),
                    Err(error) => self.after_edit(Err(error), (paragraph, offset), cx),
                }
            }
            // ⌘↩ is Word for Mac's page break (改ページ).
            "enter" if modifiers.platform => self.run_ribbon(
                Action::Setup(word_page_setup::SetupAction::Break(
                    jade_office_model::word::page_setup::PageBreak::Page,
                )),
                cx,
            ),
            "enter" => {
                // At the start of a table with nothing before it, Word puts
                // an empty paragraph in front of the table instead.
                let document: &mut NativeDocument = &mut self.document;
                if let Some(moved) = WordFormatting::enter_above_table(document) {
                    return self.ribbon_moved(moved, cx);
                }
                // The split re-flows everything below, so the whole document is
                // repainted rather than the visible page.
                let result = self.document.insert_paragraph_break(paragraph, offset);
                self.rebuild_after_edit();
                let split = result.is_ok();
                let next = self.document.paragraph_after_split(paragraph);
                self.after_edit(result, (next, 0), cx);
                if split {
                    word_views::input::after_enter(self, paragraph, cx);
                }
            }
            // In a table, to the next or the previous cell; elsewhere a tab
            // typed, as in Word. Taken here, so the platform does not type
            // the tab a second time through the input handler.
            "tab" => {
                cx.stop_propagation();
                self.tab(modifiers.shift, cx);
            }
            "left" | "right" | "up" | "down" | "home" | "end" => {
                let extending = modifiers.shift;
                // Anchored where the caret was before this keystroke, unless a
                // shift-selection is already running.
                let anchor = if extending {
                    self.selection_anchor.unwrap_or(self.insert_at)
                } else {
                    self.selection_anchor = None;
                    self.insert_at
                };
                // ⌘ with an arrow (Ctrl with Home or End elsewhere) goes to a
                // line's or the document's ends, ⌥ a word along.
                let long = modifiers.platform || modifiers.control;
                match (key, long, modifiers.alt) {
                    ("up", true, _) | ("home", true, _) => {
                        self.jump_to(self.document_edge(false), cx)
                    }
                    ("down", true, _) | ("end", true, _) => {
                        self.jump_to(self.document_edge(true), cx)
                    }
                    ("left", true, _) | ("home", false, _) => {
                        self.jump_to(self.line_edge(false), cx)
                    }
                    ("right", true, _) | ("end", false, _) => {
                        self.jump_to(self.line_edge(true), cx)
                    }
                    ("left", false, true) => {
                        self.jump_to(self.word_step(self.insert_at, false), cx)
                    }
                    ("right", false, true) => {
                        self.jump_to(self.word_step(self.insert_at, true), cx)
                    }
                    ("left", ..) => self.step_caret(-1, cx),
                    ("right", ..) => self.step_caret(1, cx),
                    ("up", ..) => self.step_line(-1.0, cx),
                    _ => self.step_line(1.0, cx),
                }
                if extending {
                    self.extend_selection_to_caret(anchor, cx);
                }
            }
            _ => {}
        }
    }

    /// Tab: in a table, the next cell (⇧ the previous one) with its text
    /// selected, a row added past the last; elsewhere a tab typed.
    fn tab(&mut self, backwards: bool, cx: &mut Context<Self>) {
        use jade_office_model::word::CellStep;
        let (paragraph, offset) = self.insert_at;
        self.document.place_caret(paragraph, offset);
        // A document protected for forms goes from field to field.
        if self.tab_to_form_field(backwards, cx) {
            return;
        }
        let step = WordFormatting::step_cell(&mut self.document, !backwards);
        match step {
            Ok(CellStep::Select(from, to)) => {
                // A row added is a re-flow: every page is re-read.
                self.rebuild_all_images();
                self.selection_anchor = Some(from);
                self.insert_at = to;
                self.caret = self.document.place_caret(to.0, to.1);
                if from != to {
                    let page = self.caret_page_1idx();
                    if let Err(error) = self.document.select(from, to, page) {
                        eprintln!("tab failed: {error}");
                    }
                }
                self.refresh_caret_page_image();
                cx.notify();
            }
            Ok(CellStep::Stay) => {}
            // At a list item's start, a level down (or up), as in Word.
            Ok(CellStep::NotInTable) if self.tab_in_list(backwards, cx) => {}
            Ok(CellStep::NotInTable) if !backwards => {
                let page = self.caret_page_1idx();
                let result = self.document.insert_text(paragraph, offset, "\t", page);
                self.after_edit(result, (paragraph, offset + 1), cx);
                word_views::input::after_typing(self, "\t", cx);
            }
            Ok(CellStep::NotInTable) => {}
            Err(error) => eprintln!("tab failed: {error}"),
        }
    }

    /// The caret to `position`, drawn there.
    fn jump_to(&mut self, position: (usize, usize), cx: &mut Context<Self>) {
        self.insert_at = position;
        self.caret = self.document.place_caret(position.0, position.1);
        cx.notify();
    }

    /// One word along from `position`, as ⌥← and ⌥→ go; at a paragraph's
    /// edge, into the paragraph beside it.
    fn word_step(&self, (paragraph, offset): (usize, usize), forwards: bool) -> (usize, usize) {
        use jade_office_model::text::{word_end_after, word_start_before};
        let text = self.document.caret_text(paragraph).unwrap_or_default();
        let offset = offset.min(text.len());
        if forwards && offset < text.len() {
            (paragraph, word_end_after(&text, offset))
        } else if !forwards && offset > 0 {
            (paragraph, word_start_before(&text, offset))
        } else {
            self.character_step((paragraph, offset), forwards)
        }
    }

    /// One character along from `position`, across paragraph ends.
    fn character_step(
        &self,
        (paragraph, offset): (usize, usize),
        forwards: bool,
    ) -> (usize, usize) {
        let text = self.document.caret_text(paragraph).unwrap_or_default();
        let offset = offset.min(text.len());
        if forwards {
            match text[offset..].chars().next() {
                Some(next) => (paragraph, offset + next.len_utf8()),
                None if paragraph + 1 < self.document.paragraph_count() => (paragraph + 1, 0),
                None => (paragraph, offset),
            }
        } else {
            match text[..offset].chars().next_back() {
                Some(previous) => (paragraph, offset - previous.len_utf8()),
                None if paragraph > 0 => (
                    paragraph - 1,
                    self.document
                        .caret_text(paragraph - 1)
                        .map_or(0, |text| text.len()),
                ),
                None => (paragraph, offset),
            }
        }
    }

    /// The start or the end of the line the caret is drawn on, along the
    /// caret's own paragraph: in a table row the far side of the page is
    /// another cell's text.
    fn line_edge(&self, end: bool) -> (usize, usize) {
        let Some(caret) = self.caret else {
            return self.insert_at;
        };
        let paragraph = self.insert_at.0;
        let x = if end { f64::MAX / 4.0 } else { f64::MIN / 4.0 };
        self.document
            .renderer()
            .selection_manager()
            .hit_test_matching(x, caret.document_y + caret.height / 2.0, |index| {
                index == paragraph
            })
            .map_or(self.insert_at, |position| {
                (position.paragraph, position.offset)
            })
    }

    /// The start or the end of the document's body (⌘↑ and ⌘↓).
    fn document_edge(&self, end: bool) -> (usize, usize) {
        let word = self.document.word_document();
        let count = self.document.paragraph_count();
        let body = |index: &usize| word.is_body_paragraph_surface(*index);
        let paragraph = if end {
            (0..count).rev().find(body)
        } else {
            (0..count).find(body)
        }
        .unwrap_or(0);
        let offset = if end {
            self.document
                .caret_text(paragraph)
                .map_or(0, |text| text.len())
        } else {
            0
        };
        (paragraph, offset)
    }

    // ---- the ribbon ------------------------------------------------------

    /// One ribbon button: a glyph over nothing, with the command as its title.
    ///
    /// Text rather than icons: the shell has no asset pipeline, and a labelled
    /// glyph says what the button does without one.
    fn ribbon_button(
        &self,
        id: &'static str,
        glyph: &str,
        title: &str,
        active: bool,
        cx: &mut Context<Self>,
        action: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        div()
            .id(id)
            .debug_selector(|| format!("ribbon-{id}"))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .min_w(px(30.0))
            .h(px(28.0))
            .px_2()
            .whitespace_nowrap()
            .rounded_md()
            .when(active, |button| button.bg(theme::selected()))
            .hover(|button| button.bg(theme::hovered()))
            .cursor_pointer()
            .text_sm()
            .text_color(theme::text())
            .child(glyph.to_string())
            // The glyph is often an abbreviation (A+, x₂); the title says
            // what the button does.
            .when(title != glyph, |button| {
                button.tooltip(Tooltip::text(title.to_string()))
            })
            .map(|button| keyboard_access::activatable(button, cx, action))
    }

    /// A group of buttons with Word's caption under it.
    ///
    /// Folds into a button when the ribbon is too narrow for it (`fit`).
    fn ribbon_group(label: &str, rows: Vec<AnyElement>) -> AnyElement {
        let label = SharedString::from(label.to_string());
        let rows = div()
            .flex()
            .flex_col()
            .gap_1()
            .children(rows)
            .into_any_element();
        fit::piece(
            label.clone(),
            fit::icon_for(&label),
            rows,
            |rows, measure| {
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .px_3()
                    .border_r_1()
                    .border_color(theme::border())
                    .child(rows)
                    .child(div().text_xs().text_color(theme::text_faint()).child(label))
                    .child(measure)
                    .into_any_element()
            },
        )
    }

    /// A row inside a group.
    fn ribbon_row(children: Vec<AnyElement>) -> AnyElement {
        div()
            .flex()
            .items_center()
            .gap_1()
            .children(children)
            .into_any_element()
    }

    /// The tabs to show, with their labels: Word's ten (Home, Insert, Draw,
    /// Design, Layout, References, Mailings, Review, View, Developer) less
    /// those リボンのユーザー設定 hides; アウトライン first in the Outline view;
    /// ヘッダーとフッター while a header or footer is open, the two table tabs
    /// while the caret is in a table, 図の形式 / 図形の書式 while a picture or
    /// shape is selected and 数式 while an equation is being edited.
    fn ribbon_tabs(&mut self) -> Vec<(RibbonTab, &'static str)> {
        let mut tabs: Vec<_> = RibbonTab::ALL
            .into_iter()
            .filter(|tab| word_views::customize::tab_shown(*tab))
            .map(|tab| (tab, tab.label()))
            .collect();
        let mut contextual = Vec::new();
        if self.editing_story() {
            contextual.push(RibbonTab::HeaderFooter);
        }
        if self.views.kind == jade_office_model::word::view::ViewKind::Outline {
            tabs.insert(0, (RibbonTab::Outlining, RibbonTab::Outlining.label()));
        }
        if self.format_state().table.is_some() {
            contextual.extend([RibbonTab::TableDesign, RibbonTab::TableLayout]);
        }
        tabs.extend(contextual.into_iter().map(|tab| (tab, tab.label())));
        if let Some(format) = self.selected_format() {
            tabs.push((
                RibbonTab::ObjectFormat,
                t(
                    if format.sort == jade_office_model::word::objects::ObjectSort::Picture {
                        "objects.tab.picture_format"
                    } else {
                        "objects.tab.shape_format"
                    },
                ),
            ));
        }
        if self.equation.editor.is_some() {
            tabs.push((RibbonTab::Equation, RibbonTab::Equation.label()));
        }
        tabs
    }

    fn ribbon(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tabs = self.ribbon_tabs();
        // A contextual tab goes when the caret leaves the table, the story
        // closes or the object is no longer selected; a hidden one goes too.
        if !tabs.iter().any(|(tab, _)| *tab == self.ribbon_tab) {
            self.ribbon_tab = tabs.first().map(|(tab, _)| *tab).unwrap_or(RibbonTab::Home);
        }
        let active = self.ribbon_tab;
        div()
            .id("ribbon")
            .on_key_down(cx.listener(keyboard_access::ribbon_key))
            .flex()
            .flex_col()
            .flex_none()
            .bg(theme::panel())
            .border_b_1()
            .border_color(theme::border())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_4()
                    .pt(px(8.0))
                    // クイック アクセス ツール バー.
                    .child(word_views::customize::toolbar(cx))
                    // The tabs scroll, with ‹ › at their ends, when the window
                    // is too narrow for them all (`fit`).
                    .child(fit::strip(
                        "ribbon-tabs",
                        "word-tabs",
                        window,
                        fit::Compact::Inline,
                        div().flex().items_center().gap_1(),
                        || {
                            tabs.into_iter()
                                .map(|(tab, label)| {
                                    div()
                                        .id(label)
                                        .flex_none()
                                        .px_3()
                                        .py_1()
                                        .rounded_md()
                                        .cursor_pointer()
                                        .whitespace_nowrap()
                                        .text_sm()
                                        .when(tab == active, |element| {
                                            element.bg(theme::selected()).text_color(theme::text())
                                        })
                                        .when(tab != active, |element| {
                                            element.text_color(theme::text_dim())
                                        })
                                        .hover(|element| element.bg(theme::hovered()))
                                        .child(label)
                                        .map(|element| {
                                            keyboard_access::activatable(
                                                element,
                                                cx,
                                                move |view, cx| {
                                                    view.ribbon_tab = tab;
                                                    view.ribbon.popup = None;
                                                    cx.notify();
                                                },
                                            )
                                        })
                                        .into_any_element()
                                })
                                .collect()
                        },
                    ))
                    // Word 出力 sits at the right of the strip, as it does in
                    // the browser shell.
                    .child(
                        div().flex_none().child(
                            div()
                                .id("export")
                                .ml_2()
                                .whitespace_nowrap()
                                .px_3()
                                .py_1()
                                .rounded_md()
                                .border_1()
                                .border_color(theme::border())
                                .cursor_pointer()
                                .hover(|button| button.bg(theme::hovered()))
                                .text_sm()
                                .text_color(theme::text())
                                .child(t("doc.export_word"))
                                .on_click(cx.listener(|view, _event, _window, cx| view.save(cx))),
                        ),
                    )
                    // 編集 / 校閲 / 閲覧, at the strip's far right.
                    .child(word_views::modes::switch(self, cx)),
            )
            .child(
                // As jade-elsa's ribbon: groups that do not fit fold, the
                // rightmost first, into buttons that open them; if even that
                // is too wide the row scrolls, with ‹ › at its ends. Nothing
                // is cut off: a group off the edge is a command nobody can
                // reach.
                div().flex().flex_none().px_1().child(fit::strip(
                    "ribbon-groups",
                    format!("word-groups/{active:?}"),
                    window,
                    fit::Compact::Stacked,
                    div().flex().items_start().gap_1().px_3().py_2(),
                    || self.ribbon_groups(cx),
                )),
            )
            .children(
                self.ribbon
                    .popup
                    .map(|_| ribbon::backdrop(window.viewport_size(), cx)),
            )
    }

    /// The groups under the selected tab.
    fn ribbon_groups(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let state = self.format_state();
        match self.ribbon_tab {
            RibbonTab::ObjectFormat => self.object_format_groups(cx),
            RibbonTab::Home => {
                let mut groups = vec![self.clipboard_group(cx)];
                let paragraph = self.list_controls(cx);
                groups.extend(ribbon::home(&self.ribbon, &state, paragraph, cx));
                // The style tools after the gallery.
                let styles = self.style_tools_group(cx);
                groups.insert(4.min(groups.len()), styles);
                // リボンのユーザー設定: the user's own group.
                groups.extend(word_views::customize::custom_group(cx));
                groups
            }
            // Word's order: ページ, 表, 図, リンク, コメント, ヘッダーと
            // フッター, テキスト, 記号と特殊文字.
            RibbonTab::Insert => {
                let blank = self
                    .ribbon_button(
                        "blank-page",
                        t("doc.blank_page"),
                        t("doc.blank_page"),
                        false,
                        cx,
                        |view, cx| view.insert_blank_page(cx),
                    )
                    .into_any_element();
                let page_break = self
                    .ribbon_button(
                        "insert-page-break",
                        t("doc.page_break"),
                        t("doc.page_break_tip"),
                        false,
                        cx,
                        |view, cx| {
                            view.run_ribbon(
                                Action::Setup(word_page_setup::SetupAction::Break(
                                    jade_office_model::word::page_setup::PageBreak::Page,
                                )),
                                cx,
                            )
                        },
                    )
                    .into_any_element();
                let link = self
                    .ribbon_button(
                        "hyperlink",
                        t("link.button"),
                        t("link.button_title"),
                        false,
                        cx,
                        |view, cx| view.open_link_dialog(cx),
                    )
                    .into_any_element();
                let comment = self
                    .ribbon_button(
                        "comment",
                        t("doc.comment"),
                        t("doc.comment_tip"),
                        false,
                        cx,
                        |view, cx| view.add_comment(cx),
                    )
                    .into_any_element();
                vec![
                    self.cover_group(vec![blank, page_break], cx),
                    ribbon::insert_table(&self.ribbon, cx).remove(0),
                    self.picture_group(cx),
                    word_references::links_group(link, cx),
                    Self::ribbon_group(t("doc.comment"), vec![Self::ribbon_row(vec![comment])])
                        .into_any_element(),
                    word_page::header_footer(&self.ribbon, cx),
                    self.quick_parts_group(cx),
                    word_signatures::insert_group(self, cx),
                    self.fields_group(cx),
                    word_ole::insert_group(self, cx),
                    word_equation::insert_group(self, cx),
                    word_characters::insert_group(cx),
                ]
            }
            RibbonTab::Design => self
                .design_groups(cx)
                .into_iter()
                .chain(self.page_background_groups(cx))
                .collect(),
            RibbonTab::Layout => vec![{
                let japanese = i18n::language() == i18n::Language::Japanese;
                let setup = self.document.page_setup();
                let preset = self.document.margin_preset(japanese);
                word_page::page_setup(&self.ribbon, &setup, preset, japanese, cx)
            }]
            .into_iter()
            .chain(self.page_setup_groups(cx))
            .chain([word_hyphenation::layout_group(self, cx)])
            .chain([word_manuscript::layout_group(cx)])
            .chain([self.layout_paragraph_group(cx)])
            // 配置, as Word has it here too, while a picture or shape is
            // selected.
            .chain(
                self.selected_format()
                    .map(|format| self.arrange_group(&format, cx)),
            )
            .collect(),
            RibbonTab::TableDesign => {
                let tabs = self.tables.tab_state(&self.document);
                word_table::design_groups(self.ribbon.popup, &tabs, &state, cx)
            }
            RibbonTab::TableLayout => {
                let tabs = self.tables.tab_state(&self.document);
                let (before, after) =
                    word_table::layout_groups(self.ribbon.popup, &tabs, &state, cx);
                before
                    .into_iter()
                    .chain(ribbon::table_tools(&self.ribbon, &state, cx))
                    .chain(after)
                    .collect()
            }
            RibbonTab::References => word_references::ribbon_groups(self, cx),
            RibbonTab::Draw => word_draw::ribbon_groups(self, cx),
            RibbonTab::Developer => self.developer_groups(cx),
            RibbonTab::Mailings => self.mailings_groups(cx),
            RibbonTab::Equation => word_equation::tab_groups(self, cx),
            RibbonTab::Review => {
                let mut groups = self.review_groups(cx);
                // 言語: 校正言語の設定 (`word_views`), after 文章校正, 音声 and
                // アクセシビリティ as in Word.
                let language = word_views::language::review_group(cx);
                groups.insert(3.min(groups.len()), language);
                groups
            }
            RibbonTab::HeaderFooter => self.story_groups(cx),
            RibbonTab::Outlining => word_views::outline::groups(self, cx),
            RibbonTab::View => word_views::view_tab(self, cx),
        }
    }

    /// 挿入's 図: 画像, 図形, テキスト ボックス, ワードアート, SmartArt, グラフ
    /// (`word_objects_ribbon`).
    fn picture_group(&mut self, cx: &mut Context<Self>) -> AnyElement {
        // 代替テキスト for the object selected (`word_review_tools`).
        let alt_text = self.selected_object.is_some().then(|| {
            word_review_tools::text_button(
                "alt-text",
                "alt.button",
                "alt.title",
                false,
                word_review_tools::ReviewAction::AltText,
                cx,
            )
        });
        div()
            .flex()
            .flex_none()
            .h_full()
            .children(self.insert_object_groups(cx))
            .children(alt_text)
            .into_any_element()
    }

    /// The ホーム tab's clipboard, which only the native app can paste into
    /// without asking.
    fn clipboard_group(&mut self, cx: &mut Context<Self>) -> AnyElement {
        Self::ribbon_group(
            t("doc.group.clipboard"),
            vec![Self::ribbon_row(vec![
                self.ribbon_button(
                    "paste",
                    t("doc.paste"),
                    t("doc.paste_title"),
                    false,
                    cx,
                    |view, cx| view.paste(cx),
                )
                .into_any_element(),
                word_characters::paste_options(&self.ribbon, cx),
                self.ribbon_button(
                    "cut",
                    t("doc.cut"),
                    t("doc.cut_title"),
                    false,
                    cx,
                    |view, cx| view.cut(cx),
                )
                .into_any_element(),
                self.ribbon_button(
                    "copy",
                    t("doc.copy"),
                    t("doc.copy_title"),
                    false,
                    cx,
                    |view, cx| view.copy(cx),
                )
                .into_any_element(),
                // One click paints once, a double-click until Escape.
                div()
                    .id("format-painter")
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .min_w(px(30.0))
                    .h(px(28.0))
                    .px_2()
                    .rounded_md()
                    .when(self.painter.is_some(), |button| {
                        button.bg(theme::selected())
                    })
                    .hover(|button| button.bg(theme::hovered()))
                    .cursor_pointer()
                    .tooltip(Tooltip::text(t("painter.title")))
                    .child(
                        gpui::svg()
                            .path("icons/paintbrush.svg")
                            .size_4()
                            .text_color(if self.painter.is_some() {
                                theme::accent()
                            } else {
                                theme::text()
                            }),
                    )
                    .on_click(cx.listener(|view, event: &gpui::ClickEvent, _window, cx| {
                        view.pick_up_format(event.click_count() >= 2, cx)
                    }))
                    .into_any_element(),
            ])],
        )
        .into_any_element()
    }

    /// The find bar, drawn above the pages while it is open.
    ///
    /// A caret bar after the focused field, because the field has no cursor of
    /// its own: without it there is no way to see which of the two fields the
    /// next keystroke goes into.
    fn find_bar_element(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let bar = self.find_bar.as_ref()?;
        let option = |id: &'static str, glyph: &'static str, title: &'static str, on: bool| {
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .min_w(px(28.0))
                .h(px(24.0))
                .px_1()
                .rounded_md()
                .cursor_pointer()
                .text_sm()
                .when(on, |button| {
                    button.bg(theme::selected()).text_color(theme::accent())
                })
                .when(!on, |button| button.text_color(theme::text_dim()))
                .hover(|button| button.bg(theme::hovered()))
                .tooltip(Tooltip::text(title))
                .child(glyph)
        };
        let match_case = option(
            "find-match-case",
            "Aa",
            t("doc.find.match_case"),
            bar.options.match_case,
        )
        .on_click(cx.listener(|view, _event, _window, cx| view.toggle_find_option(false, cx)));
        let whole_word = option(
            "find-whole-word",
            "ab|",
            t("doc.find.whole_word"),
            bar.options.whole_word,
        )
        .on_click(cx.listener(|view, _event, _window, cx| view.toggle_find_option(true, cx)));
        let field = |label: &str, value: &str, focused: bool| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py_1()
                .rounded_md()
                .bg(if focused {
                    theme::canvas()
                } else {
                    theme::panel()
                })
                .border_1()
                .border_color(if focused {
                    theme::accent()
                } else {
                    theme::border()
                })
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_faint())
                        .child(label.to_string()),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(theme::text())
                        .min_w(px(140.0))
                        .child(format!("{value}{}", if focused { "|" } else { "" })),
                )
        };

        Some(
            div()
                .flex()
                .items_center()
                .gap_3()
                .flex_none()
                .px_4()
                .py_2()
                .bg(theme::panel())
                .border_b_1()
                .border_color(theme::border())
                .child(field(
                    t("doc.find.query"),
                    &bar.query,
                    !bar.editing_replacement,
                ))
                .child(match_case)
                .child(whole_word)
                .child(field(
                    t("doc.find.replacement"),
                    &bar.replacement,
                    bar.editing_replacement,
                ))
                .child(
                    div().text_xs().text_color(theme::text_faint()).child(
                        self.find_status
                            .as_ref()
                            .map(|status| status.to_string())
                            .unwrap_or_else(|| "—".to_string()),
                    ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_faint())
                        .child(t("doc.find.keys")),
                ),
        )
    }

    /// The field a bar over the pages is taking typing into — a header's or
    /// a footer's — while one is open.
    fn text_bar(&self) -> Option<&jade_office_model::text::TextEdit> {
        if let Some(field) = word_table::alt_text_field(self) {
            return Some(field);
        }
        if let Some(field) = self.spin_text() {
            return Some(field);
        }
        if let Some(field) = self.printing.as_ref().and_then(|panel| panel.field()) {
            return Some(field);
        }
        if let Some(field) = self.mailings.field() {
            return Some(field);
        }
        if let Some(field) = self.controls.field() {
            return Some(field);
        }
        if let Some(field) = self.dialog.as_ref().and_then(|dialog| dialog.field()) {
            return Some(field);
        }
        if let Some(field) = self.characters.text_field() {
            return Some(field);
        }
        if let Some(dialog) = self.fields.dialog.as_ref() {
            return dialog.text();
        }
        if self.tools.dialog.is_some() {
            return self.dialog_field();
        }
        if let Some(field) = self.references.text_field() {
            return Some(field);
        }
        if let Some(field) = self.object_field() {
            return Some(field);
        }
        if let Some(field) = self.views.text_field() {
            return Some(field);
        }
        if let Some(field) = self.review.text_field() {
            return Some(field);
        }
        match (&self.comment_bar, &self.story_bar) {
            (Some(bar), _) => Some(&bar.text),
            (None, Some(bar)) => Some(&bar.text),
            (None, None) => None,
        }
    }

    fn text_bar_mut(&mut self) -> Option<&mut jade_office_model::text::TextEdit> {
        if word_table::alt_text_field(self).is_some() {
            return word_table::alt_text_field_mut(self);
        }
        if self.spin_text().is_some() {
            return self.spin_text_mut();
        }
        if self.printing.as_ref().is_some_and(|panel| panel.typing) {
            return self.printing.as_mut().and_then(|panel| panel.field_mut());
        }
        if self.mailings.is_open() {
            return self.mailings.field_mut();
        }
        if self.controls.is_open() {
            return self.controls.field_mut();
        }
        if self.dialog.is_some() {
            return self.dialog.as_mut().and_then(|dialog| dialog.field_mut());
        }
        if self.characters.is_open() {
            return self.characters.text_field_mut();
        }
        if self.fields.dialog.is_some() {
            return self
                .fields
                .dialog
                .as_mut()
                .and_then(|dialog| dialog.text_mut());
        }
        if self.tools.dialog.is_some() {
            return self.dialog_field_mut();
        }
        if self.references.is_open() || self.references.searching {
            return self.references.text_field_mut();
        }
        if self.object_field().is_some() {
            return self.object_field_mut();
        }
        if self.views.is_open() {
            return self.views.text_field_mut();
        }
        if self.review.is_open() {
            return self.review.text_field_mut();
        }
        match (&mut self.comment_bar, &mut self.story_bar) {
            (Some(bar), _) => Some(&mut bar.text),
            (None, Some(bar)) => Some(&mut bar.text),
            (None, None) => None,
        }
    }

    /// Keys the header and footer bar takes: Enter puts the text in, Escape
    /// leaves it as it was, Tab types the tab between Word's zones.
    fn handle_story_bar_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(bar) = self.story_bar.as_mut() else {
            return false;
        };
        if bar.text.marked.is_some() {
            return false;
        }
        match event.keystroke.key.as_str() {
            "escape" => self.story_bar = None,
            "enter" | "return" => {
                let Some(bar) = self.story_bar.take() else {
                    return false;
                };
                match self.document.set_story_text(bar.story, &bar.text.text) {
                    Ok(()) => {
                        self.dirty = true;
                        self.caret = self
                            .document
                            .place_caret(self.insert_at.0, self.insert_at.1);
                        self.rebuild_all_images();
                    }
                    Err(error) => self.table_status = Some(SharedString::from(error)),
                }
            }
            "tab" => bar.text.insert("\t"),
            "backspace" => bar.text.backspace(),
            "delete" => bar.text.delete(),
            "left" => bar.text.step(false),
            "right" => bar.text.step(true),
            "home" | "up" => bar.text.to_end(false),
            "end" | "down" => bar.text.to_end(true),
            _ => return false,
        }
        cx.notify();
        true
    }

    /// The header or footer bar, over the pages while it is open.
    fn story_bar_element(&self) -> Option<impl IntoElement> {
        let bar = self.story_bar.as_ref()?;
        let (before, after) = bar.text.split();
        Some(
            div()
                .flex()
                .items_center()
                .gap_3()
                .flex_none()
                .px_4()
                .py_2()
                .bg(theme::panel())
                .border_b_1()
                .border_color(theme::border())
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_faint())
                        .child(bar.label()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .min_w(px(320.0))
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .bg(theme::canvas())
                        .border_1()
                        .border_color(theme::accent())
                        .text_sm()
                        .text_color(theme::text())
                        // A tab shows as Word's zone mark.
                        .child(before.replace('\t', " ⇥ "))
                        .child(div().w(px(1.0)).h(px(16.0)).bg(theme::accent()))
                        .child(after.replace('\t', " ⇥ ")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme::text_faint())
                        .child(t("page.story_keys")),
                ),
        )
    }

    /// The text the platform's input handler is editing: the find bar's field
    /// while it is open, otherwise the paragraph the caret is in.
    fn focused_text(&self) -> String {
        if let Some(text) = self.text_bar() {
            return text.text.clone();
        }
        match self.find_bar.as_ref() {
            Some(bar) => bar.field().clone(),
            None => self.current_paragraph_text(),
        }
    }

    /// Applies a keystroke — or a composition — to the find bar's field.
    ///
    /// The same two entry points the document uses, so Japanese input works in
    /// the query as well: `mark` distinguishes a preedit from a commit.
    fn replace_in_find_bar(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        mark: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(bar) = self.find_bar.as_mut() else {
            return;
        };
        let field = bar.field().clone();
        let bytes = match range {
            Some(range) => utf16_to_byte(&field, range.start)..utf16_to_byte(&field, range.end),
            None => bar.marked.clone().unwrap_or(field.len()..field.len()),
        };
        let start = bytes.start.min(field.len());
        let end = bytes.end.clamp(start, field.len());
        let mut updated = String::with_capacity(field.len() + text.len());
        updated.push_str(&field[..start]);
        updated.push_str(text);
        updated.push_str(&field[end..]);
        *bar.field_mut() = updated;
        bar.marked = mark.then(|| start..start + text.len());
        self.sync_find_query(cx);
    }

    /// Opens the find bar, seeded with the selection if there is one.
    fn open_find_bar(&mut self, cx: &mut Context<Self>) {
        let mut bar = FindBar::default();
        if let Some(selected) = self.document.selected_text() {
            if !selected.trim().is_empty() {
                bar.query = selected;
            }
        }
        if bar.query.is_empty() {
            if let Some(query) = self.find_query.clone() {
                bar.query = query;
            }
        }
        self.find_query = (!bar.query.is_empty()).then(|| bar.query.clone());
        self.dialog = None;
        self.find_bar = Some(bar);
        self.update_find_count();
        cx.notify();
    }

    fn close_find_bar(&mut self, cx: &mut Context<Self>) {
        self.find_bar = None;
        cx.notify();
    }

    /// Keys the bar handles itself. Returns whether it took the keystroke.
    fn handle_find_bar_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let platform = event.keystroke.modifiers.platform;
        let shift = event.keystroke.modifiers.shift;
        let alt = event.keystroke.modifiers.alt;
        match event.keystroke.key.as_str() {
            "escape" => {
                self.close_find_bar(cx);
                true
            }
            // ⌥⌘C and ⌥⌘W: the bar's two options.
            "c" if platform && alt => {
                self.toggle_find_option(false, cx);
                true
            }
            "w" if platform && alt => {
                self.toggle_find_option(true, cx);
                true
            }
            "tab" => {
                if let Some(bar) = self.find_bar.as_mut() {
                    bar.editing_replacement = !bar.editing_replacement;
                    bar.marked = None;
                }
                cx.notify();
                true
            }
            // ⌘⏎ replaces every match, ⇧⏎ replaces the one that is selected,
            // and ⏎ on its own just walks to the next.
            "enter" | "return" if platform => {
                self.replace_all_matches(cx);
                true
            }
            "enter" | "return" if shift => {
                self.replace_current_match(cx);
                true
            }
            "enter" | "return" => {
                self.find_query = self.find_bar.as_ref().map(|bar| bar.query.clone());
                self.find_next(cx);
                true
            }
            "backspace" => {
                if let Some(bar) = self.find_bar.as_mut() {
                    bar.marked = None;
                    let field = bar.field_mut();
                    field.pop();
                }
                self.sync_find_query(cx);
                true
            }
            // Everything else — including ⌘Z and ⌘S — still belongs to the
            // document.
            _ => false,
        }
    }

    /// Turns 完全に一致する単語だけ (`whole_word`) or 大文字と小文字を区別する on
    /// or off; what the query matches is counted again.
    fn toggle_find_option(&mut self, whole_word: bool, cx: &mut Context<Self>) {
        if let Some(bar) = self.find_bar.as_mut() {
            if whole_word {
                bar.options.whole_word = !bar.options.whole_word;
            } else {
                bar.options.match_case = !bar.options.match_case;
            }
            bar.current = None;
        }
        self.update_find_count();
        cx.notify();
    }

    /// The bar's options, or Word's defaults with the bar closed.
    fn find_options(&self) -> FindOptions {
        self.find_bar
            .as_ref()
            .map(|bar| bar.options)
            .unwrap_or_default()
    }

    /// Puts what has been typed into the bar's query into effect.
    fn sync_find_query(&mut self, cx: &mut Context<Self>) {
        let Some(bar) = self.find_bar.as_mut() else {
            return;
        };
        bar.current = None;
        let bar = &*bar;
        self.find_query = (!bar.query.is_empty()).then(|| bar.query.clone());
        self.update_find_count();
        cx.notify();
    }

    /// Reports how many matches the current query has, without moving to one.
    ///
    /// Typing a query should say what it would find before Enter is pressed;
    /// jumping on every keystroke would drag the view around mid-word.
    fn update_find_count(&mut self) {
        let Some(query) = self.find_query.clone() else {
            self.find_status = None;
            return;
        };
        let count = self.document.find_all(&query, self.find_options()).len();
        self.find_status = Some(SharedString::from(if count == 0 {
            i18n::format("doc.find.none", &[("query", &query)])
        } else {
            i18n::format("doc.find.count", &[("query", &query), ("n", &count)])
        }));
    }

    /// Replaces the match the find has landed on, then moves to the next.
    ///
    /// From the menu with no bar open there is nothing to replace yet, so this
    /// opens it — on the replacement field, which is the one the command is
    /// about.
    fn replace_current_match(&mut self, cx: &mut Context<Self>) {
        if self.find_bar.is_none() {
            self.open_find_bar(cx);
            if let Some(bar) = self.find_bar.as_mut() {
                bar.editing_replacement = true;
            }
            return cx.notify();
        }
        let Some(bar) = self.find_bar.as_ref() else {
            return;
        };
        let (query, replacement) = (bar.query.clone(), bar.replacement.clone());
        if query.is_empty() {
            return;
        }
        // The match the last find landed on. Without one there is nothing to
        // replace yet, so find first.
        let Some(hit) = bar.current else {
            self.find_query = Some(query);
            return self.find_next(cx);
        };
        match self.document.replace_found(hit, &replacement) {
            Ok(after) => {
                self.insert_at = after;
                self.caret = self
                    .document
                    .place_caret(self.insert_at.0, self.insert_at.1);
                self.rebuild_after_edit();
                self.find_query = Some(query);
                self.find_next(cx);
            }
            Err(error) => eprintln!("replace failed: {error}"),
        }
    }

    /// Replaces every match, in one undo step.
    fn replace_all_matches(&mut self, cx: &mut Context<Self>) {
        if self.find_bar.is_none() {
            self.open_find_bar(cx);
            if let Some(bar) = self.find_bar.as_mut() {
                bar.editing_replacement = true;
            }
            return cx.notify();
        }
        let Some(bar) = self.find_bar.as_ref() else {
            return;
        };
        let (query, replacement) = (bar.query.clone(), bar.replacement.clone());
        if query.is_empty() {
            return;
        }
        let options = bar.options;
        match WordFind::replace_all(&mut self.document, &query, &replacement, options) {
            Ok(replaced) => {
                if let Some(bar) = self.find_bar.as_mut() {
                    bar.current = None;
                }
                // Replacing re-flows text onto other pages, so every page is
                // rebuilt rather than the one the caret is on.
                self.rebuild_after_edit();
                self.caret = self
                    .document
                    .place_caret(self.insert_at.0, self.insert_at.1);
                self.find_status = Some(SharedString::from(i18n::format(
                    "doc.find.replaced",
                    &[
                        ("query", &query),
                        ("replacement", &replacement),
                        ("n", &replaced),
                    ],
                )));
                cx.notify();
            }
            Err(error) => eprintln!("replace all failed: {error}"),
        }
    }

    /// Takes the selection as the search query and jumps to the next match.
    fn start_find(&mut self, cx: &mut Context<Self>) {
        if let Some(query) = self.document.selected_text() {
            if !query.trim().is_empty() {
                self.find_query = Some(query);
            }
        }
        self.find_next(cx);
    }

    /// Selects the first match after the caret, wrapping to the top.
    fn find_next(&mut self, cx: &mut Context<Self>) {
        let Some(query) = self.find_query.clone() else {
            return;
        };
        let hits = self.document.find_all(&query, self.find_options());
        if hits.is_empty() {
            self.find_status = Some(SharedString::from(i18n::format(
                "doc.find.none",
                &[("query", &query)],
            )));
            return cx.notify();
        }
        let (paragraph, offset) = self.insert_at;
        // Wrapping: the first hit strictly after the caret, else the first of
        // all. Strictly, so repeating does not land on the same match forever.
        let next = hits
            .iter()
            .find(|hit| hit.start() > (paragraph, offset))
            .copied()
            .unwrap_or(hits[0]);
        if let Some(bar) = self.find_bar.as_mut() {
            bar.current = Some(next);
        }
        let position = hits.iter().position(|hit| *hit == next).unwrap_or(0);
        self.find_status = Some(SharedString::from(i18n::format(
            "doc.find.position",
            &[
                ("query", &query),
                ("n", &(position + 1)),
                ("count", &hits.len()),
            ],
        )));

        let page = self.caret_page_1idx();
        if self.document.select(next.start(), next.end(), page).is_ok() {
            self.insert_at = next.end();
            // Where the caret is drawn, the selection kept: the replace acts
            // on the match, and a typed key on the selection.
            self.caret = self.document.place_caret(next.paragraph, next.end);
            let _ = self.document.select(next.start(), next.end(), page);
            if let Some(caret) = self.caret {
                let (page_of_hit, _) = self.document.page_and_offset(caret.document_y);
                self.scroll.scroll_to_item(page_of_hit);
                self.current_page = page_of_hit;
            }
            self.rebuild_all_images();
            cx.notify();
        }
    }

    // ---- the ribbon's commands ----------------------------------------------

    /// The formatting at the caret, read again only when the caret, the
    /// selection or the pages changed.
    fn format_state(&mut self) -> FormatState {
        let key = (self.insert_at, self.document.selection(), self.edits);
        match &self.format {
            Some((cached, state)) if *cached == key => state.clone(),
            _ => {
                let state = WordFormatting::format_state(&self.document);
                self.format = Some((key, state.clone()));
                state
            }
        }
    }

    /// 文字カウント for the status bar, as Word shows it: the document's
    /// words and characters, and the selection's out of them.
    fn word_count_status(&self) -> SharedString {
        use jade_office_model::word::count::grouped;
        use jade_office_model::word::WordCounting;
        let key = (self.insert_at, self.document.selection(), self.edits);
        if let Some((cached, status)) = self.word_count.borrow().as_ref() {
            if *cached == key {
                return status.clone();
            }
        }
        let document = self.document.document_count();
        let status: SharedString = match self.document.selection_count() {
            Some(selected) => i18n::format(
                "doc.word_count_selection",
                &[
                    ("selected_words", &grouped(selected.words)),
                    ("words", &grouped(document.words)),
                    ("selected_characters", &grouped(selected.characters)),
                    ("characters", &grouped(document.characters)),
                ],
            ),
            None => i18n::format(
                "doc.word_count",
                &[
                    ("words", &grouped(document.words)),
                    ("characters", &grouped(document.characters)),
                ],
            ),
        }
        .into();
        *self.word_count.borrow_mut() = Some((key, status.clone()));
        status
    }

    /// 書式のコピー: takes up the format at the caret or the selection, to
    /// paint onto what is selected next; `sticky` (a double-click on the
    /// brush) keeps it painting until Escape. A second click puts it down.
    fn pick_up_format(&mut self, sticky: bool, cx: &mut Context<Self>) {
        use jade_office_model::word::WordFormatPainter;
        if self.document.selection().is_none() {
            self.document
                .place_caret(self.insert_at.0, self.insert_at.1);
        }
        let copied = self.document.copy_format();
        self.copied_format = Some(copied.clone());
        self.painter = match &self.painter {
            // A double-click arrives as a single click first: it turns the
            // brush sticky rather than off.
            Some(_) if !sticky => None,
            _ => Some((copied, sticky)),
        };
        cx.notify();
    }

    /// Paints the format the brush holds — or, from ⌘⇧V, the one ⌘⇧C took
    /// up — onto the selection, or the word at the caret.
    fn paint_format(&mut self, from_shortcut: bool, cx: &mut Context<Self>) {
        use jade_office_model::word::WordFormatPainter;
        let copied = if from_shortcut {
            self.copied_format.clone()
        } else {
            self.painter.as_ref().map(|(copied, _)| copied.clone())
        };
        let Some(copied) = copied else {
            return;
        };
        if !from_shortcut && !self.painter.as_ref().is_some_and(|(_, sticky)| *sticky) {
            self.painter = None;
        }
        if self.document.selection().is_none() {
            self.document
                .place_caret(self.insert_at.0, self.insert_at.1);
        }
        match self.document.paste_format(&copied) {
            Ok(()) => {
                self.dirty = true;
                self.table_status = None;
                if self.document.selection().is_none() {
                    self.caret = self
                        .document
                        .place_caret(self.insert_at.0, self.insert_at.1);
                }
                self.rebuild_all_images();
            }
            Err(error) => self.table_status = Some(SharedString::from(error)),
        }
        cx.notify();
    }

    /// A ribbon control was clicked.
    fn ribbon_action(&mut self, action: Action, _window: &mut Window, cx: &mut Context<Self>) {
        self.prepare_for_editing(cx);
        self.run_ribbon(action, cx);
    }

    /// Runs a ribbon command — from a button, a list or a shortcut — through
    /// `jade-office-model`'s shared commands: formatting keeps the selection,
    /// so the next command acts on the same text; a table command that adds
    /// or removes cells moves the caret to where the command left it.
    fn run_ribbon(&mut self, action: Action, cx: &mut Context<Self>) {
        // A gallery entry previewed on the selection: kept by its click,
        // taken back by anything else.
        if word_views::mini::settle(self, &action, cx) {
            return;
        }
        // 閲覧: commands that would change the document do nothing.
        if word_views::modes::refuses(self, &action) {
            return;
        }
        // Several ranges selected: formatting goes on each.
        if word_views::select::run_on_ranges(self, &action, cx) {
            return;
        }
        if action.is_chrome() {
            match action {
                Action::Popup(popup) => self.ribbon.toggle(popup),
                Action::ClosePopup => self.ribbon.popup = None,
                Action::Grid(columns, rows) => self.ribbon.grid = (columns, rows),
                _ => {}
            }
            return cx.notify();
        }
        self.ribbon.popup = None;
        self.ribbon.remember_color(&action);
        // 均等割り付け on text inside a paragraph: 文字の均等割り付け.
        if matches!(action, Action::Align("distribute")) && self.open_fit_text_dialog(cx) {
            return;
        }
        if let Action::Page(command) = action {
            return self.page_action(command, cx);
        }
        // ホーム's size, colour and bold format the equation being edited.
        if self.equation.editor.is_some() {
            if let Some(format) = word_equation::home_format(&action) {
                return word_equation::format(self, format, cx);
            }
        }
        // Direct formatting a self-updating style takes in (自動的に更新する).
        let formats = matches!(
            action,
            Action::Toggle(_)
                | Action::FontFamilyName(_)
                | Action::FontSize(_)
                | Action::StepFontSize(_)
                | Action::FontColor(_)
                | Action::Align(_)
                | Action::LineSpacing(_)
                | Action::Indent(_)
                | Action::HangingIndent(_)
                | Action::RunEffect(_)
                | Action::Shading(_)
                | Action::ParagraphBorders(_)
        );
        if let Action::Word(command) = action {
            return self.run_tool(command, cx);
        }
        let document: &mut NativeDocument = &mut self.document;
        let done = match action {
            Action::Undo => return self.step_history(true, cx),
            Action::Redo => return self.step_history(false, cx),
            Action::SelectSimilar => return word_views::select::select_similar(self, cx),
            Action::Find => return self.open_find_bar(cx),
            Action::Replace => {
                self.open_find_bar(cx);
                if let Some(bar) = self.find_bar.as_mut() {
                    bar.editing_replacement = true;
                }
                return cx.notify();
            }
            Action::SelectAll => return self.select_document(cx),
            Action::ToggleFormattingMarks => return self.toggle_formatting_marks(cx),
            Action::InsertTable(rows, columns) => {
                let moved = WordFormatting::insert_table(document, rows, columns);
                return self.ribbon_moved(moved, cx);
            }
            Action::Table(command) if command.is_structural() => {
                let moved = document.table_command(command);
                return self.ribbon_moved(moved, cx);
            }
            Action::Table(command) => document.table_command(command).map(|_| ()),
            Action::Toggle(format) => document.toggle_format(format),
            Action::ClearFormatting => document.clear_formatting(),
            Action::FontSize(points) => WordFormatting::set_font_size(document, points),
            Action::StepFontSize(grow) => document.step_font_size(grow),
            Action::FontColor(color) => WordFormatting::set_font_color(document, &color),
            Action::Highlight(color) => document.set_highlight(color),
            Action::List(bullets) => document.toggle_list(bullets),
            Action::Indent(increase) => document.step_indent(increase),
            Action::HangingIndent(increase) => document.step_hanging_indent(increase),
            Action::RunEffect(effect) => {
                let current = WordFormatting::format_state(&*document).character;
                jade_office_model::word::font::WordCharacters::apply_run_format(
                    document,
                    effect.toggled(&current),
                )
            }
            Action::CycleCase => {
                jade_office_model::word::font::WordCharacters::cycle_case(document)
            }
            Action::Align(alignment) => WordFormatting::set_alignment(document, alignment),
            Action::LineSpacing(multiple) => WordFormatting::set_line_spacing(document, multiple),
            Action::Shading(color) => {
                WordFormatting::set_paragraph_shading(document, color.as_deref())
            }
            Action::ParagraphBorders(borders) => {
                WordFormatting::set_paragraph_borders(document, borders)
            }
            Action::Style(style_id) => {
                // A character or linked style from the gallery goes on as
                // Word puts it (word_styles).
                let done = match style_id.as_deref() {
                    Some(id) => {
                        jade_office_model::word::styles::WordStyles::apply_style(document, id)
                    }
                    None => WordFormatting::set_paragraph_style(document, None),
                };
                self.ribbon.read_styles(&self.document);
                done
            }
            Action::Page(command) => {
                let japanese = i18n::language() == i18n::Language::Japanese;
                WordPage::page_command(document, command, japanese)
            }
            Action::EditStory(story) => return self.edit_story_in_place(story, cx),
            Action::Story(story) => self.run_story_action(story, cx),
            Action::Setup(setup) => self.run_setup_action(setup, cx),
            Action::ParagraphDialog => return self.open_paragraph_dialog(cx),
            Action::Tables(action) => return self.table_action(action, cx),
            Action::FontFamilyName(name) => WordFormatting::set_font_family(document, &name),
            Action::Characters(action) => return word_characters::run(self, action, cx),
            Action::References(action) => return word_references::run(self, action, cx),
            Action::Object(action) => return self.run_object_action(action, cx),
            Action::Equation(action) => return word_equation::run(self, action, cx),
            Action::Views(action) => return word_views::run(self, action, cx),
            Action::Review(action) => return word_review_tools::run(self, action, cx),
            Action::Popup(_) | Action::ClosePopup | Action::Grid(..) | Action::Word(_) => Ok(()),
        };
        match done {
            Ok(()) => {
                self.dirty = true;
                self.table_status = None;
                if formats {
                    self.auto_update_style();
                }
                // A bare caret stays put in its paragraph, but the line it is
                // on may have moved; a selection hides the caret anyway.
                if self.document.selection().is_none() {
                    self.caret = self
                        .document
                        .place_caret(self.insert_at.0, self.insert_at.1);
                }
                self.rebuild_all_images();
            }
            Err(error) => self.table_status = Some(SharedString::from(error)),
        }
        cx.notify();
    }

    /// After a command that moved the caret: put it there, with no
    /// selection.
    fn ribbon_moved(&mut self, moved: Result<(usize, usize), String>, cx: &mut Context<Self>) {
        match moved {
            Ok(caret) => {
                self.table_status = None;
                self.selection_anchor = None;
                self.insert_at = caret;
                self.caret = self.document.place_caret(caret.0, caret.1);
                self.rebuild_after_edit();
            }
            Err(error) => self.table_status = Some(SharedString::from(error)),
        }
        cx.notify();
    }

    fn insert_blank_page(&mut self, cx: &mut Context<Self>) {
        if self.document.insert_blank_page().is_ok() {
            self.rebuild_after_edit();
            cx.notify();
        }
    }

    fn insert_table_of_contents(&mut self, cx: &mut Context<Self>) {
        if self.document.insert_table_of_contents().is_ok() {
            self.rebuild_after_edit();
            cx.notify();
        }
    }

    /// 目次の更新: the contents made again from the headings.
    fn update_table_of_contents(&mut self, cx: &mut Context<Self>) {
        match WordReferences::update_table_of_contents(&mut self.document) {
            Ok(()) => {
                self.table_status = None;
                self.caret = self
                    .document
                    .place_caret(self.insert_at.0, self.insert_at.1);
                self.rebuild_after_edit();
            }
            Err(error) => self.table_status = Some(SharedString::from(error)),
        }
        cx.notify();
    }

    fn toggle_formatting_marks(&mut self, cx: &mut Context<Self>) {
        let show = !self.document.formatting_marks();
        if self.document.set_formatting_marks(show).is_ok() {
            self.rebuild_all_images();
            cx.notify();
        }
    }

    /// Selects the whole document, the way ⌘A does everywhere else.
    fn select_document(&mut self, cx: &mut Context<Self>) {
        let paragraphs = self.document.paragraph_count();
        let Some(last) = paragraphs.checked_sub(1) else {
            return;
        };
        let end = self
            .document
            .caret_text(last)
            .map(|text| text.len())
            .unwrap_or(0);
        // Through the last page: the highlight is on every one of them.
        let page = self.document.page_count().max(1);
        if self.document.select((0, 0), (last, end), page).is_ok() {
            self.insert_at = (last, end);
            // Where the caret is drawn, without collapsing the selection onto
            // it: `place_caret` would, and ⌘A would select nothing.
            self.caret = self.document.position_rect(last, end);
            self.selection_anchor = None;
            // The highlight is painted by the renderer, and it now covers every
            // page rather than the one the caret is on.
            self.rebuild_all_images();
            cx.notify();
        }
    }

    /// Scrolls a page forwards or backwards.
    fn go_to_page(&mut self, delta: isize, cx: &mut Context<Self>) {
        let last = self.images.len().saturating_sub(1);
        let target = (self.current_page as isize + delta).clamp(0, last as isize) as usize;
        self.current_page = target;
        self.scroll.scroll_to_item(target);
        cx.notify();
    }

    fn select_paragraph(&mut self, cx: &mut Context<Self>) {
        let paragraph = self.insert_at.0;
        let Some(text) = self.document.caret_text(paragraph) else {
            return;
        };
        let page = self.caret_page_1idx();
        self.caret = self.document.place_caret(paragraph, text.len());
        if self
            .document
            .select((paragraph, 0), (paragraph, text.len()), page)
            .is_ok()
        {
            self.insert_at = (paragraph, text.len());
            self.refresh_caret_page_image();
            cx.notify();
        }
    }

    /// Selects the word around the caret, as a double-click does: a run of
    /// one script in Japanese (漢字, ひらがな, カタカナ), a word and the
    /// spaces after it in English (`word::selection::word_at`).
    /// Over a note's reference mark, Word shows the note's text beside the
    /// pointer; anywhere else the tip goes.
    fn hover_note(&mut self, page_index: usize, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        use jade_office_model::word::references::notes::WordNotes;
        let Some(Some(bounds)) = self.page_bounds.borrow().get(page_index).copied() else {
            return;
        };
        let zoom = f64::from(self.zoom);
        let local_x = f64::from(event.position.x - bounds.origin.x) / zoom;
        let local_y = f64::from(event.position.y - bounds.origin.y) / zoom;
        let document_y = self.document.document_y(page_index, local_y);
        let tip = self
            .document
            .position_at(local_x, document_y)
            .and_then(|at| self.document.note_tip(at, (local_x, document_y)))
            .map(|text| (text, event.position));
        if tip.as_ref().map(|(text, _)| text) != self.note_tip.as_ref().map(|(text, _)| text) {
            self.note_tip = tip;
            cx.notify();
        }
    }

    /// The note's text by the pointer, as Word's ScreenTip shows it.
    fn note_tip_overlay(&self) -> Option<AnyElement> {
        let (text, position) = self.note_tip.clone()?;
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(position + point(px(12.0), px(16.0)))
                    .snap_to_window_with_margin(px(8.0))
                    .child(
                        div()
                            .max_w(px(360.0))
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(theme::border())
                            .bg(theme::panel())
                            .text_color(theme::text())
                            .text_xs()
                            .shadow_md()
                            .children(text.lines().map(|line| div().child(line.to_string()))),
                    ),
            )
            .with_priority(3)
            .into_any_element(),
        )
    }

    /// A double-click on a note's mark: on its reference, the caret goes to
    /// the note's text; on the number in front of a note, back to its
    /// reference. Returns whether it went.
    fn note_mark_jump(
        &mut self,
        page_index: usize,
        event: &MouseDownEvent,
        cx: &mut Context<Self>,
    ) -> bool {
        use jade_office_model::word::references::notes::WordNotes;
        let Some(Some(bounds)) = self.page_bounds.borrow().get(page_index).copied() else {
            return false;
        };
        let zoom = f64::from(self.zoom);
        let local_x = f64::from(event.position.x - bounds.origin.x) / zoom;
        let local_y = f64::from(event.position.y - bounds.origin.y) / zoom;
        let document_y = self.document.document_y(page_index, local_y);
        let Some(target) = self
            .document
            .note_mark_jump(self.insert_at, (local_x, document_y))
        else {
            return false;
        };
        self.selection_anchor = None;
        // Scrolled to: the note's other end may be off screen.
        self.reveal(target, target, cx);
        true
    }

    fn select_word_at_caret(&mut self, cx: &mut Context<Self>) {
        let (paragraph, offset) = self.insert_at;
        let Some(text) = self.document.caret_text(paragraph) else {
            return;
        };
        let (start, end) = jade_office_model::word::selection::word_at(&text, offset);
        if start == end {
            return;
        }
        let page = self.caret_page_1idx();
        self.caret = self.document.place_caret(paragraph, end);
        if self
            .document
            .select((paragraph, start), (paragraph, end), page)
            .is_ok()
        {
            self.insert_at = (paragraph, end);
            self.refresh_caret_page_image();
            cx.notify();
        }
    }

    /// The selection's text onto the clipboard, and its formatting beside it
    /// for a paste in this app that finds that text still there.
    fn copy(&mut self, cx: &mut Context<Self>) {
        self.copy_selection(cx);
    }

    fn copy_selection(&mut self, cx: &mut Context<Self>) -> bool {
        word_views::paste::note_copy(self);
        if word_views::select::copy(self, cx) {
            return false;
        }
        let clip = WordClipboard::copy_rich(&self.document);
        let copied_grid = clip.as_ref().is_some_and(|clip| !clip.tables.is_empty());
        let Some(text) = self.document.selected_text().or_else(|| {
            clip.as_ref()
                .filter(|clip| !clip.tables.is_empty())
                .map(|clip| clip.plain_text())
        }) else {
            return false;
        };
        RICH_CLIP.with(|kept| *kept.borrow_mut() = clip);
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        copied_grid
    }

    fn cut(&mut self, cx: &mut Context<Self>) {
        let copied_grid = self.copy_selection(cx);
        if word_views::modes::read_only(self) {
            return;
        }
        if self.refuse_locked_edit(cx) {
            return;
        }
        let page = self.caret_page_1idx();
        let cut = WordFormatting::cut_selected_whole_table(&mut self.document, copied_grid)
            .unwrap_or_else(|| self.document.replace_selection("", page));
        if let Ok(caret) = cut {
            self.insert_at = caret;
            self.caret = self.document.place_caret(caret.0, caret.1);
            self.rebuild_after_edit();
            cx.notify();
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if word_views::modes::read_only(self) {
            return;
        }
        if self.refuse_locked_edit(cx) {
            return;
        }
        // A picture on the clipboard goes in as a picture (`word_objects`).
        if self.paste_picture(cx) {
            return;
        }
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        // Copied here, and still what the clipboard holds: with its formatting.
        let clip = RICH_CLIP.with(|kept| kept.borrow().clone());
        // 貼り付けの既定 (Word のオプション → 編集).
        let rich = clip.as_ref().is_some_and(|clip| clip.matches(&text));
        if word_views::paste::default_paste(self, rich, cx) {
            return;
        }
        if let Some(clip) = clip.filter(|clip| clip.matches(&text)) {
            return self.paste_rich(&clip, cx);
        }
        // Newlines become paragraph breaks, which is what they were when the
        // text was copied out of a document.
        let mut lines = text.split('\n');
        let Some(first) = lines.next() else { return };
        let page = self.caret_page_1idx();

        // A paste replaces the selection, exactly as typing does.
        if self.document.selection().is_some() {
            match self.document.replace_selection(first, page) {
                Ok(caret) => self.insert_at = caret,
                Err(error) => return eprintln!("paste failed: {error}"),
            }
        } else {
            let (paragraph, offset) = self.insert_at;
            match self.document.insert_text(paragraph, offset, first, page) {
                Ok(_) => self.insert_at = (paragraph, offset + first.len()),
                Err(error) => return eprintln!("paste failed: {error}"),
            }
        }

        for line in lines {
            let (paragraph, offset) = self.insert_at;
            if self
                .document
                .insert_paragraph_break(paragraph, offset)
                .is_err()
            {
                break;
            }
            self.insert_at = (self.document.paragraph_after_split(paragraph), 0);
            if !line.is_empty() {
                let (paragraph, offset) = self.insert_at;
                if self
                    .document
                    .insert_text(paragraph, offset, line, page)
                    .is_ok()
                {
                    self.insert_at = (paragraph, offset + line.len());
                }
            }
        }

        self.caret = self
            .document
            .place_caret(self.insert_at.0, self.insert_at.1);
        self.rebuild_after_edit();
        cx.notify();
    }

    /// A paste that keeps the formatting, as one undo step.
    fn paste_rich(&mut self, clip: &RichClip, cx: &mut Context<Self>) {
        if self.document.selection().is_none() {
            self.document
                .place_caret(self.insert_at.0, self.insert_at.1);
        }
        match WordClipboard::paste_rich(&mut self.document, clip) {
            Ok(caret) => {
                self.selection_anchor = None;
                self.insert_at = caret;
                self.caret = self.document.place_caret(caret.0, caret.1);
                self.rebuild_after_edit();
                cx.notify();
            }
            Err(error) => eprintln!("paste failed: {error}"),
        }
    }

    /// 挿入 → 画像: asks for a picture and puts it in at the caret.
    fn prompt_for_picture(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(SharedString::from(t("picture.insert"))),
        });
        cx.spawn(async move |view, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.first() else {
                return;
            };
            match std::fs::read(path) {
                Ok(bytes) => {
                    view.update(cx, |view, cx| view.insert_picture(bytes, cx))
                        .ok();
                }
                Err(error) => eprintln!("{}: {error}", path.display()),
            }
        })
        .detach();
    }

    fn insert_picture(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        self.document
            .place_caret(self.insert_at.0, self.insert_at.1);
        match WordPicture::insert_picture(&mut self.document, bytes) {
            Ok(()) => {
                self.table_status = None;
                // The caret goes after the picture, as in Word.
                if let Some(range) =
                    jade_office_model::word::WordSession::selection_range(&self.document)
                {
                    self.insert_at = (range.focus.paragraph, range.focus.offset);
                }
                self.caret = self
                    .document
                    .place_caret(self.insert_at.0, self.insert_at.1);
                self.rebuild_after_edit();
            }
            Err(error) => self.table_status = Some(SharedString::from(error)),
        }
        cx.notify();
    }

    /// Undo or redo, then repaint everything: history can move content onto
    /// pages this window is not looking at.
    fn step_history(&mut self, backwards: bool, cx: &mut Context<Self>) {
        let result = if backwards {
            self.document.undo()
        } else {
            self.document.redo()
        };
        match result {
            Ok(Some(caret)) => {
                self.insert_at = caret;
                self.caret = self.document.place_caret(caret.0, caret.1);
                self.rebuild_after_edit();
                word_equation::after_history(self);
                cx.notify();
            }
            // Nothing on the stack: not an error, just nothing to do.
            Ok(None) => {}
            Err(error) => eprintln!("history failed: {error}"),
        }
    }

    /// Saves over the document that was opened, in its format, as Word
    /// does; a new one asks where to go first (`word_files`).
    fn save(&mut self, cx: &mut Context<Self>) {
        self.save_file(cx);
    }

    /// Asks where to save, then saves there in the format its name says.
    fn save_as(&mut self, cx: &mut Context<Self>) {
        self.save_file_as(cx);
    }

    /// Where a save prompt starts: the document's folder, or for a new
    /// one, Documents.
    fn save_directory(&self) -> PathBuf {
        let source = PathBuf::from(self.path.to_string());
        match source.parent() {
            Some(parent) if !self.untitled && !parent.as_os_str().is_empty() => parent.into(),
            _ => autorecover::settings()
                .save_folder
                .filter(|folder| folder.is_dir())
                .or_else(|| {
                    std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Documents"))
                })
                .filter(|documents| documents.is_dir())
                .unwrap_or_else(|| PathBuf::from(".")),
        }
    }

    /// ファイル → PDF として書き出す: asks where, then writes the pages as
    /// the editor paints them, their text searchable.
    fn export_pdf(&mut self, cx: &mut Context<Self>) {
        // The PDF is the body's pages: an open header or footer goes in first.
        if let Err(error) = self.close_story_editing() {
            self.table_status = Some(SharedString::from(error));
        }
        let source = PathBuf::from(self.path.to_string());
        let suggested = format!(
            "{}.pdf",
            source
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| "document".to_string())
        );
        let prompt = cx.prompt_for_new_path(&self.save_directory(), Some(&suggested));
        cx.spawn(async move |view, cx| {
            let Ok(Ok(Some(path))) = prompt.await else {
                return;
            };
            view.update(cx, |view, cx| view.write_pdf_to(&path, cx))
                .ok();
        })
        .detach();
    }

    /// Asks how the PDF is made (tagged for accessibility, or as the
    /// screen shows it), then writes it (`word_files`).
    fn write_pdf_to(&mut self, target: &std::path::Path, cx: &mut Context<Self>) {
        self.ask_pdf_options(target.to_path_buf(), cx);
    }

    pub(crate) fn write_pdf_with(
        &mut self,
        target: &std::path::Path,
        options: jade_docx_native_render::PdfExportOptions,
        cx: &mut Context<Self>,
    ) {
        let written = self
            .document
            .export_pdf_with_options(options)
            .and_then(|pdf| std::fs::write(target, pdf).map_err(|error| error.to_string()));
        match written {
            Ok(()) => {
                self.saved_to = Some(SharedString::from(crate::shell::file_name(target)));
                cx.notify();
            }
            Err(error) => eprintln!("PDF export failed: {error}"),
        }
    }

    /// Extends the selection to the caret, anchored where it was before the
    /// last extension.
    ///
    /// Shift-arrow keeps the anchor still and moves the focus, which is why the
    /// anchor is remembered rather than recomputed from the selection each
    /// time — recomputing it would let the anchor drift as the focus moves.
    fn extend_selection_to_caret(&mut self, anchor: (usize, usize), cx: &mut Context<Self>) {
        let page = self.caret_page_1idx();
        if anchor == self.insert_at {
            return;
        }
        if self.document.select(anchor, self.insert_at, page).is_ok() {
            self.selection_anchor = Some(anchor);
            self.refresh_caret_page_image();
            cx.notify();
        }
    }

    /// Moves the caret one character along, across paragraph ends.
    fn step_caret(&mut self, direction: i32, cx: &mut Context<Self>) {
        let next = self.character_step(self.insert_at, direction > 0);
        if next != self.insert_at {
            self.jump_to(next, cx);
        }
    }

    /// Moves the caret a line up or down, by asking what is at the caret's x on
    /// the neighbouring line. Layout owns where lines are; this does not guess.
    fn step_line(&mut self, direction: f64, cx: &mut Context<Self>) {
        let Some(caret) = self.caret else { return };
        let probe_y = caret.document_y + caret.height * (0.5 + direction);
        if let Some(position) = self.document.position_at(caret.x, probe_y) {
            self.insert_at = position;
            self.caret = self.place_caret_near(position, probe_y);
            cx.notify();
        }
    }

    /// Places the caret at `position`, drawn on whichever of its lines is
    /// nearer `document_y`: a wrapped line's first position is also the last
    /// of the line above, and the point it came from says which is meant.
    fn place_caret_near(&mut self, position: (usize, usize), document_y: f64) -> Option<CaretRect> {
        let mut nearest: Option<(CaretAffinity, f64)> = None;
        for affinity in [CaretAffinity::Upstream, CaretAffinity::Downstream] {
            if let Some(rect) = self
                .document
                .place_caret_with_affinity(position.0, position.1, affinity)
            {
                let distance = (rect.document_y + rect.height / 2.0 - document_y).abs();
                if nearest.is_none_or(|(_, best)| distance < best) {
                    nearest = Some((affinity, distance));
                }
            }
        }
        let affinity = nearest.map_or(CaretAffinity::Upstream, |(affinity, _)| affinity);
        self.document
            .place_caret_with_affinity(position.0, position.1, affinity)
    }

    /// Shared tail of an edit: record the timing, move the caret, refresh the
    /// page image.
    fn after_edit(
        &mut self,
        result: Result<Duration, String>,
        caret_at: (usize, usize),
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(elapsed) => {
                self.dirty = true;
                self.last_repaint = Some(elapsed);
                self.insert_at = caret_at;
                self.caret = self.document.place_caret(caret_at.0, caret_at.1);
                self.refresh_caret_page_image();
                cx.notify();
            }
            Err(error) => eprintln!("edit failed: {error}"),
        }
    }

    /// [`Self::rebuild_all_images`] after a change to the document's content,
    /// which leaves it unsaved.
    fn rebuild_after_edit(&mut self) {
        self.dirty = true;
        self.rebuild_all_images();
    }

    /// Re-reads every page. Needed after a re-flow, where a later page's
    /// content may have moved even though the edit was on an earlier one.
    /// Draws only the pages around the view when an edit re-flows the whole
    /// document, and the rest once editing pauses.
    ///
    /// A paragraph split, a join or an undo near the start of a long document
    /// moves every page after it; drawing and re-reading them all took over
    /// half a second a key in a 151-page document. The pages in view are
    /// drawn at once, so what is on screen is never out of date; the others
    /// keep their old pixels until [`Self::paint_stale_pages_later`] gets to
    /// them, a pass at a time.
    fn paint_pages_in_view(&mut self, cx: &mut Context<Self>) {
        let pages = self.document.page_count();
        if pages == 0 {
            return;
        }
        let caret = self.caret_page_1idx().saturating_sub(1);
        let window = |page: usize| {
            page.saturating_sub(PAINT_WINDOW_BEFORE)..(page + PAINT_WINDOW_AFTER + 1).min(pages)
        };
        let in_view = window(self.current_page);
        // The caret's page too, when it is near: the next edit repaints from it.
        let around = window(caret);
        let paint_window = if around.start <= in_view.end && in_view.start <= around.end {
            in_view.start.min(around.start)..in_view.end.max(around.end)
        } else {
            in_view.clone()
        };
        self.document.set_paint_window(Some(paint_window));
        if !self.document.has_stale_pages() {
            return;
        }
        match self.document.paint_stale_pages(in_view.clone()) {
            Ok(true) => {
                for index in in_view {
                    self.set_page_image(index);
                }
            }
            Ok(false) => {}
            Err(error) => eprintln!("painting pages in view: {error}"),
        }
        self.paint_stale_pages_later(cx);
    }

    /// Builds the round-trip tree the open left out of the first paint, and
    /// reads again what the open read without it: the headings saved
    /// collapsed, whether there are any content controls, the pages shown.
    /// After the first frame, and at the top of key, mouse and ribbon
    /// dispatch for anything that comes sooner; nothing once built.
    pub(crate) fn prepare_for_editing(&mut self, cx: &mut Context<Self>) {
        // Once, whatever built the tree: an edit from the menu bar or a
        // dropped file may have built it before any of this ran.
        if self.prepared {
            return;
        }
        if let Err(error) = self.document.ensure_main_roundtrip_xml() {
            if !self.prepare_failed {
                self.prepare_failed = true;
                eprintln!("preparing the document for editing: {error}");
            }
            return;
        }
        // The headings are the main document's; a story open over it waits.
        if self.document.is_story_open() {
            return;
        }
        self.prepared = true;
        self.controls.forget();
        // Headings saved 既定で折りたたみ: read from the tree, so the open
        // found none. Unless the reader has collapsed some since.
        use jade_office_model::word::references::navigation::WordNavigation;
        let collapsed = if self.references.collapsed.is_empty() {
            self.document.collapsed_by_default()
        } else {
            Default::default()
        };
        if collapsed.is_empty() {
            // Laid out again with the tree, the pages in the window drawn
            // again.
            for index in 0..self.images.len() {
                if !self.document.is_page_stale(index) {
                    self.set_page_image(index);
                }
            }
        } else {
            let blocks = self.document.hidden_by_collapse(&collapsed);
            if let Err(error) = self.document.set_collapsed_blocks(blocks) {
                eprintln!("collapsing headings saved collapsed: {error}");
            }
            self.references.collapsed = collapsed;
            // Collapsed, the document has fewer pages: every image again,
            // and none for the pages it no longer has.
            self.rebuild_all_images();
        }
        self.paint_stale_pages_later(cx);
        cx.notify();
    }

    /// Once editing has paused, draws the stale pages a pass at a time.
    fn paint_stale_pages_later(&mut self, cx: &mut Context<Self>) {
        if self.stale_painter.is_some() || !self.document.has_stale_pages() {
            return;
        }
        self.stale_painter = Some(cx.spawn(async move |view, cx| loop {
            let edits = view.update(cx, |view, _| view.edits).ok();
            cx.background_executor().timer(STALE_PAINT_DELAY).await;
            let more = view.update(cx, |view, cx| {
                // Still editing: the next pause, then.
                if Some(view.edits) != edits {
                    return true;
                }
                let Some(first) =
                    (0..view.document.page_count()).find(|&page| view.document.is_page_stale(page))
                else {
                    return false;
                };
                let pass = first..first + STALE_PAGES_PER_PASS;
                if let Err(error) = view.document.paint_stale_pages(pass.clone()) {
                    eprintln!("painting stale pages: {error}");
                    return false;
                }
                let shown = view.images.len();
                for index in pass.start..pass.end.min(shown) {
                    view.set_page_image(index);
                }
                cx.notify();
                view.document.has_stale_pages()
            });
            if !matches!(more, Ok(true)) {
                let _ = view.update(cx, |view, _| view.stale_painter = None);
                break;
            }
        }));
    }

    /// Draws every stale page now, for whatever reads all of them: printing.
    pub(crate) fn paint_all_stale_pages(&mut self) {
        if !self.document.has_stale_pages() {
            return;
        }
        match self.document.paint_stale_pages(0..usize::MAX) {
            Ok(_) => {
                for index in 0..self.document.page_count() {
                    self.set_page_image(index);
                }
            }
            Err(error) => eprintln!("painting stale pages: {error}"),
        }
    }

    fn rebuild_all_images(&mut self) {
        // Headings collapsed in the body follow edits that move them.
        word_references::refresh_collapsed(self);
        self.edits += 1;
        self.dump_page_if_asked();
        let pages = self.document.page_count();
        for index in 0..pages {
            self.set_page_image(index);
        }
        // A document that has shrunk leaves images for pages that are no longer
        // there; they still hold their place in the atlas.
        if self.images.len() > pages {
            let dropped: Vec<_> = self.images.drain(pages..).collect();
            self.image_generations.truncate(pages);
            self.retired_images.extend(dropped);
        }
        self.refresh_master_boxes();
    }

    /// The text position under a window-coordinate point on `page_index`.
    fn position_at_window_point(
        &self,
        page_index: usize,
        position: gpui::Point<Pixels>,
    ) -> Option<(usize, usize)> {
        let bounds = self.page_bounds.borrow().get(page_index).copied()??;
        // Divided by the zoom: the page is drawn scaled, so a point on screen
        // is that many document pixels in. Without this, clicks land further
        // and further from the pointer the more you zoom.
        let zoom = f64::from(self.zoom);
        let local_x = f64::from(position.x - bounds.origin.x) / zoom;
        let local_y = f64::from(position.y - bounds.origin.y) / zoom;
        // Through the document's own mapping rather than page height times
        // index: the renderer leaves a gap between pages, so the height alone
        // is right on page 1 and drifts by one gap per page after it.
        let document_y = self.document.document_y(page_index, local_y);
        self.document.position_at(local_x, document_y)
    }

    /// Extends the selection from the drag anchor to the pointer.
    fn drag_to(&mut self, page_index: usize, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.ink_drag(page_index, event, cx) {
            return;
        }
        if self.table_mouse_drag(page_index, event, cx) {
            return;
        }
        if self.objects.panels.wrap_drag.is_some() {
            let bounds = self.page_bounds.borrow().get(page_index).copied();
            if let Some(Some(bounds)) = bounds {
                let zoom = f64::from(self.zoom);
                let point = (
                    f64::from(event.position.x - bounds.origin.x) / zoom,
                    f64::from(event.position.y - bounds.origin.y) / zoom,
                );
                self.drag_wrap_point(point);
                cx.notify();
            }
            return;
        }
        if self.drag_object(page_index, event, cx) {
            return;
        }
        if word_views::select::drag(self, page_index, event, cx) {
            return;
        }
        let Some(anchor) = self.drag_anchor else {
            return;
        };
        let Some(focus) = self.position_at_window_point(page_index, event.position) else {
            return;
        };
        if focus == anchor {
            // Collapsed: a click that has not moved yet is a caret, not an
            // empty selection, and painting a highlight for it flickers.
            return;
        }
        let page = self.caret_page_1idx();
        // The caret first: placing it collapses the selection, so the
        // selection goes on after it.
        self.caret = self.document.place_caret(focus.0, focus.1);
        if self.document.select(anchor, focus, page).is_ok() {
            self.insert_at = focus;
            self.refresh_caret_page_image();
            cx.notify();
        }
    }

    /// Turns a click into an insertion point.
    fn click_page(&mut self, page_index: usize, event: &MouseDownEvent, cx: &mut Context<Self>) {
        self.log_call(|_| format!("click page {page_index}"));
        self.views.mini = false;
        // A click in the pages takes the keyboard back from the pane's
        // search box.
        self.references.searching = false;
        let Some(Some(bounds)) = self.page_bounds.borrow().get(page_index).copied() else {
            return;
        };
        let zoom = f64::from(self.zoom);
        let local_x = f64::from(event.position.x - bounds.origin.x) / zoom;
        let local_y = f64::from(event.position.y - bounds.origin.y) / zoom;
        // With a pen, the eraser or the lasso in hand, the press draws
        // (`word_draw`).
        if self.ink_press(page_index, (local_x, local_y), cx) {
            self.drag_anchor = None;
            return;
        }
        // A double-click in the top or bottom margin opens the header or
        // footer there; an open one takes clicks only inside it.
        if self.story_click(page_index, local_y, event.click_count, cx) {
            return;
        }

        // Through the document's own mapping rather than page height times
        // index: the renderer leaves a gap between pages, so the height alone
        // is right on page 1 and drifts by one gap per page after it.
        let document_y = self.document.document_y(page_index, local_y);

        // A picture is on top of the text, so a click inside one is a grab on
        // the picture, as is a click on the selected one's handles or wrap
        // points; with a shape tool picked, a press starts drawing
        // (`word_objects`). Falling through would put the caret behind it and
        // let a drag select the text underneath instead.
        if self.press_wrap_point(page_index, (local_x, local_y))
            || self.press_object(
                page_index,
                (local_x, local_y),
                document_y,
                event.modifiers.shift,
                event.click_count,
                cx,
            )
        {
            self.drag_anchor = None;
            return;
        }

        // ⌘-click follows a link, as Word does.
        if event.modifiers.platform && self.follow_link_at(local_x, document_y, cx) {
            return;
        }
        if word_equation::click(self, page_index, local_x, local_y, cx) {
            return;
        }
        // A selection dragged elsewhere, ⌥ for a block, ⌘ for another range.
        if word_views::select::mouse_down(self, local_x, document_y, event, cx) {
            return;
        }
        if self.table_mouse_down(page_index, local_x, document_y, event, cx) {
            return;
        }
        if let Some(position) = self.document.position_at(local_x, document_y) {
            self.insert_at = position;
            self.current_page = page_index;
            self.drag_anchor = Some(position);
            // A click starts a new selection; the keyboard anchor from any
            // earlier shift-arrow run is no longer where the user means.
            self.selection_anchor = None;
            self.caret = self.place_caret_near(position, document_y);
            self.refresh_caret_page_image();
            if event.click_count == 1 && !event.modifiers.shift {
                self.click_control(position, page_index, cx);
            }
            cx.notify();
        }
    }

    /// One page in the page list: a thumbnail of the page itself, the way
    /// Word's navigation pane shows pages, with its number beside it.
    fn sidebar_row(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement {
        const THUMBNAIL_WIDTH: f32 = 112.0;
        let selected = index == self.current_page;
        let (page_width, page_height) = self.document.page_box(index);
        let height = THUMBNAIL_WIDTH * (page_height / page_width.max(1.0)) as f32;
        div()
            .id(("page", index))
            .flex()
            .gap_2()
            .px_1()
            .py_1()
            .rounded_md()
            .hover(|row| row.bg(theme::hovered()))
            .cursor_pointer()
            .child(
                div()
                    .w(px(16.0))
                    .text_xs()
                    .text_color(if selected {
                        theme::accent()
                    } else {
                        theme::text_faint()
                    })
                    .child(format!("{}", index + 1)),
            )
            .child(
                div()
                    .w(px(THUMBNAIL_WIDTH))
                    .h(px(height))
                    .flex_none()
                    .overflow_hidden()
                    .rounded_sm()
                    .bg(theme::paper())
                    .border_2()
                    .border_color(if selected {
                        theme::accent()
                    } else {
                        theme::border()
                    })
                    .children(
                        self.images
                            .get(index)
                            .cloned()
                            .map(|image| img(image).size_full()),
                    ),
            )
            .on_click(cx.listener(move |view, _event, _window, cx| {
                view.current_page = index;
                view.scroll.scroll_to_item(index);
                cx.notify();
            }))
    }

    /// The caret, as an overlay pinned over the page it falls on.
    ///
    /// Drawn here rather than painted into the page so moving it costs nothing:
    /// the document bitmap is untouched, which is also what will let it blink.
    fn caret_overlay(&self, page_index: usize) -> Option<impl IntoElement> {
        // Inside an equation its own caret is drawn (`word_equation`).
        if self.equation.editor.is_some() {
            return None;
        }
        let caret = self.caret?;
        let zoom = self.zoom;
        let (page_of_caret, local_y) = self.document.page_and_offset(caret.document_y);
        if page_of_caret != page_index {
            return None;
        }
        Some(
            div()
                .absolute()
                .left(px(caret.x as f32 * zoom))
                .top(px(local_y as f32 * zoom))
                .w(px((caret.width.max(1.5) as f32 * zoom).max(1.0)))
                .h(px(caret.height as f32 * zoom))
                .bg(theme::caret()),
        )
    }

    fn info_row(label: &str, value: String) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(theme::text_faint())
                    .child(label.to_string()),
            )
            .child(div().text_sm().text_color(theme::text_dim()).child(value))
    }
}

/// UTF-16 offsets are what the platform IME speaks; the document is bytes.
///
/// Both are offsets into the *same* paragraph text, so the conversion is a
/// scan rather than anything structural — but it has to happen at every
/// boundary, because a Japanese character is one UTF-16 unit and three bytes.
pub(crate) fn utf16_to_byte(text: &str, utf16_offset: usize) -> usize {
    let mut utf16 = 0;
    for (byte, ch) in text.char_indices() {
        if utf16 >= utf16_offset {
            return byte;
        }
        utf16 += ch.len_utf16();
    }
    text.len()
}

pub(crate) fn byte_to_utf16(text: &str, byte_offset: usize) -> usize {
    // Clamped to a character boundary rather than trusting the caller. A byte
    // offset that came from a different paragraph lands mid-character here, and
    // slicing on it panics inside a callback the platform cannot unwind
    // through — the process dies rather than the input being ignored.
    let mut end = byte_offset.min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].chars().map(char::len_utf16).sum()
}

/// The text the IME is editing: the paragraph the caret is in.
///
/// A composition never spans a paragraph, and a paragraph is what an edit
/// command addresses, so it is the natural window to expose.
impl DocumentView {
    fn current_paragraph_text(&self) -> String {
        jade_office_model::word::editable_paragraph_text(
            self.document.word_document(),
            self.insert_at.0,
        )
        .unwrap_or_default()
    }

    /// Replaces `range` (bytes, in the current paragraph) with `text`, leaving
    /// the caret after it.
    fn replace_bytes(&mut self, range: Range<usize>, text: &str, cx: &mut Context<Self>) {
        if self.refuse_locked_edit(cx) {
            return;
        }
        self.log_call(|view| {
            format!(
                "replace_bytes paragraph {} range {:?} text {text:?} bound {} marked {:?} selection {:?}",
                view.insert_at.0,
                range,
                view.caret_page_1idx(),
                view.marked,
                view.document.selection(),
            )
        });
        // A selection is what the next character replaces — the same rule
        // backspace already followed. Inserting at the caret instead left the
        // selected text on the page with the new character beside it.
        //
        // Not while a composition is running: there the marked range is what
        // the IME is replacing, and the selection it started from is already
        // gone.
        // Over a content control's placeholder, or a form field's.
        if self.marked.is_none() && self.type_over_control(text, cx) {
            return;
        }
        if self.marked.is_none() && self.document.selection().is_some() {
            let page = self.caret_page_1idx();
            match self.document.replace_selection(text, page) {
                Ok(caret) => {
                    self.insert_at = caret;
                    self.caret = self.document.place_caret(caret.0, caret.1);
                    self.selection_anchor = None;
                    self.typed += text.chars().count();
                    // A selection can span paragraphs, and replacing one pulls
                    // the tail up: every page below can move.
                    self.rebuild_after_edit();
                    cx.notify();
                }
                Err(error) => eprintln!("edit failed: {error}"),
            }
            return;
        }

        let paragraph = self.insert_at.0;
        let page = self.caret_page_1idx();
        let result = if range.is_empty() {
            self.document
                .insert_text(paragraph, range.start, text, page)
        } else {
            self.document
                .replace_range(paragraph, range.start, range.end, text, page)
        };
        match result {
            Ok(elapsed) => {
                self.dirty = true;
                self.last_repaint = Some(elapsed);
                self.typed += text.chars().count();
                self.insert_at = (paragraph, range.start + text.len());
                self.caret = self
                    .document
                    .place_caret(self.insert_at.0, self.insert_at.1);
                self.refresh_caret_page_image();
                cx.notify();
            }
            Err(error) => eprintln!("edit failed: {error}"),
        }
    }
}

impl EntityInputHandler for DocumentView {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let text = self.focused_text();
        let start = utf16_to_byte(&text, range.start);
        let end = utf16_to_byte(&text, range.end).max(start);
        *adjusted = Some(byte_to_utf16(&text, start)..byte_to_utf16(&text, end));
        Some(text.get(start..end)?.to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let text = self.focused_text();
        if let Some(field) = self.text_bar() {
            let caret = byte_to_utf16(&text, field.caret());
            return Some(UTF16Selection {
                range: caret..caret,
                reversed: false,
            });
        }
        // The bar has no caret model: typing appends, so the insertion point is
        // the end of the field.
        let caret = match self.find_bar.as_ref() {
            Some(_) => byte_to_utf16(&text, text.len()),
            None => byte_to_utf16(&text, self.insert_at.1),
        };
        // Collapsed: there is no selection model yet, only a caret.
        Some(UTF16Selection {
            range: caret..caret,
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        if let Some(field) = self.text_bar() {
            let marked = field.marked.clone()?;
            return Some(
                byte_to_utf16(&field.text, marked.start)..byte_to_utf16(&field.text, marked.end),
            );
        }
        let marked = match self.find_bar.as_ref() {
            Some(bar) => bar.marked.clone()?,
            None => self.marked.clone()?,
        };
        let text = self.focused_text();
        Some(byte_to_utf16(&text, marked.start)..byte_to_utf16(&text, marked.end))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        if let Some(field) = self.text_bar_mut() {
            field.marked = None;
            return;
        }
        if let Some(bar) = self.find_bar.as_mut() {
            bar.marked = None;
            return;
        }
        // Only the mark is dropped. The text stays: the platform sends this
        // when a composition ends, and what is on the page is the committed
        // result.
        self.marked = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare_for_editing(cx);
        // A dialog is modal: only its spin box takes typing.
        if self.page_dialog.is_some() && self.spin_text().is_none() {
            return;
        }
        // 閲覧: typing changes nothing.
        if word_views::modes::read_only(self)
            && self.text_bar().is_none()
            && self.find_bar.is_none()
        {
            return;
        }
        if let Some(field) = self.text_bar_mut() {
            field.replace(range, text, false);
            // The dialog's size fields keep the proportions.
            self.dialog_typed();
            self.review.typed();
            return cx.notify();
        }
        if self.find_bar.is_some() {
            self.replace_in_find_bar(range, text, false, cx);
            return;
        }
        if self.equation.editor.is_some() {
            self.marked = None;
            word_equation::type_text(self, text, cx);
            return;
        }
        // No range means "replace the composition", and no composition means
        // "insert at the caret".
        let bytes = match range {
            Some(range) => {
                let paragraph_text = self.current_paragraph_text();
                utf16_to_byte(&paragraph_text, range.start)
                    ..utf16_to_byte(&paragraph_text, range.end)
            }
            None => self
                .marked
                .clone()
                .unwrap_or(self.insert_at.1..self.insert_at.1),
        };
        // 上書き入力: what follows the caret goes as the text comes.
        let bytes = word_views::input::overtype_range(self, bytes, text);
        self.marked = None;
        self.replace_bytes(bytes, text, cx);
        // オートコレクト and 入力オートフォーマット.
        word_views::input::after_typing(self, text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        _new_selected_range: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.prepare_for_editing(cx);
        if self.page_dialog.is_some() && self.spin_text().is_none() {
            return;
        }
        if word_views::modes::read_only(self)
            && self.text_bar().is_none()
            && self.find_bar.is_none()
        {
            return;
        }
        if let Some(field) = self.text_bar_mut() {
            field.replace(range, new_text, true);
            return cx.notify();
        }
        if self.find_bar.is_some() {
            self.replace_in_find_bar(range, new_text, true, cx);
            return;
        }
        let bytes = match range {
            Some(range) => {
                let paragraph_text = self.current_paragraph_text();
                utf16_to_byte(&paragraph_text, range.start)
                    ..utf16_to_byte(&paragraph_text, range.end)
            }
            None => self
                .marked
                .clone()
                .unwrap_or(self.insert_at.1..self.insert_at.1),
        };
        // A composition started over a placeholder replaces it.
        if self.marked.is_none() && self.type_over_control(new_text, cx) {
            let end = self.insert_at.1;
            self.marked = Some(end.saturating_sub(new_text.len())..end);
            return;
        }
        let start = bytes.start;
        self.replace_bytes(bytes, new_text, cx);
        // The preedit is now in the document, and this is the range the next
        // keystroke of the same composition will replace.
        self.marked = Some(start..start + new_text.len());
    }

    fn bounds_for_range(
        &mut self,
        _range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        // Where the candidate window goes. The caret rectangle is already the
        // right answer; it only has to be moved into window coordinates.
        let caret = self.caret?;
        let (page, local_y) = self.document.page_and_offset(caret.document_y);
        let origin = self
            .page_bounds
            .borrow()
            .get(page)
            .copied()
            .flatten()?
            .origin;
        let _ = element_bounds;
        // Scaled like the caret overlay, or the candidate window drifts from
        // the text it belongs to as soon as the view is zoomed.
        let zoom = self.zoom;
        Some(Bounds {
            origin: point(
                origin.x + px(caret.x as f32 * zoom),
                origin.y + px(local_y as f32 * zoom),
            ),
            size: size(
                px(caret.width as f32 * zoom),
                px(caret.height as f32 * zoom),
            ),
        })
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let bounds = self.page_bounds.borrow();
        let (page, origin) = bounds
            .iter()
            .enumerate()
            .find_map(|(index, b)| b.map(|b| (index, b)))
            .map(|(index, b)| (index, b.origin))?;
        drop(bounds);
        let zoom = f64::from(self.zoom);
        let local_x = f64::from(point.x - origin.x) / zoom;
        let document_y = self
            .document
            .document_y(page, f64::from(point.y - origin.y) / zoom);
        let (paragraph, offset) = self.document.position_at(local_x, document_y)?;
        // The IME's offsets are into the paragraph it is editing. A point in a
        // different paragraph has no index in that text, and answering with one
        // anyway is how a byte offset from elsewhere ends up mid-character.
        if paragraph != self.insert_at.0 {
            return None;
        }
        let text = self.current_paragraph_text();
        Some(byte_to_utf16(&text, offset))
    }
}

impl Focusable for DocumentView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl editor::Editor for DocumentView {
    fn status_items(&self) -> Vec<SharedString> {
        let mut items = vec![SharedString::from(i18n::format(
            "doc.position",
            &[
                ("current", &(self.current_page + 1)),
                ("count", &self.images.len()),
            ],
        ))];
        items.push(self.word_count_status());
        if self.painter.is_some() {
            items.push(i18n::text("painter.armed").into());
        }
        let comments = self.document.comment_count();
        if comments > 0 {
            items.push(i18n::format("doc.comments", &[("n", &comments)]).into());
        }
        if self.document.is_tracking_changes() {
            items.push(i18n::text("doc.tracking").into());
        }
        items.extend(word_views::status_items(self));
        items
    }

    fn zoom(&self) -> f32 {
        self.zoom
    }

    fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        self.zoom = editor::clamp_zoom(zoom);
        cx.notify();
    }

    fn title_badge(&self) -> Option<SharedString> {
        self.compatibility_badge()
    }

    fn is_dirty(&self) -> bool {
        self.dirty
    }

    fn autosave(&self) -> Option<bool> {
        Some(self.versions.auto.on)
    }

    fn toggle_autosave(&mut self, cx: &mut Context<Self>) {
        word_versions::toggle(self, cx);
    }

    /// The page's width fitted to the space beside the page list.
    fn zoom_to_fit(&mut self, cx: &mut Context<Self>) {
        const PAGE_LIST_WIDTH: f32 = 168.0;
        const PAGE_GUTTER: f32 = 64.0;
        let available = cx
            .try_global::<workspace::EditorArea>()
            .map(|area| area.0)
            .unwrap_or(1000.0)
            - PAGE_LIST_WIDTH
            - PAGE_GUTTER
            - if self.show_inspector { 260.0 } else { 0.0 };
        let (page_width, _) = self.document.layout_page_size();
        self.set_zoom(available / page_width.max(1.0) as f32, cx);
    }
}

impl Render for DocumentView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        screen_reader::update(self, window);
        // The one place with a window to hand. Textures replaced since the last
        // frame are released here rather than at the edit that replaced them.
        for image in self.retired_images.drain(..) {
            window.drop_image(image).ok();
        }
        // The open drew the first pages without the round-trip tree; it is
        // built once this frame is up, whatever is left to paint.
        if !self.prepare_scheduled {
            self.prepare_scheduled = true;
            cx.on_next_frame(window, |view, _window, cx| view.prepare_for_editing(cx));
        }
        // Checked per frame because a window can move to a screen of another
        // density at any time. Only a change costs anything: a full repaint at
        // the new density, whose old textures are retired on the next frame.
        let scale_factor = window.scale_factor();
        if scale_factor != self.raster_scale {
            self.raster_scale = scale_factor;
            match self.document.set_raster_scale(f64::from(scale_factor)) {
                Ok(true) => self.rebuild_all_images(),
                Ok(false) => {}
                Err(err) => eprintln!("raster scale {scale_factor}: {err}"),
            }
        }
        let dark_pages = theme::dark_pages();
        if dark_pages != self.dark_pages {
            self.dark_pages = dark_pages;
            match self.document.set_dark_paper(dark_pages) {
                Ok(true) => self.rebuild_all_images(),
                Ok(false) => {}
                Err(err) => eprintln!("dark pages {dark_pages}: {err}"),
            }
        }

        // A zoom fit (1 ページ, ページ幅…) follows the window.
        word_views::before_render(self, window, cx);
        let page_count = self.images.len();
        // Recomputed each frame: gpui does not notify on scroll, and this is
        // cheap next to laying the frame out.
        self.current_page = self.page_from_scroll();
        self.paint_pages_in_view(cx);
        // The rendered page box, which is the document's rather than whatever
        // the shell asked for at open.
        let (page_width, page_height) = {
            let (w, h) = self.document.layout_page_size();
            (w as f32, h as f32)
        };
        let zoom = self.zoom;
        // The pages centre on the widest: a landscape section's.
        let centre_pages = word_views::centres_on_widest(&self.views);
        let widest_page = (0..self.images.len())
            .map(|index| self.document.page_box(index).0 as f32 * zoom)
            .fold(page_width * zoom, f32::max);
        let comments_pane = self.show_comments.then(|| self.comments_pane(cx));
        word_proofing::start_once(self, cx);
        let proofing_pane = word_proofing::pane(self, cx);
        let accessibility_pane = word_accessibility::pane(self, cx);
        let inspect_pane = word_inspect::pane(self, cx);
        let signatures_pane = word_signatures::pane(self, cx);
        let thesaurus_pane = word_thesaurus::pane(self, cx);
        let reveal_pane = word_reveal::pane(self, cx);
        let revisions_pane = word_revisions::pane(self, cx);
        let versions_pane = word_versions::pane(self, cx);
        let restrict_pane = word_protection::pane(self, cx);
        let read_only_bar = word_protection::banner(self, cx);
        let read_aloud_bar = word_read_aloud::bar(self, cx);
        let immersive = word_immersive::overlay(self, window, cx);
        let proofing_menu = word_proofing::menu(self, cx);
        let page_cursor = word_table::cursor_style(&self.tables);
        let table_dialog = self.table_dialog_element(cx);
        let dialog = word_characters::overlay(self, window, cx)
            .or_else(|| word_review_tools::overlay(self, window, cx));
        let fields_dialog = self.fields_dialog_element(cx);
        let styles_pane = self.styles_pane(cx);
        let ruler = self.horizontal_ruler(cx);
        let tool_dialog = self.tool_dialog_element(cx);
        let reference_dialog = word_references::overlay(self, window, cx);
        let views_dialog = word_views::overlay(self, cx);
        let mini_toolbar = word_views::mini::toolbar(self, cx);
        let context_menu = word_views::context::overlay(self, cx);
        let navigation = word_references::navigation_pane(self, cx);
        let marks = word_references::bookmark_marks(self);
        // The object tools' panes and dialogs (`word_objects_panels`).
        let object_panes = self.object_panes(cx);
        let object_dialogs = self.object_dialogs(cx);
        // The 開発 and 差し込み文書 tabs' dialogs.
        let controls_dialog = self.controls_dialog(window, cx);
        let mailings_dialog = self.mailings_dialog(window, cx);
        // A file dialog and the 印刷 panel (`word_files`, `word_print`).
        let file_dialog = word_files::overlay(self, window, cx);
        let print_panel = word_print::overlay(self, window, cx);
        word_views::on_actions(word_references::on_actions(div().id("root"), cx), cx)
            // Before any key, click or shortcut reaches the document: the
            // round-trip tree, should the first frame not have been enough.
            .capture_key_down(
                cx.listener(|view, _: &KeyDownEvent, _window, cx| view.prepare_for_editing(cx)),
            )
            .capture_any_mouse_down(
                cx.listener(|view, _: &MouseDownEvent, _window, cx| view.prepare_for_editing(cx)),
            )
            .relative()
            .track_focus(&self.focus)
            // What the shortcuts in `key_bindings` are scoped to, so they fire
            // only while a document has the keyboard.
            .key_context("Document")
            .on_action(cx.listener(|view, _: &Save, _window, cx| view.save(cx)))
            .on_action(cx.listener(|view, _: &SaveAs, _window, cx| view.save_as(cx)))
            .on_action(
                cx.listener(|view, _: &word_files::SavePreferences, _window, cx| {
                    view.open_save_preferences(cx)
                }),
            )
            .on_action(
                cx.listener(|view, _: &word_files::SaveCopy, _window, cx| view.save_copy(cx)),
            )
            .on_action(
                cx.listener(|view, _: &word_versions::VersionHistory, _window, cx| {
                    word_versions::toggle_pane(view, cx)
                }),
            )
            .on_action(
                cx.listener(|view, _: &word_ole::InsertObject, _window, cx| {
                    word_ole::open_dialog(view, cx)
                }),
            )
            .on_action(
                cx.listener(|view, _: &word_compat::CheckCompatibility, _window, cx| {
                    view.open_compatibility_checker(None, cx)
                }),
            )
            .on_action(
                cx.listener(|view, _: &word_compat::ConvertDocument, _window, cx| {
                    view.convert_document(cx)
                }),
            )
            .on_action(cx.listener(
                |view, _: &word_templates::TemplatesAndAddIns, _window, cx| {
                    view.open_templates_dialog(cx)
                },
            ))
            .on_action(cx.listener(
                |view, _: &word_save_options::CompressPictures, _window, cx| {
                    view.open_compress_dialog(cx)
                },
            ))
            .on_action(
                cx.listener(|view, _: &word_files::SaveAsTemplate, _window, cx| {
                    view.save_as_template(cx)
                }),
            )
            .on_action(cx.listener(|view, _: &Print, _window, cx| view.open_print_panel(cx)))
            .on_action(cx.listener(|view, _: &ExportPdf, _window, cx| view.export_pdf(cx)))
            .on_action(cx.listener(|view, _: &Undo, _window, cx| view.step_history(true, cx)))
            .on_action(cx.listener(|view, _: &Redo, _window, cx| view.step_history(false, cx)))
            .on_action(cx.listener(|view, _: &Cut, _window, cx| view.cut(cx)))
            .on_action(cx.listener(|view, _: &Copy, _window, cx| view.copy(cx)))
            .on_action(cx.listener(|view, _: &Paste, _window, cx| view.paste(cx)))
            .on_action(cx.listener(|view, _: &SelectAll, _window, cx| view.select_document(cx)))
            .on_action(cx.listener(|view, _: &ToggleFormattingMarks, _window, cx| {
                view.toggle_formatting_marks(cx)
            }))
            .on_action(
                cx.listener(|view, _: &SelectParagraph, _window, cx| view.select_paragraph(cx)),
            )
            .on_action(cx.listener(|view, _: &NextPage, _window, cx| view.go_to_page(1, cx)))
            .on_action(cx.listener(|view, _: &PreviousPage, _window, cx| view.go_to_page(-1, cx)))
            .on_action(cx.listener(|view, _: &FindAndReplace, _window, cx| view.open_find_bar(cx)))
            .on_action(cx.listener(|view, _: &FindSelection, _window, cx| view.start_find(cx)))
            .on_action(cx.listener(|view, _: &FindNext, _window, cx| view.find_next(cx)))
            .on_action(cx.listener(|view, _: &Replace, _window, cx| view.replace_current_match(cx)))
            .on_action(
                cx.listener(|view, _: &ReplaceAll, _window, cx| view.replace_all_matches(cx)),
            )
            .on_action(cx.listener(|view, _: &Bold, _window, cx| {
                view.run_ribbon(Action::Toggle(CharacterFormat::Bold), cx)
            }))
            .on_action(cx.listener(|view, _: &Italic, _window, cx| {
                view.run_ribbon(Action::Toggle(CharacterFormat::Italic), cx)
            }))
            .on_action(cx.listener(|view, _: &Underline, _window, cx| {
                view.run_ribbon(Action::Toggle(CharacterFormat::Underline), cx)
            }))
            .on_action(cx.listener(|view, _: &AlignLeft, _window, cx| {
                view.run_ribbon(Action::Align("left"), cx)
            }))
            .on_action(cx.listener(|view, _: &AlignCenter, _window, cx| {
                view.run_ribbon(Action::Align("center"), cx)
            }))
            .on_action(cx.listener(|view, _: &AlignRight, _window, cx| {
                view.run_ribbon(Action::Align("right"), cx)
            }))
            .on_action(cx.listener(|view, _: &AlignJustify, _window, cx| {
                view.run_ribbon(Action::Align("both"), cx)
            }))
            .on_action(
                cx.listener(|view, _: &Bullets, _window, cx| {
                    view.run_ribbon(Action::List(true), cx)
                }),
            )
            .on_action(cx.listener(|view, _: &Subscript, _window, cx| {
                view.run_ribbon(Action::Toggle(CharacterFormat::Subscript), cx)
            }))
            .on_action(cx.listener(|view, _: &Superscript, _window, cx| {
                view.run_ribbon(Action::Toggle(CharacterFormat::Superscript), cx)
            }))
            .on_action(cx.listener(|view, _: &InsertPageBreak, _window, cx| {
                view.run_ribbon(
                    Action::Setup(word_page_setup::SetupAction::Break(
                        jade_office_model::word::page_setup::PageBreak::Page,
                    )),
                    cx,
                )
            }))
            .on_action(cx.listener(|view, _: &InsertColumnBreak, _window, cx| {
                view.run_ribbon(
                    Action::Setup(word_page_setup::SetupAction::Break(
                        jade_office_model::word::page_setup::PageBreak::Column,
                    )),
                    cx,
                )
            }))
            .on_action(cx.listener(|view, _: &FontSizeDialog, _window, cx| {
                word_characters::open_font_dialog(view, cx)
            }))
            .on_action(cx.listener(|view, _: &GrowFont, _window, cx| {
                view.run_ribbon(Action::StepFontSize(true), cx)
            }))
            .on_action(cx.listener(|view, _: &ShrinkFont, _window, cx| {
                view.run_ribbon(Action::StepFontSize(false), cx)
            }))
            .on_action(cx.listener(|view, _: &SmallCaps, _window, cx| {
                view.run_ribbon(Action::RunEffect(RunEffect::SmallCaps), cx)
            }))
            .on_action(cx.listener(|view, _: &AllCaps, _window, cx| {
                view.run_ribbon(Action::RunEffect(RunEffect::AllCaps), cx)
            }))
            .on_action(cx.listener(|view, _: &DoubleUnderline, _window, cx| {
                view.run_ribbon(Action::RunEffect(RunEffect::DoubleUnderline), cx)
            }))
            .on_action(cx.listener(|view, _: &WordUnderline, _window, cx| {
                view.run_ribbon(Action::RunEffect(RunEffect::WordUnderline), cx)
            }))
            .on_action(cx.listener(|view, _: &HiddenText, _window, cx| {
                view.run_ribbon(Action::RunEffect(RunEffect::Hidden), cx)
            }))
            .on_action(cx.listener(|view, _: &SingleSpacing, _window, cx| {
                view.run_ribbon(Action::LineSpacing(1.0), cx)
            }))
            .on_action(cx.listener(|view, _: &OneAndHalfSpacing, _window, cx| {
                view.run_ribbon(Action::LineSpacing(1.5), cx)
            }))
            .on_action(cx.listener(|view, _: &DoubleSpacing, _window, cx| {
                view.run_ribbon(Action::LineSpacing(2.0), cx)
            }))
            .on_action(cx.listener(|view, _: &HangingIndent, _window, cx| {
                view.run_ribbon(Action::HangingIndent(true), cx)
            }))
            .on_action(cx.listener(|view, _: &ReduceHangingIndent, _window, cx| {
                view.run_ribbon(Action::HangingIndent(false), cx)
            }))
            .on_action(
                cx.listener(|view, _: &ClearCharacterFormatting, _window, cx| {
                    view.run_ribbon(Action::ClearFormatting, cx)
                }),
            )
            .on_action(cx.listener(|view, _: &ApplyNormalStyle, _window, cx| {
                view.run_ribbon(Action::Style(Some("Normal".to_string())), cx)
            }))
            .on_action(cx.listener(|view, _: &ApplyHeading1, _window, cx| {
                view.run_ribbon(Action::Style(Some("Heading1".to_string())), cx)
            }))
            .on_action(cx.listener(|view, _: &ApplyHeading2, _window, cx| {
                view.run_ribbon(Action::Style(Some("Heading2".to_string())), cx)
            }))
            .on_action(cx.listener(|view, _: &ApplyHeading3, _window, cx| {
                view.run_ribbon(Action::Style(Some("Heading3".to_string())), cx)
            }))
            .on_action(cx.listener(|view, _: &Strikethrough, _window, cx| {
                view.run_ribbon(Action::Toggle(CharacterFormat::Strikethrough), cx)
            }))
            .on_action(cx.listener(|view, _: &AlignDistribute, _window, cx| {
                view.run_ribbon(Action::Align("distribute"), cx)
            }))
            .on_action(cx.listener(|view, _: &CycleCase, _window, cx| {
                view.run_ribbon(Action::CycleCase, cx)
            }))
            .on_action(cx.listener(|view, _: &IndentMore, _window, cx| {
                view.run_ribbon(Action::Indent(true), cx)
            }))
            .on_action(cx.listener(|view, _: &IndentLess, _window, cx| {
                view.run_ribbon(Action::Indent(false), cx)
            }))
            .on_action(cx.listener(|view, _: &InsertTableRow, _window, cx| {
                view.run_ribbon(Action::Table(TableCommand::InsertRowBelow), cx)
            }))
            .on_action(cx.listener(|view, _: &DeleteTableRow, _window, cx| {
                view.run_ribbon(Action::Table(TableCommand::DeleteRow), cx)
            }))
            .on_action(cx.listener(|view, _: &AddComment, _window, cx| view.add_comment(cx)))
            .on_action(cx.listener(|view, _: &FocusRibbon, window, cx| {
                keyboard_access::toggle_ribbon_focus(view, window, cx)
            }))
            .on_action(cx.listener(|view, _: &SpellingAndGrammar, _window, cx| {
                word_proofing::open_pane(view, cx)
            }))
            .on_action(cx.listener(|view, _: &UserInformation, _window, cx| {
                word_review_tools::run(view, word_review_tools::ReviewAction::UserInfo, cx)
            }))
            .on_action(
                cx.listener(|view, _: &InsertHyperlink, _window, cx| view.open_link_dialog(cx)),
            )
            .on_action(
                cx.listener(|view, _: &CopyFormat, _window, cx| view.pick_up_format(false, cx)),
            )
            .on_action(
                cx.listener(|view, _: &PasteFormat, _window, cx| view.paint_format(true, cx)),
            )
            .on_action(
                cx.listener(|view, _: &ParagraphFormat, _window, cx| {
                    view.open_paragraph_dialog(cx)
                }),
            )
            .on_action(cx.listener(|view, _: &InsertFootnote, _window, cx| {
                view.open_note_dialog(NoteKind::Footnote, cx)
            }))
            .on_action(cx.listener(|view, _: &InsertEndnote, _window, cx| {
                view.open_note_dialog(NoteKind::Endnote, cx)
            }))
            .on_action(
                cx.listener(|view, _: &ToggleChangeTracking, _window, cx| view.toggle_tracking(cx)),
            )
            .on_action(cx.listener(|view, _: &FontDialog, _window, cx| {
                word_characters::open_font_dialog(view, cx)
            }))
            .on_action(cx.listener(|view, _: &TypographyDialog, _window, cx| {
                word_characters::open_typography(view, cx)
            }))
            .on_action(cx.listener(|view, _: &InsertSymbol, _window, cx| {
                word_characters::open_symbols(view, cx)
            }))
            .on_action(cx.listener(|view, _: &InsertDateTime, _window, cx| {
                word_characters::open_date_time(view, cx)
            }))
            .on_action(cx.listener(|view, _: &PasteSpecial, _window, cx| {
                word_characters::open_paste_special(view, cx)
            }))
            .on_action(cx.listener(|view, _: &PasteMatchFormatting, _window, cx| {
                word_characters::paste_with(
                    view,
                    jade_office_model::word::clipboard::PasteMode::MergeFormatting,
                    cx,
                )
            }))
            .on_action(
                cx.listener(|view, _: &InsertField, _window, cx| view.open_field_dialog(None, cx)),
            )
            .on_action(
                cx.listener(|view, _: &EditField, _window, cx| view.open_edit_field_dialog(cx)),
            )
            .on_action(cx.listener(|view, _: &UpdateFields, _window, cx| view.update_fields(cx)))
            .on_action(cx.listener(|view, _: &ToggleFieldCodes, _window, cx| {
                view.toggle_all_field_codes(cx)
            }))
            .on_action(cx.listener(|view, _: &ToggleFieldCode, _window, cx| {
                view.toggle_selected_field_codes(cx)
            }))
            .on_action(cx.listener(|view, _: &LockFields, _window, cx| view.lock_fields(true, cx)))
            .on_action(
                cx.listener(|view, _: &UnlockFields, _window, cx| view.lock_fields(false, cx)),
            )
            .on_action(cx.listener(|view, _: &UnlinkFields, _window, cx| view.unlink_fields(cx)))
            .on_action(cx.listener(|view, _: &DocumentProperties, _window, cx| {
                view.open_properties_dialog(cx)
            }))
            .on_action(cx.listener(|view, _: &ToggleInspector, _window, cx| {
                view.show_inspector = !view.show_inspector;
                cx.notify();
            }))
            .on_key_down(cx.listener(|view, event: &KeyDownEvent, window, cx| {
                // Escape leaves フォーカス.
                if view.views.focus && event.keystroke.key == "escape" {
                    return word_views::modes::toggle_focus(view, window, cx);
                }
                view.handle_key(event, cx);
            }))
            .flex()
            .size_full()
            .bg(theme::window())
            // gpui's default is `.SystemUIFont`, which carries no Japanese at
            // all, so every label in this shell would be blank. Found with
            // `JADE_FONT_PROBE=1`, which reports each character's advance in a
            // family — the only way to see this without a screen.
            .font_family(UI_FONT_FAMILY)
            .text_color(theme::text())
            // ---- the navigation pane, while it is open ----------------------
            .children(navigation)
            // ---- canvas: the ribbon, the find bar, then the pages ----------
            .child(
                div()
                    .flex()
                    .flex_col()
                    .size_full()
                    // Narrower than the ribbon's groups when the window is:
                    // they scroll, rather than pushing the panes beside the
                    // pages out of the window.
                    .min_w_0()
                    // フォーカス and 閲覧モード: no ribbon.
                    .children(
                        (!word_views::layout::hides_chrome(self)).then(|| self.ribbon(window, cx)),
                    )
                    .children(word_views::layout::read_bar(self, cx))
                    .children(self.dialog_element(cx))
                    .children(read_only_bar)
                    .children(self.comment_bar_element())
                    .children(self.story_bar_element())
                    .children(self.find_bar_element(cx))
                    .children(ruler)
                    // 分割: a second pane of the same pages.
                    .children(word_views::split::pane(self, cx))
                    .children(read_aloud_bar)
                    .child(
                        // Laid out as the view has them: one under another,
                        // several across, side by side (`word_views`).
                        word_views::arrange_pages(div().id("pages"), &self.views)
                            // A double-click between pages hides the white
                            // space, or shows it again.
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|view, event: &MouseDownEvent, _window, cx| {
                                    word_views::white_space_click(
                                        view,
                                        event.position,
                                        event.click_count,
                                        cx,
                                    );
                                }),
                            )
                            // Tracked so the sidebar can jump to a page.
                            .track_scroll(&self.scroll)
                            .children(self.images.iter().enumerate().map(|(index, page)| {
                                let bounds_store = Rc::clone(&self.page_bounds);
                                let entity = cx.entity();
                                let crop = word_views::page_crop(self, index);
                                let surface = word_views::frame_page(
                                    div().id(("page-surface", index)).relative().flex_none(),
                                    &self.views,
                                    crop,
                                    zoom,
                                )
                                .cursor(page_cursor)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(
                                        move |view, event: &MouseDownEvent, _window, cx| {
                                            // ⌃-click is a right-click on a Mac.
                                            if event.modifiers.control {
                                                word_views::context::open(view, index, event, cx);
                                                return;
                                            }
                                            view.click_page(index, event, cx);
                                            // A double-click takes the word,
                                            // a triple-click the paragraph; on
                                            // an object it is the object's.
                                            let on_object = view.objects.drag.is_some()
                                                || view.objects.sketch.is_some();
                                            if on_object {
                                            } else if event.click_count == 2 {
                                                // On a note's mark, Word goes
                                                // to the other end of the note.
                                                if !view.note_mark_jump(index, event, cx) {
                                                    view.select_word_at_caret(cx);
                                                }
                                            } else if event.click_count >= 3 {
                                                view.select_paragraph(cx);
                                            }
                                        },
                                    ),
                                )
                                .on_mouse_down(
                                    MouseButton::Right,
                                    cx.listener(
                                        move |view, event: &MouseDownEvent, _window, cx| {
                                            word_views::context::open(view, index, event, cx);
                                        },
                                    ),
                                )
                                .on_mouse_move(cx.listener(
                                    move |view, event: &MouseMoveEvent, _window, cx| {
                                        if event.dragging() {
                                            view.drag_to(index, event, cx);
                                        } else {
                                            view.table_hover(index, event, cx);
                                            view.hover_note(index, event, cx);
                                        }
                                    },
                                ))
                                .on_mouse_up(
                                    MouseButton::Left,
                                    cx.listener(move |view, _event: &MouseUpEvent, _window, cx| {
                                        view.drag_anchor = None;
                                        view.ink_release(cx);
                                        word_views::select::mouse_up(view, cx);
                                        word_views::mini::after_mouse_up(view);
                                        // The brush paints what was
                                        // just clicked or dragged over.
                                        if view.painter.is_some() {
                                            view.paint_format(false, cx);
                                        }
                                        view.table_mouse_up(cx);
                                        view.release_wrap_point(cx);
                                        view.release_object(cx);
                                    }),
                                )
                                // What the view shows of the page, moved
                                // so its band is in the frame.
                                .child(
                                    word_views::page_contents(crop, zoom)
                                        .child(
                                            // Each page at its own size: a
                                            // landscape section's are wide.
                                            {
                                                let (width, height) = self.document.page_box(index);
                                                img(page.clone())
                                                    .w(px(width as f32 * zoom))
                                                    .h(px(height as f32 * zoom))
                                            },
                                        )
                                        .children(word_views::grid_overlay(self, index))
                                        .children(word_views::select::overlay(self, index))
                                        .children(word_views::select::composition(self, index))
                                        .children(word_views::outline::symbols(self, index, cx))
                                        .children(self.caret_overlay(index))
                                        .children(word_references::page_marks(
                                            &marks, index, zoom, cx,
                                        ))
                                        .children(word_equation::overlay(self, index))
                                        .children(self.table_overlay(index))
                                        .children(self.story_label(index))
                                        .children(self.object_overlay(index))
                                        .children(self.layout_options(index, cx))
                                        .children(self.wrap_point_overlay(index))
                                        .children(self.controls_overlay(index, cx))
                                        .children(self.mailings_overlay(index))
                                        .children(self.master_boxes(index))
                                        .children(self.ink_overlay(index))
                                        // Records where this page ended up. A click arrives
                                        // in window coordinates and has to be made local
                                        // before the renderer can hit-test it.
                                        .child(
                                            canvas(
                                                move |bounds, _window, _cx| {
                                                    let mut store = bounds_store.borrow_mut();
                                                    if store.len() <= index {
                                                        store.resize(index + 1, None);
                                                    }
                                                    store[index] = Some(bounds);
                                                    bounds
                                                },
                                                move |_bounds, page_bounds, window, cx| {
                                                    // Registered during paint, which is what
                                                    // `handle_input` requires, and only for the
                                                    // page the caret is on — the handler is
                                                    // per-focus, not per-element, so registering
                                                    // it three times would just be the last one.
                                                    if index == 0 {
                                                        window.handle_input(
                                                            &entity.focus_handle(cx),
                                                            ElementInputHandler::new(
                                                                page_bounds,
                                                                entity.clone(),
                                                            ),
                                                            cx,
                                                        );
                                                    }
                                                },
                                            )
                                            // `absolute` without an offset keeps the element's
                                            // static position, which here is the slot after the
                                            // image — a whole page too low. `top_0().left_0()`
                                            // is what actually pins it over the page.
                                            .absolute()
                                            .top_0()
                                            .left_0()
                                            .size_full(),
                                        ),
                                );
                                word_views::centre_page(surface, centre_pages, widest_page)
                            })),
                    ),
            )
            // ---- the comments pane, beside the pages while it is open ----
            .children(comments_pane)
            // ---- the styles pane, beside the pages while it is open ----
            .children(styles_pane)
            // ---- 文章校正, beside the pages while it is open ----
            .children(proofing_pane)
            .children(accessibility_pane)
            .children(inspect_pane)
            .children(signatures_pane)
            .children(thesaurus_pane)
            .children(reveal_pane)
            .children(revisions_pane)
            .children(versions_pane)
            .children(restrict_pane)
            .children(proofing_menu)
            // ---- a table dialog, over everything while it is open ----
            .children(table_dialog.map(|dialog| crate::layer::deferred(dialog).with_priority(3)))
            // ---- a ページ設定 dialog, over everything while it is open ----
            .children(self.page_dialog_element(cx))
            // ---- the open dialog, over everything ----
            .children(dialog)
            .children(tool_dialog)
            .children(reference_dialog)
            .children(object_panes)
            .children(object_dialogs)
            .children(controls_dialog)
            .children(mailings_dialog)
            .children(file_dialog)
            .children(print_panel)
            .children(views_dialog)
            .children(mini_toolbar)
            .children(self.note_tip_overlay())
            .children(context_menu)
            .children(immersive)
            // ---- right panel: what is actually known about the document ----
            // Hidden until asked for (the activity bar's panel button, ⌥⌘I),
            // as the IDE's right panel is.
            .when(self.show_inspector, |root| {
                root.child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_none()
                        .w(px(260.0))
                        .h_full()
                        .gap_5()
                        .px_4()
                        .pt_4()
                        .bg(theme::panel())
                        .border_l_1()
                        .border_color(theme::border())
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .text_sm()
                                        .text_color(theme::text())
                                        .child(t("doc.info.title")),
                                )
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(theme::text_faint())
                                        .child(t("doc.info.subtitle")),
                                ),
                        )
                        .child(Self::info_row(t("doc.info.pages"), page_count.to_string()))
                        .child(Self::info_row(
                            t("doc.info.page_size"),
                            format!("{} x {} px", page_width as i32, page_height as i32),
                        ))
                        .child(Self::info_row(
                            t("doc.info.file_size"),
                            format!("{:.1} KB", self.file_size as f64 / 1024.0),
                        ))
                        .child(Self::info_row(
                            t("doc.info.renderer"),
                            "jade + Skia".to_string(),
                        ))
                        .child(Self::info_row(
                            t("doc.info.last_repaint"),
                            match self.last_repaint {
                                Some(elapsed) => {
                                    format!("{:.2} ms", elapsed.as_secs_f64() * 1000.0)
                                }
                                None => "—".to_string(),
                            },
                        ))
                        .child(Self::info_row(
                            t("doc.info.typed"),
                            i18n::format("doc.info.typed_value", &[("n", &self.typed)]),
                        ))
                        .child(Self::info_row(
                            t("doc.info.insertion"),
                            match self.document.selection() {
                                Some((anchor, focus)) => {
                                    format!("¶{}:{} – ¶{}:{}", anchor.0, anchor.1, focus.0, focus.1)
                                }
                                None => {
                                    format!("¶{} · byte {}", self.insert_at.0, self.insert_at.1)
                                }
                            },
                        ))
                        .child(Self::info_row(
                            t("doc.info.history"),
                            i18n::format(
                                "doc.info.history_value",
                                &[
                                    ("undo", &yes_no(self.document.can_undo())),
                                    ("redo", &yes_no(self.document.can_redo())),
                                ],
                            ),
                        ))
                        .child(Self::info_row(
                            t("doc.info.review"),
                            i18n::format(
                                "doc.info.review_value",
                                &[
                                    ("n", &self.document.comment_count()),
                                    (
                                        "tracking",
                                        &t(if self.document.is_tracking_changes() {
                                            "doc.info.on"
                                        } else {
                                            "doc.info.off"
                                        }),
                                    ),
                                ],
                            ),
                        ))
                        .child(Self::info_row(
                            t("doc.info.table"),
                            match self.document.caret_table_cell() {
                                Some(cell) => i18n::format(
                                    "doc.info.table_value",
                                    &[
                                        ("row", &(cell.row + 1)),
                                        ("rows", &cell.rows),
                                        ("column", &(cell.column + 1)),
                                        ("columns", &cell.columns),
                                    ],
                                ),
                                None => self
                                    .table_status
                                    .as_ref()
                                    .map(|status| status.to_string())
                                    .unwrap_or_else(|| "—".to_string()),
                            },
                        ))
                        .child(Self::info_row(
                            t("doc.info.find"),
                            self.find_status
                                .as_ref()
                                .map(|status| status.to_string())
                                .unwrap_or_else(|| "—".to_string()),
                        ))
                        .child(Self::info_row(
                            t("doc.info.saved"),
                            self.saved_to
                                .as_ref()
                                .map(|name| name.to_string())
                                .unwrap_or_else(|| "—".to_string()),
                        ))
                        .child(div().text_xs().text_color(theme::text_faint()).child(
                            // The commands are in the menu bar now, with their
                            // shortcuts on them. What is left here is what no menu
                            // item can show: the mouse and the find bar's own keys.
                            t("doc.info.help"),
                        ))
                        .child(
                            div()
                                .mt_auto()
                                .pb_4()
                                .text_xs()
                                .text_color(theme::text_faint())
                                .child(self.path.clone()),
                        ),
                )
            })
            // The Field, prompt and Properties dialogs, over everything.
            .children(fields_dialog)
    }
}

/// Opens `path` as a document (DOCX) view, for the workspace to show in a tab.
pub(crate) fn new_document_view(
    path: &std::path::Path,
    cx: &mut App,
) -> Result<gpui::Entity<DocumentView>, String> {
    let view = open_document_view(path, cx)?;
    Ok(cx.new(|cx| {
        autorecover::start(cx);
        word_versions::start(cx);
        view
    }))
}

/// A new document — blank, or made from a template — in a view of its own,
/// `name` its title until it is saved somewhere.
pub(crate) fn untitled_document_view(
    bytes: &[u8],
    name: &str,
    cx: &mut App,
) -> Result<gpui::Entity<DocumentView>, String> {
    let view = untitled_view(bytes, name, cx)?;
    Ok(cx.new(|cx| {
        autorecover::start(cx);
        word_versions::start(cx);
        view
    }))
}

fn untitled_view(bytes: &[u8], name: &str, cx: &mut App) -> Result<DocumentView, String> {
    let document = open_document_bytes_for_first_paint(bytes)?;
    let mut view = document_view(document, name.to_string(), bytes.len() as u64, cx);
    view.untitled = true;
    Ok(view)
}

/// Reads `path` and paints its pages, ready to be shown.
fn open_document_view(path: &std::path::Path, cx: &mut App) -> Result<DocumentView, String> {
    let path_text = path.to_string_lossy().into_owned();
    // Any format Word opens: converted to a .docx for the editor.
    let (opened, source) = word_files::read(path)?;
    let document = open_document_bytes_for_first_paint(&opened.docx)?;
    let file_size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    let mut view = document_view(document, path_text, file_size, cx);
    view.opened_as(&opened, source);
    Ok(view)
}

/// The view over a document just opened.
fn document_view(
    mut document: NativeDocument,
    path_text: String,
    file_size: u64,
    cx: &mut App,
) -> DocumentView {
    word_characters::start_field_clock(&mut document);
    // Placed before the window opens so the caret is visible from the first
    // frame rather than only after the first click.
    // DATE and TIME show today, as Word updates them on opening.
    word_fields::set_clock_on_open(&mut document);
    // Headings saved 既定で折りたたみ open collapsed, as in Word.
    let collapsed = {
        use jade_office_model::word::references::navigation::WordNavigation;
        let collapsed = document.collapsed_by_default();
        if !collapsed.is_empty() {
            let blocks = document.hidden_by_collapse(&collapsed);
            let _ = document.set_collapsed_blocks(blocks);
        }
        collapsed
    };
    let caret = document.place_caret(INSERT_PARAGRAPH, 0);
    let (images, image_generations) = (0..document.page_count())
        .filter_map(|index| {
            let image = page_image(&document, index)?;
            Some((image, document.page_raster_generation(index)))
        })
        .unzip();
    let mut ribbon = ribbon::Ribbon::default();
    ribbon.read_styles(&document);
    let mailings = word_mailings::open_merge(&document, &path_text);
    let review = word_review_tools::ReviewTools::opened(&mut document);
    let review = word_signatures::opened(review, &path_text, &mut document);

    DocumentView {
        path: SharedString::from(path_text),
        file_size,
        document: word_story::WordDoc::new(document),
        images,
        image_generations,
        retired_images: Vec::new(),
        dump_directory: std::env::var_os("JADE_DUMP_PAGE").map(PathBuf::from),
        call_log: Vec::new(),
        insert_at: (INSERT_PARAGRAPH, 0),
        caret,
        drag_anchor: None,
        objects: Default::default(),
        selected_object: None,
        draw: Default::default(),
        selection_anchor: None,
        note_tip: None,
        zoom: 1.0,
        raster_scale: 1.0,
        dark_pages: false,
        table_status: None,
        find_query: None,
        find_status: None,
        find_bar: None,
        story_bar: None,
        comment_bar: None,
        dialog: None,
        painter: None,
        copied_format: None,
        page_dialog: None,
        show_comments: false,
        tables: word_table::TableUi::default(),
        characters: word_characters::Characters::default(),
        spin: None,
        tools: word_tools::WordTools::default(),
        references: {
            let mut references = word_references::References::default();
            references.collapsed = collapsed;
            references
        },
        controls: word_controls::ControlsUi::default(),
        mailings,
        equation: Default::default(),
        review,
        ribbon_tab: RibbonTab::Home,
        ribbon,
        edits: 0,
        format: None,
        word_count: RefCell::new(None),
        saved_to: None,
        untitled: false,
        marked: None,
        page_bounds: Rc::new(RefCell::new(Vec::new())),
        last_repaint: None,
        typed: 0,
        current_page: 0,
        show_inspector: false,
        reveal_formatting: false,
        dirty: false,
        fields: word_fields::FieldsUi::default(),
        files: word_files::Files::default(),
        master: word_master::Master::default(),
        recovery: autorecover::Recovery::default(),
        versions: Default::default(),
        printing: None,
        views: word_views::Views::default(),
        scroll: ScrollHandle::new(),
        focus: cx.focus_handle(),
        stale_painter: None,
        prepare_scheduled: false,
        prepared: false,
        prepare_failed: false,
    }
}

fn main() {
    let paths: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    // Documents are laid out like the Word of the machine the app runs on —
    // Word for Mac here. The layout reads it per thread, and every document
    // is opened and laid out on this one, gpui's main thread.
    {
        use jade_office_model::word::platform;
        platform::set_word_layout_platform(platform::native_word_layout_platform());
    }

    // Indexing the installed fonts takes most of a second; done while the
    // window opens, the first document does not wait for it.
    if use_installed_fonts() {
        std::thread::spawn(|| {
            jade_docx_native_render::system_fonts::FontLibrary::system();
        });
    }

    let application = Application::new().with_assets(Assets);
    // Files handed over by the platform — Finder's "Open With", a drop on the
    // Dock icon — arrive here, outside any window, and are opened on the main
    // thread like any other.
    let (opened_urls, mut url_queue) = futures::channel::mpsc::unbounded::<Vec<String>>();
    application.on_open_urls(move |urls| {
        opened_urls.unbounded_send(urls).ok();
    });

    // Clicking the Dock icon with every window closed brings the start window
    // back rather than doing nothing.
    application.on_reopen(|cx| {
        if cx.windows().is_empty() {
            shell::workspace(cx).ok();
        }
    });

    i18n::init();
    application.run(move |cx: &mut App| {
        // A way to ask the text system what it makes of the shell's own labels
        // without a window, which is the only part of this app that can be
        // checked without looking at a screen.
        if std::env::var("JADE_FONT_PROBE").is_ok() {
            probe_fonts(cx);
            cx.quit();
            return;
        }
        // The saved appearance, or `JADE_THEME=light|dark|system` for this
        // run only; the system's own is read now and followed from each
        // window (see `shell::follow_appearance`).
        theme::set_system(cx.window_appearance());
        theme::set_mode(
            std::env::var("JADE_THEME")
                .ok()
                .and_then(|theme| theme::Mode::parse(&theme))
                .unwrap_or_else(theme::load),
        );
        theme::set_dark_pages_wanted(theme::load_dark_pages());
        cx.bind_keys(key_bindings());
        cx.set_menus(menus());
        // The actions no single window owns.
        cx.on_action(|_: &Quit, cx: &mut App| cx.quit());
        cx.on_action(|_: &Open, cx: &mut App| shell::prompt_and_open(cx));
        cx.on_action(|_: &NewDocument, cx: &mut App| shell::open_blank(cx));
        cx.on_action(|_: &NewFromTemplate, cx: &mut App| shell::prompt_for_template(cx));
        cx.on_action(|_: &ToggleTheme, cx: &mut App| {
            let mode = if theme::is_dark() {
                theme::Mode::Light
            } else {
                theme::Mode::Dark
            };
            apply_theme(mode, cx);
        });
        cx.on_action(|_: &ThemeSystem, cx: &mut App| apply_theme(theme::Mode::System, cx));
        cx.on_action(|_: &ThemeLight, cx: &mut App| apply_theme(theme::Mode::Light, cx));
        cx.on_action(|_: &ThemeDark, cx: &mut App| apply_theme(theme::Mode::Dark, cx));
        cx.on_action(|_: &ToggleDarkPages, cx: &mut App| {
            let wanted = !theme::dark_pages_wanted();
            theme::set_dark_pages_wanted(wanted);
            theme::save_dark_pages(wanted);
            cx.set_menus(menus());
            cx.refresh_windows();
        });
        cx.on_action(|_: &CloseWindow, cx: &mut App| {
            if let Some(window) = cx.active_window() {
                window
                    .update(cx, |_, window, _| window.remove_window())
                    .ok();
            }
        });

        cx.spawn(async move |cx| {
            use futures::StreamExt;
            while let Some(urls) = url_queue.next().await {
                let paths: Vec<PathBuf> = urls
                    .iter()
                    .filter_map(|url| url.strip_prefix("file://"))
                    .map(|path| PathBuf::from(percent_decode(path)))
                    .collect();
                if cx.update(|cx| shell::open_paths(&paths, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();

        if paths.is_empty() {
            shell::workspace(cx).ok();
        } else {
            shell::open_paths(&paths, cx);
        }
        cx.activate(true);
    });
}

/// `%20`-style escapes in a `file://` URL's path, decoded as UTF-8.
fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let Ok(byte) = u8::from_str_radix(&text[index + 1..index + 3], 16) {
                decoded.push(byte);
                index += 3;
                continue;
            }
        }
        decoded.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&decoded).into_owned()
}

#[cfg(test)]
mod tests {
    use super::{key_bindings, menus, percent_decode, Menu, MenuItem};
    use std::collections::{HashMap, HashSet};

    /// Typing into a document edits it and marks its tab unsaved; Undo
    /// takes the typing back, a character at a time — each insert is its
    /// own step in the document's history.
    #[gpui::test]
    fn typing_into_a_document_marks_it_unsaved(cx: &mut gpui::TestAppContext) {
        use super::{open_document_view, Editor, Undo};
        use gpui::Focusable;
        let path = std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../jade-core/contract.docx"
        ));
        let (view, cx) = cx.add_window_view(|_window, cx| open_document_view(&path, cx).unwrap());
        cx.update(|window, cx| window.focus(&view.focus_handle(cx)));
        cx.run_until_parked();
        let before = view.read_with(cx, |view, _| {
            assert!(!view.is_dirty());
            view.current_paragraph_text()
        });
        cx.simulate_input("jade");
        view.read_with(cx, |view, _| {
            assert!(view.is_dirty());
            assert!(view.current_paragraph_text().contains("jade"));
        });
        for _ in 0.."jade".len() {
            cx.dispatch_action(Undo);
        }
        view.read_with(cx, |view, _| {
            assert_eq!(view.current_paragraph_text(), before);
        });
    }

    #[gpui::test]
    fn ime_updates_the_edited_page_and_keeps_the_next_page_image(cx: &mut gpui::TestAppContext) {
        use gpui::EntityInputHandler;
        use std::sync::Arc;

        let (view, cx) = open_contract(cx);
        cx.update(|window, cx| {
            view.update(cx, |view, cx| {
                view.insert_at = (3, 0);
                view.caret = view.document.place_caret(3, 0);
                let page = view.caret_page_1idx() - 1;
                let next = view.images[page + 1].clone();
                let next_generation = view.image_generations[page + 1].unwrap();
                let original = view.images[page].clone();
                let updates = [(None, "に"), (None, "にほん"), (Some(0..3), "日本語")];
                for (range, text) in updates {
                    view.replace_and_mark_text_in_range(range, text, None, window, cx);
                    assert!(view.current_paragraph_text().starts_with(text));
                    assert_eq!(
                        view.image_generations[page],
                        view.document.page_raster_generation(page)
                    );
                    assert!(Arc::ptr_eq(&next, &view.images[page + 1]));
                    assert_eq!(
                        view.document.page_raster_generation(page + 1),
                        Some(next_generation)
                    );
                    let (pixels, _, _) = view.document.page_pixels(page).unwrap();
                    assert_eq!(view.images[page].as_bytes(0), Some(pixels.as_slice()));
                }
                assert!(!Arc::ptr_eq(&original, &view.images[page]));
            });
        });
    }

    /// ⌘S saves over the document that was opened, as Word does, leaving
    /// nothing else beside it.
    #[gpui::test]
    fn save_writes_the_document_that_was_opened(cx: &mut gpui::TestAppContext) {
        use super::{open_document_view, Editor, Save};
        use gpui::Focusable;
        let source = std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../jade-core/contract.docx"
        ));
        let path = crate::shell::scratch_copy(&source, "contract.docm");
        let (view, cx) = cx.add_window_view(|_window, cx| open_document_view(&path, cx).unwrap());
        cx.update(|window, cx| window.focus(&view.focus_handle(cx)));
        cx.run_until_parked();
        cx.simulate_input("jadesaved");
        cx.dispatch_action(Save);
        view.read_with(cx, |view, _| assert!(!view.is_dirty()));
        assert_eq!(crate::shell::siblings(&path), ["contract.docm"]);
        let saved = jade_opc::OpcPackage::open(&std::fs::read(&path).unwrap()).unwrap();
        let xml = saved.part_str("word/document.xml").unwrap().unwrap();
        assert!(xml.contains("jadesaved"));
    }

    /// A document view opens without the round-trip tree and builds it once
    /// its first frame is up, and only once; every other open builds it.
    #[gpui::test]
    fn a_view_builds_the_roundtrip_tree_after_its_first_frame(cx: &mut gpui::TestAppContext) {
        let path = std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../jade-core/contract.docx"
        ));
        let bytes = std::fs::read(&path).unwrap();
        assert!(super::open_document_bytes(&bytes)
            .unwrap()
            .word_document()
            .raw_document
            .is_some());
        let (view, cx) =
            cx.add_window_view(|_window, cx| super::open_document_view(&path, cx).unwrap());
        view.update(cx, |view, cx| {
            assert!(view.document.word_document().raw_document.is_none());
            view.prepare_for_editing(cx);
            assert!(view.document.word_document().raw_document.is_some());
            assert!(!view.document.ensure_main_roundtrip_xml().unwrap());
        });
    }

    /// A heading saved 既定で折りたたみ is found once the tree is built, and
    /// the view shows the pages the collapsed document has, not the pages it
    /// opened with.
    #[gpui::test]
    fn a_heading_saved_collapsed_leaves_no_pages_behind(cx: &mut gpui::TestAppContext) {
        use jade_opc::OpcPackage;
        let blank = jade_office_model::word::new::blank_document(
            jade_office_model::word::new::Blank::English,
        );
        let mut package = OpcPackage::open(&blank).unwrap();
        let document = package.part_str("word/document.xml").unwrap().unwrap();
        let page = |text: &str| {
            format!(r#"<w:p><w:pPr><w:pageBreakBefore/></w:pPr><w:r><w:t>{text}</w:t></w:r></w:p>"#)
        };
        let body = format!(
            r#"<w:body><w:p><w:pPr><w:outlineLvl w:val="0"/><w15:collapsed/></w:pPr><w:r><w:t>Heading</w:t></w:r></w:p>{}{}{}<w:p/>"#,
            page("One"),
            page("Two"),
            page("Three")
        );
        package.replace(
            "word/document.xml",
            document
                .replace(
                    "<w:document ",
                    r#"<w:document xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml" "#,
                )
                .replacen("<w:body><w:p/>", &body, 1)
                .into_bytes(),
        );
        let bytes = package.write().unwrap();
        let (view, cx) = cx.add_window_view(|_window, cx| {
            super::untitled_view(&bytes, "collapsed.docx", cx).unwrap()
        });
        view.update(cx, |view, cx| {
            let opened = view.images.len();
            assert!(opened >= 4, "every page shows before the tree: {opened}");
            assert!(view.references.collapsed.is_empty());
            view.prepare_for_editing(cx);
            assert!(
                !view.references.collapsed.is_empty(),
                "the heading is collapsed"
            );
            assert_eq!(view.images.len(), view.document.page_count());
            assert!(view.images.len() < opened, "the hidden pages are gone");
        });
    }

    /// The contract fixture, open in a window with the keyboard on it.
    fn open_contract(
        cx: &mut gpui::TestAppContext,
    ) -> (
        gpui::Entity<super::DocumentView>,
        &mut gpui::VisualTestContext,
    ) {
        use super::open_document_view;
        use gpui::Focusable;
        let path = std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../jade-core/contract.docx"
        ));
        let (view, cx) = cx.add_window_view(|_window, cx| open_document_view(&path, cx).unwrap());
        cx.update(|window, cx| window.focus(&view.focus_handle(cx)));
        cx.run_until_parked();
        // As after the first frame, which a test window does not draw: the
        // round-trip tree the open left out, for what reads it.
        view.update(cx, |view, cx| view.prepare_for_editing(cx));
        (view, cx)
    }

    /// Selects the first few characters of the caret's paragraph, as a drag
    /// would.
    fn select_start(view: &mut super::DocumentView) {
        let paragraph = view.insert_at.0;
        let text = view.current_paragraph_text();
        let end = text.char_indices().nth(3).map(|(index, _)| index).unwrap();
        view.document
            .select((paragraph, 0), (paragraph, end), 1)
            .unwrap();
        view.insert_at = (paragraph, end);
    }

    /// ⌘B turns bold on for the selection and the ribbon shows it pressed;
    /// the same shortcut turns it off, and Undo steps back through both.
    #[gpui::test]
    fn bold_toggles_from_the_shortcut(cx: &mut gpui::TestAppContext) {
        use super::{Bold, Editor, Undo};
        let (view, cx) = open_contract(cx);
        let was_bold = view.update(cx, |view, _| {
            select_start(view);
            view.format_state().bold
        });
        cx.dispatch_action(Bold);
        view.update(cx, |view, _| {
            assert_eq!(view.format_state().bold, !was_bold);
            assert!(view.is_dirty());
            assert!(
                view.document.selection().is_some(),
                "the selection survives"
            );
        });
        cx.dispatch_action(Bold);
        view.update(cx, |view, _| assert_eq!(view.format_state().bold, was_bold));
        cx.dispatch_action(Undo);
        view.update(cx, |view, _| {
            assert_eq!(view.format_state().bold, !was_bold)
        });
    }

    /// A heading from the gallery shows as the active entry; 標準 takes it
    /// off again.
    #[gpui::test]
    fn the_gallery_applies_a_heading(cx: &mut gpui::TestAppContext) {
        use super::ribbon::Action;
        let (view, cx) = open_contract(cx);
        view.update(cx, |view, cx| {
            view.run_ribbon(Action::Style(Some("Heading1".to_string())), cx);
            let state = view.format_state();
            assert!(
                view.ribbon.is_active(1, state.style_id.as_deref()),
                "{state:?}"
            );
            assert!(state.font_size.is_some());
            view.run_ribbon(Action::Style(None), cx);
            let state = view.format_state();
            assert!(
                view.ribbon.is_active(0, state.style_id.as_deref()),
                "{state:?}"
            );
        });
    }

    /// A table picked on the grid goes in with the caret in its first cell;
    /// a row goes in below, two cells merge and unmerge, and Undo takes the
    /// steps back.
    #[gpui::test]
    fn table_tools_edit_the_caret_table(cx: &mut gpui::TestAppContext) {
        use super::ribbon::Action;
        use super::{TableCommand, Undo};
        let (view, cx) = open_contract(cx);
        view.update(cx, |view, cx| {
            view.run_ribbon(Action::InsertTable(2, 3), cx);
            let cell = view
                .format_state()
                .table
                .expect("the caret is in the table");
            assert_eq!(
                (cell.row, cell.column, cell.rows, cell.columns),
                (0, 0, 2, 3)
            );

            view.run_ribbon(Action::Table(TableCommand::InsertRowBelow), cx);
            assert_eq!(view.format_state().table.unwrap().rows, 3);

            // The caret's cell and the one to its right.
            let next = view.insert_at.0 + 1;
            let from = view.insert_at;
            view.document.select(from, (next, 0), 1).unwrap();
            view.insert_at = (next, 0);
            assert!(view.format_state().table.unwrap().can_merge);
            view.run_ribbon(Action::Table(TableCommand::MergeCells), cx);
            assert!(view.format_state().table.unwrap().can_unmerge);
            assert!(view.table_status.is_none(), "{:?}", view.table_status);
        });
        cx.dispatch_action(Undo);
        view.update(cx, |view, _| {
            assert!(
                !view.format_state().table.unwrap().can_unmerge,
                "the merge is undone"
            );
        });
    }

    /// Puts the caret at the start of the caret's paragraph and types
    /// `text` there; returns the paragraph.
    fn type_at_start(
        view: &gpui::Entity<super::DocumentView>,
        cx: &mut gpui::VisualTestContext,
        text: &str,
    ) -> usize {
        let paragraph = view.update(cx, |view, _| {
            let paragraph = view.insert_at.0;
            view.insert_at = (paragraph, 0);
            view.caret = view.document.place_caret(paragraph, 0);
            paragraph
        });
        cx.simulate_input(text);
        paragraph
    }

    /// ⌥← and ⌥→ go a word along, ⇧ extending; ⌘← and End go to the line's
    /// ends, ⌘↑ and ⌘↓ to the document's — as on a Mac.
    #[gpui::test]
    fn word_line_and_document_keys_move_the_caret(cx: &mut gpui::TestAppContext) {
        let (view, cx) = open_contract(cx);
        let paragraph = type_at_start(&view, cx, "one two, three ");
        view.update(cx, |view, _| {
            view.insert_at = (paragraph, 0);
            view.caret = view.document.place_caret(paragraph, 0);
        });
        cx.simulate_keystrokes("alt-right");
        view.read_with(cx, |view, _| assert_eq!(view.insert_at, (paragraph, 3)));
        cx.simulate_keystrokes("alt-right");
        view.read_with(cx, |view, _| assert_eq!(view.insert_at, (paragraph, 7)));
        cx.simulate_keystrokes("alt-shift-left");
        view.read_with(cx, |view, _| {
            assert_eq!(
                view.document.selection(),
                Some(((paragraph, 7), (paragraph, 4)))
            )
        });
        cx.simulate_keystrokes("end");
        let line_end = view.read_with(cx, |view, _| {
            assert!(view.document.selection().is_none());
            view.insert_at
        });
        assert_eq!(line_end.0, paragraph);
        assert!(line_end.1 > "one two, three ".len(), "{line_end:?}");
        cx.simulate_keystrokes("cmd-left");
        view.read_with(cx, |view, _| assert_eq!(view.insert_at, (paragraph, 0)));
        cx.simulate_keystrokes("cmd-down");
        let end = view.read_with(cx, |view, _| view.insert_at);
        assert!(end.0 > paragraph, "{end:?}");
        cx.simulate_keystrokes("cmd-up");
        view.read_with(cx, |view, _| {
            assert!(view.insert_at.0 < paragraph);
            assert_eq!(view.insert_at.1, 0);
        });
    }

    /// ⌥⌫ takes the word before the caret in one edit; Backspace at a
    /// paragraph's start joins it to the one before.
    #[gpui::test]
    fn option_backspace_deletes_a_word_and_backspace_joins(cx: &mut gpui::TestAppContext) {
        use super::Undo;
        let (view, cx) = open_contract(cx);
        let paragraph = type_at_start(&view, cx, "alpha beta ");
        let before = view.read_with(cx, |view, _| view.current_paragraph_text());
        cx.simulate_keystrokes("alt-backspace");
        view.read_with(cx, |view, _| {
            assert_eq!(view.insert_at, (paragraph, "alpha ".len()));
            assert_eq!(
                view.current_paragraph_text(),
                before.replacen("beta ", "", 1)
            );
        });
        cx.dispatch_action(Undo);
        view.read_with(cx, |view, _| {
            assert_eq!(view.current_paragraph_text(), before)
        });

        view.update(cx, |view, _| {
            view.insert_at = (paragraph, 0);
            view.caret = view.document.place_caret(paragraph, 0);
        });
        let above = view.read_with(cx, |view, _| {
            view.document.paragraph_text(paragraph - 1).unwrap()
        });
        cx.simulate_keystrokes("backspace");
        view.read_with(cx, |view, _| {
            assert_eq!(view.insert_at, (paragraph - 1, above.len()));
            assert_eq!(view.current_paragraph_text(), format!("{above}{before}"));
        });
    }

    /// ⇧Enter breaks the line inside the paragraph (`w:br`), where Enter
    /// would split it: the paragraph count stays, the caret follows the
    /// break, typing continues on the new line, and Undo takes it back.
    #[gpui::test]
    fn shift_enter_breaks_the_line_not_the_paragraph(cx: &mut gpui::TestAppContext) {
        use super::Undo;
        let (view, cx) = open_contract(cx);
        let paragraph = type_at_start(&view, cx, "one");
        let (count, before) = view.read_with(cx, |view, _| {
            (
                view.document.paragraph_count(),
                view.current_paragraph_text(),
            )
        });
        cx.simulate_keystrokes("shift-enter");
        cx.simulate_input("two");
        view.read_with(cx, |view, _| {
            assert_eq!(view.document.paragraph_count(), count);
            assert_eq!(view.insert_at, (paragraph, "one\ntwo".len()));
            assert_eq!(
                view.current_paragraph_text(),
                before.replacen("one", "one\ntwo", 1)
            );
            let xml = view.document.export_docx().unwrap();
            let package = jade_opc::OpcPackage::open(&xml).unwrap();
            let body = package.part_str("word/document.xml").unwrap().unwrap();
            assert!(body.contains("<w:br"), "the break is a w:br");
        });
        for _ in 0.."two".len() + 1 {
            cx.dispatch_action(Undo);
        }
        view.read_with(cx, |view, _| {
            assert_eq!(view.current_paragraph_text(), before)
        });
    }

    /// ⌘K opens ハイパーリンクの挿入 on the selection with its text filled
    /// in; the address typed goes in with Enter (`www.` gaining `http://`),
    /// a ⌘-click on the link hands the address to the system, a plain click
    /// only places the caret, and ⌘K in the link opens it for editing.
    #[gpui::test]
    fn command_k_links_the_selection_and_command_click_follows_it(cx: &mut gpui::TestAppContext) {
        use super::word_dialogs::Dialog;
        use super::InsertHyperlink;
        use jade_office_model::word::WordLinks;
        let (view, cx) = open_contract(cx);
        let paragraph = type_at_start(&view, cx, "jade ");
        view.update(cx, |view, _| {
            view.document
                .select((paragraph, 0), (paragraph, 4), 1)
                .unwrap();
            view.insert_at = (paragraph, 4);
        });
        cx.dispatch_action(InsertHyperlink);
        view.read_with(cx, |view, _| match &view.dialog {
            Some(Dialog::Link(form)) => {
                assert_eq!(form.display.text, "jade");
                assert!(!form.draft.editing);
            }
            _ => panic!("the link dialog is open"),
        });
        cx.simulate_input("www.example.com");
        cx.simulate_keystrokes("enter");
        let point = view.update(cx, |view, _| {
            assert!(view.dialog.is_none(), "{:?}", view.table_status);
            let link = view.document.hyperlink_at((paragraph, 1)).expect("a link");
            assert_eq!(link.address, "http://www.example.com");
            assert_eq!(view.insert_at, (paragraph, 4));
            // Where the link's second letter is drawn, in the window.
            let rect = view.document.place_caret(paragraph, 1).unwrap();
            let (page, y) = view.document.page_and_offset(rect.document_y);
            let bounds = view.page_bounds.borrow()[page].unwrap();
            let zoom = view.zoom;
            bounds.origin
                + gpui::point(
                    gpui::px((rect.x as f32 + 2.0) * zoom),
                    gpui::px((y + rect.height / 2.0) as f32 * zoom),
                )
        });
        cx.simulate_click(point, gpui::Modifiers::none());
        assert_eq!(cx.opened_url(), None, "a plain click only places the caret");
        cx.simulate_click(point, gpui::Modifiers::command());
        assert_eq!(cx.opened_url().as_deref(), Some("http://www.example.com"));

        view.update(cx, |view, _| {
            view.insert_at = (paragraph, 2);
            view.caret = view.document.place_caret(paragraph, 2);
        });
        cx.dispatch_action(InsertHyperlink);
        view.read_with(cx, |view, _| match &view.dialog {
            Some(Dialog::Link(form)) => {
                assert!(form.draft.editing);
                assert_eq!(form.address.text, "http://www.example.com");
            }
            _ => panic!("the link dialog is open"),
        });
        cx.simulate_keystrokes("escape");
        view.read_with(cx, |view, _| assert!(view.dialog.is_none()));
    }

    /// ⌥⌘F opens the footnote bar; the text typed goes in with its
    /// reference at the caret on Enter, one undo step. ⌥⌘D does the same
    /// for an endnote; Escape leaves the bar without one.
    #[gpui::test]
    fn notes_go_in_from_their_shortcuts(cx: &mut gpui::TestAppContext) {
        use super::word_dialogs::Dialog;
        use super::{InsertEndnote, InsertFootnote, Undo};
        use jade_office_model::word::{NoteKind, WordReferences};
        let (view, cx) = open_contract(cx);
        let paragraph = type_at_start(&view, cx, "claim ");
        let footnotes = view.read_with(cx, |view, _| {
            view.document.note_texts(NoteKind::Footnote).len()
        });
        // Word for Mac's own keys, as the app binds them.
        cx.update(|_, cx| cx.bind_keys(super::key_bindings()));
        cx.simulate_keystrokes("cmd-alt-f");
        view.read_with(cx, |view, _| {
            assert!(matches!(view.dialog, Some(Dialog::Note(_))));
        });
        cx.simulate_input("See the annex.");
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |view, _| {
            assert!(view.dialog.is_none(), "{:?}", view.table_status);
            let notes = view.document.note_texts(NoteKind::Footnote);
            assert_eq!(notes.len(), footnotes + 1);
            assert!(notes.iter().any(|note| note.contains("See the annex.")));
            assert_eq!(view.insert_at.0, paragraph);
        });
        cx.dispatch_action(Undo);
        view.read_with(cx, |view, _| {
            assert_eq!(
                view.document.note_texts(NoteKind::Footnote).len(),
                footnotes
            );
        });
        let endnotes = view.read_with(cx, |view, _| {
            view.document.note_texts(NoteKind::Endnote).len()
        });
        cx.dispatch_action(InsertEndnote);
        cx.simulate_input("巻末");
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |view, _| {
            assert_eq!(
                view.document.note_texts(NoteKind::Endnote).len(),
                endnotes + 1
            );
        });
        // Escape leaves the bar without a note.
        cx.dispatch_action(InsertFootnote);
        cx.simulate_keystrokes("escape");
        view.read_with(cx, |view, _| {
            assert!(view.dialog.is_none());
            assert_eq!(
                view.document.note_texts(NoteKind::Footnote).len(),
                footnotes
            );
        });
    }

    /// 目次の更新 rebuilds an inserted table of contents from a heading
    /// added after it.
    #[gpui::test]
    fn the_contents_update_from_the_headings(cx: &mut gpui::TestAppContext) {
        use jade_office_model::word::WordFormatting;
        let (view, cx) = open_contract(cx);
        let paragraph = type_at_start(&view, cx, "claim ");
        view.update(cx, |view, cx| {
            view.document.place_caret(paragraph, 0);
            WordFormatting::set_paragraph_style(&mut view.document, Some("Heading1")).unwrap();
            view.insert_at = (0, 0);
            view.document.place_caret(0, 0);
            view.insert_table_of_contents(cx);
            let last = view.document.paragraph_count() - 1;
            let end = view.document.paragraph_text(last).unwrap().len();
            view.document.insert_paragraph_break(last, end).unwrap();
            view.document
                .insert_text(last + 1, 0, "新しい見出し", 1)
                .unwrap();
            view.document.place_caret(last + 1, 0);
            WordFormatting::set_paragraph_style(&mut view.document, Some("Heading1")).unwrap();
            let contents = |view: &super::DocumentView| {
                (0..30)
                    .filter_map(|index| view.document.paragraph_text(index))
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            assert!(!contents(view).contains("新しい見出し"));
            view.update_table_of_contents(cx);
            assert!(view.table_status.is_none(), "{:?}", view.table_status);
            assert!(contents(view).contains("新しい見出し"));
        });
    }

    /// The status bar counts the document's words and characters as Word
    /// does — a Japanese character a word — and a selection's out of them.
    #[gpui::test]
    fn the_status_bar_counts_words_and_characters(cx: &mut gpui::TestAppContext) {
        use super::Editor;
        use jade_office_model::word::count::grouped;
        use jade_office_model::word::WordCounting;
        let (view, cx) = open_contract(cx);
        let before = view.read_with(cx, |view, _| view.document.document_count());
        let paragraph = type_at_start(&view, cx, "jade 文書 ");
        view.update(cx, |view, _| {
            let items = view.status_items();
            let shown = super::i18n::format(
                "doc.word_count",
                &[
                    ("words", &grouped(before.words + 3)),
                    ("characters", &grouped(before.characters + 6)),
                ],
            );
            assert!(items.iter().any(|item| item.as_ref() == shown), "{items:?}");
            view.document
                .select((paragraph, 0), (paragraph, "jade 文書".len()), 1)
                .unwrap();
            let items = view.status_items();
            let shown = super::i18n::format(
                "doc.word_count_selection",
                &[
                    ("selected_words", &"3"),
                    ("words", &grouped(before.words + 3)),
                    ("selected_characters", &"6"),
                    ("characters", &grouped(before.characters + 6)),
                ],
            );
            assert!(items.iter().any(|item| item.as_ref() == shown), "{items:?}");
        });
    }

    /// ⌥⌘M opens 段落 on the caret paragraph's format; what is typed
    /// replaces the left indent, Tab moves to the next field, a click on a
    /// choice or a check box changes it, Enter applies it all as one undo
    /// step and Escape leaves the paragraph as it was.
    #[gpui::test]
    fn the_paragraph_dialog_sets_indents_spacing_and_pagination(cx: &mut gpui::TestAppContext) {
        use super::word_dialogs::Dialog;
        use super::Undo;
        use jade_office_model::word::{LineSpacing, ParagraphField, WordParagraphs};
        let (view, cx) = open_contract(cx);
        type_at_start(&view, cx, "段落");
        let was = view.read_with(cx, |view, _| view.document.paragraph_format());
        cx.update(|_, cx| cx.bind_keys(super::key_bindings()));
        cx.simulate_keystrokes("cmd-alt-m");
        cx.simulate_input("3");
        cx.simulate_keystrokes("tab tab tab");
        view.update(cx, |view, cx| {
            match &view.dialog {
                Some(Dialog::Paragraph(form)) => {
                    assert_eq!(form.focus, ParagraphField::Before);
                    assert_eq!(form.field(ParagraphField::Left).text, "3");
                }
                _ => panic!("the paragraph dialog is open"),
            }
            view.edit_paragraph_form(
                |form| {
                    form.format.keep_next = true;
                    form.set_line_rule(LineSpacing::Double);
                },
                cx,
            );
        });
        cx.simulate_input("12");
        cx.simulate_keystrokes("enter");
        view.read_with(cx, |view, _| {
            assert!(view.dialog.is_none(), "{:?}", view.table_status);
            let now = view.document.paragraph_format();
            assert_eq!(now.left, 3.0);
            assert_eq!(now.before, 12.0);
            assert_eq!(now.line, LineSpacing::Double);
            assert!(now.keep_next);
            assert!(view.dirty);
        });
        cx.dispatch_action(Undo);
        view.read_with(cx, |view, _| {
            assert_eq!(view.document.paragraph_format(), was)
        });
        cx.simulate_keystrokes("cmd-alt-m");
        cx.simulate_input("5");
        cx.simulate_keystrokes("escape");
        view.read_with(cx, |view, _| {
            assert!(view.dialog.is_none());
            assert_eq!(view.document.paragraph_format(), was);
        });
    }

    /// The brush takes up the format at the caret; a click on a word
    /// paints it and puts the brush down. Taken up with a double-click it
    /// keeps painting, word after word, until Escape.
    #[gpui::test]
    fn the_format_painter_paints_once_or_until_escape(cx: &mut gpui::TestAppContext) {
        use super::Bold;
        use jade_office_model::word::WordFormatting;
        let (view, cx) = open_contract(cx);
        let source = type_at_start(&view, cx, "SRC ");
        view.update(cx, |view, _| select_start(view));
        cx.dispatch_action(Bold);
        // Where the second character of a paragraph is drawn, in the window.
        let point_in = |view: &mut super::DocumentView, paragraph: usize| {
            let text = view.document.paragraph_text(paragraph).unwrap();
            let offset = text.char_indices().nth(1).unwrap().0;
            let rect = view.document.place_caret(paragraph, offset).unwrap();
            let (page, y) = view.document.page_and_offset(rect.document_y);
            let bounds = view.page_bounds.borrow()[page].unwrap();
            bounds.origin
                + gpui::point(
                    gpui::px((rect.x as f32 + 1.0) * view.zoom),
                    gpui::px((y + rect.height / 2.0) as f32 * view.zoom),
                )
        };
        let bold_at = |view: &mut super::DocumentView, paragraph: usize| {
            // Inside the word clicked: after its third character.
            let text = view.document.paragraph_text(paragraph).unwrap();
            let offset = text.char_indices().nth(3).unwrap().0;
            view.document.place_caret(paragraph, offset);
            WordFormatting::format_state(&view.document).bold
        };
        let targets: Vec<usize> = view.update(cx, |view, cx| {
            view.insert_at = (source, 1);
            view.document.place_caret(source, 1);
            view.pick_up_format(false, cx);
            assert!(view.painter.is_some());
            (source + 1..view.document.paragraph_count())
                .filter(|&paragraph| {
                    view.document.paragraph_text(paragraph).is_some_and(|text| {
                        text.chars().count() > 4 && text.chars().all(|ch| !ch.is_whitespace())
                    }) && !bold_at(view, paragraph)
                })
                .take(3)
                .collect()
        });
        assert_eq!(targets.len(), 3);
        let point = view.update(cx, |view, _| point_in(view, targets[0]));
        cx.simulate_click(point, gpui::Modifiers::none());
        view.update(cx, |view, _| {
            assert!(view.painter.is_none(), "one click paints once");
            assert!(bold_at(view, targets[0]));
        });

        view.update(cx, |view, cx| {
            view.document.place_caret(source, 1);
            view.insert_at = (source, 1);
            view.pick_up_format(false, cx);
            view.pick_up_format(true, cx);
        });
        for &target in &targets[1..] {
            let point = view.update(cx, |view, _| point_in(view, target));
            cx.simulate_click(point, gpui::Modifiers::none());
            view.update(cx, |view, _| {
                assert!(view.painter.is_some(), "a double-click keeps painting");
                assert!(bold_at(view, target));
            });
        }
        cx.simulate_keystrokes("escape");
        view.read_with(cx, |view, _| assert!(view.painter.is_none()));
    }

    /// Tab goes from cell to cell with the cell's text selected, ⇧Tab
    /// back, and Tab in the last cell adds a row; outside a table it types
    /// a tab.
    #[gpui::test]
    fn tab_goes_from_cell_to_cell(cx: &mut gpui::TestAppContext) {
        use super::ribbon::Action;
        let (view, cx) = open_contract(cx);
        // A paragraph that is not a list item: at an item's start Tab takes
        // the item a level down instead, as in Word (word_tools).
        view.update(cx, |view, _| {
            let plain = (view.insert_at.0..view.document.paragraph_count())
                .find(|&index| {
                    view.document
                        .word_document()
                        .paragraph(index)
                        .and_then(|paragraph| paragraph.properties.as_ref())
                        .and_then(|props| props.numbering.as_ref())
                        .is_none()
                        && view
                            .document
                            .paragraph_text(index)
                            .is_some_and(|text| text.chars().count() > 3)
                })
                .unwrap();
            view.insert_at = (plain, 0);
        });
        let paragraph = type_at_start(&view, cx, "");
        cx.simulate_keystrokes("tab");
        view.read_with(cx, |view, _| {
            assert!(view.current_paragraph_text().starts_with('\t'));
            assert_eq!(view.insert_at, (paragraph, 1));
        });

        view.update(cx, |view, cx| {
            view.run_ribbon(Action::InsertTable(1, 2), cx)
        });
        let first = view.read_with(cx, |view, _| view.insert_at);
        cx.simulate_input("one");
        cx.simulate_keystrokes("tab");
        let second = view.read_with(cx, |view, _| {
            assert_ne!(view.insert_at.0, first.0);
            view.insert_at.0
        });
        cx.simulate_input("two");
        cx.simulate_keystrokes("shift-tab");
        view.read_with(cx, |view, _| {
            assert_eq!(
                view.document.selection(),
                Some(((first.0, 0), (first.0, 3)))
            )
        });
        view.update(cx, |view, _| {
            view.insert_at = (second, 3);
            view.caret = view.document.place_caret(second, 3);
        });
        cx.simulate_keystrokes("tab");
        view.update(cx, |view, _| {
            let cell = view.format_state().table.expect("in the table");
            assert_eq!((cell.rows, cell.row, cell.column), (2, 1, 0));
        });
    }

    /// ⌥⌘W and ⌥⌘C turn the bar's options on, which narrow what is found;
    /// ⌘⏎ replaces every match left, and one Undo takes them all back.
    #[gpui::test]
    fn find_options_narrow_and_replace_all_undoes_once(cx: &mut gpui::TestAppContext) {
        use super::{FindAndReplace, Undo, WordFind};
        let (view, cx) = open_contract(cx);
        let paragraph = type_at_start(&view, cx, "Jade jade JADE jaded. ");
        let before = view.read_with(cx, |view, _| view.current_paragraph_text());
        cx.dispatch_action(FindAndReplace);
        cx.simulate_input("jade");
        let count = |view: &super::DocumentView| {
            view.document
                .find_all("jade", view.find_options())
                .iter()
                .filter(|found| found.paragraph == paragraph)
                .count()
        };
        view.read_with(cx, |view, _| assert_eq!(count(view), 4));
        cx.simulate_keystrokes("alt-cmd-w");
        view.read_with(cx, |view, _| {
            assert!(view.find_options().whole_word);
            assert_eq!(count(view), 3);
        });
        cx.simulate_keystrokes("alt-cmd-c");
        view.read_with(cx, |view, _| assert_eq!(count(view), 1));
        cx.simulate_keystrokes("alt-cmd-c");
        cx.simulate_keystrokes("tab");
        cx.simulate_input("Word");
        cx.simulate_keystrokes("cmd-enter");
        view.read_with(cx, |view, _| {
            let text = view.document.paragraph_text(paragraph).unwrap();
            assert!(text.starts_with("Word Word Word jaded. "), "{text}");
            assert_eq!(
                text.replacen("Word Word Word", "Jade jade JADE", 1),
                before,
                "only the whole words changed"
            );
        });
        cx.simulate_keystrokes("escape");
        cx.dispatch_action(Undo);
        view.read_with(cx, |view, _| {
            assert_eq!(view.document.paragraph_text(paragraph).unwrap(), before)
        });
    }

    /// ⌘N's blank document opens untitled, takes typing, and is written
    /// out as a PDF of its pages.
    #[gpui::test]
    fn a_new_document_opens_untitled_and_exports_a_pdf(cx: &mut gpui::TestAppContext) {
        use gpui::Focusable;
        use jade_office_model::word::new::{blank_document, Blank};
        let (view, cx) = cx.add_window_view(|_window, cx| {
            super::untitled_view(&blank_document(Blank::Japanese), "文書 1.docx", cx).unwrap()
        });
        cx.update(|window, cx| window.focus(&view.focus_handle(cx)));
        cx.run_until_parked();
        view.update(cx, |view, _| {
            assert!(view.untitled);
            view.insert_at = (0, 0);
            view.caret = view.document.place_caret(0, 0);
        });
        cx.simulate_input("新しい文書");
        let pdf = std::env::temp_dir().join(format!("jade-new-{}.pdf", std::process::id()));
        view.update(cx, |view, cx| {
            assert_eq!(view.current_paragraph_text(), "新しい文書");
            assert!(view.dirty);
            view.write_pdf_to(&pdf, cx);
        });
        // PDF として保存 asks how: tagged for accessibility, the default.
        cx.simulate_keystrokes("enter");
        let bytes = std::fs::read(&pdf).unwrap();
        assert!(bytes.starts_with(b"%PDF"));
        let document = lopdf::Document::load_mem(&bytes).unwrap();
        assert!(document.catalog().unwrap().get(b"StructTreeRoot").is_ok());
        std::fs::remove_file(&pdf).ok();
    }

    /// The page tools: 余白 from the gallery, the page turned, the header
    /// typed into its bar and put in with Enter, a page number in the
    /// footer; Undo takes each back.
    #[gpui::test]
    fn the_page_tools_set_up_the_page_and_its_header(cx: &mut gpui::TestAppContext) {
        use super::ribbon::Action;
        use super::{Undo, WordPage};
        use jade_office_model::word::page::{MarginPreset, NumberAlignment, PageCommand, Story};
        let (view, cx) = open_contract(cx);
        let before = view.read_with(cx, |view, _| view.document.page_setup());
        view.update(cx, |view, cx| {
            view.run_ribbon(Action::Page(PageCommand::Margins(MarginPreset::Narrow)), cx);
            assert_eq!(view.document.page_setup().margins.top, 36.0);
            view.run_ribbon(Action::Page(PageCommand::Landscape(!before.landscape)), cx);
            assert_eq!(view.document.page_setup().landscape, !before.landscape);
            // ヘッダーの編集 opens the header in place, over the caret's page.
            view.run_ribbon(Action::EditStory(Story::Header), cx);
            assert!(view.editing_story());
        });
        cx.simulate_input("jade header");
        view.update(cx, |view, cx| {
            view.run_ribbon(Action::Story(super::word_story::StoryAction::Close), cx);
            assert!(!view.editing_story());
            assert!(view
                .document
                .story_text(Story::Header)
                .starts_with("jade header"));
            view.run_ribbon(
                Action::Page(PageCommand::PageNumber(
                    Story::Footer,
                    NumberAlignment::Center,
                )),
                cx,
            );
            // As in Word, the footer the number went into opens.
            assert_eq!(
                view.document.story().map(|story| story.role),
                Some(Story::Footer)
            );
            view.run_ribbon(Action::Story(super::word_story::StoryAction::Close), cx);
        });
        for _ in 0..4 {
            cx.dispatch_action(Undo);
        }
        view.read_with(cx, |view, _| assert_eq!(view.document.page_setup(), before));
    }

    /// ページ番号 from the ヘッダーとフッター tab, with the header open:
    /// the header is written back, the number goes into the footer and the
    /// footer opens; ページ番号の削除 there leaves the story open.
    #[gpui::test]
    fn a_page_number_put_in_from_an_open_header_opens_the_footer(cx: &mut gpui::TestAppContext) {
        use super::ribbon::Action;
        use super::word_story::StoryAction;
        use super::WordPage;
        use jade_office_model::word::page::{NumberAlignment, PageCommand, Story};
        let (view, cx) = open_contract(cx);
        view.update(cx, |view, cx| {
            view.run_ribbon(Action::EditStory(Story::Header), cx);
        });
        cx.simulate_input("kept");
        view.update(cx, |view, cx| {
            view.run_ribbon(
                Action::Page(PageCommand::PageNumber(
                    Story::Footer,
                    NumberAlignment::Right,
                )),
                cx,
            );
            assert_eq!(
                view.document.story().map(|story| story.role),
                Some(Story::Footer)
            );
            view.run_ribbon(Action::Story(StoryAction::Close), cx);
            assert!(view.document.story_text(Story::Header).starts_with("kept"));
            let footer = view.document.story_text(Story::Footer);
            assert_eq!(footer.trim(), "{PAGE}");
            view.run_ribbon(Action::EditStory(Story::Footer), cx);
            view.run_ribbon(Action::Page(PageCommand::RemovePageNumbers), cx);
            assert_eq!(
                view.document.story().map(|story| story.role),
                Some(Story::Footer)
            );
        });
    }

    /// ⌘M opens the comment bar; Enter puts the comment on the selection,
    /// and the pane's reply and resolve work on it. With changes tracked,
    /// typing is a revision that 元に戻す takes out again.
    #[gpui::test]
    fn comments_are_written_answered_and_changes_decided(cx: &mut gpui::TestAppContext) {
        use super::word_review::CommentEntry;
        use super::AddComment;
        use jade_office_model::word::review::WordReview;
        let (view, cx) = open_contract(cx);
        let paragraph = type_at_start(&view, cx, "Clause one. ");
        view.update(cx, |view, _| {
            view.document
                .select((paragraph, 0), (paragraph, "Clause".len()), 1)
                .unwrap();
            view.insert_at = (paragraph, "Clause".len());
        });
        cx.dispatch_action(AddComment);
        cx.simulate_input("Check this.");
        cx.simulate_keystrokes("enter");
        let id = view.read_with(cx, |view, _| {
            assert!(view.comment_bar.is_none());
            assert!(view.show_comments);
            let comment = view
                .document
                .comments()
                .into_iter()
                .find(|comment| comment.text == "Check this.")
                .expect("the comment went in");
            assert_eq!(comment.anchor.map(|(start, _)| start), Some((paragraph, 0)));
            comment.id
        });
        view.update(cx, |view, cx| {
            view.open_comment_bar(CommentEntry::Reply(id.clone()), String::new(), cx)
        });
        cx.simulate_input("Done.");
        cx.simulate_keystrokes("enter");
        view.update(cx, |view, cx| {
            view.resolve_comment(&id, true, cx);
            let comment = view
                .document
                .comments()
                .into_iter()
                .find(|comment| comment.id == id)
                .unwrap();
            assert_eq!(comment.replies.len(), 1);
            assert!(comment.resolved);

            view.toggle_tracking(cx);
            assert!(view.document.is_tracking_changes());
            view.insert_at = (paragraph, 0);
            view.caret = view.document.place_caret(paragraph, 0);
        });
        let before = view.read_with(cx, |view, _| view.current_paragraph_text());
        cx.simulate_input("new ");
        view.update(cx, |view, cx| {
            assert!(!view.document.revisions().is_empty());
            view.insert_at = (paragraph, 1);
            view.caret = view.document.place_caret(paragraph, 1);
            view.decide_revision(false, cx);
            assert_eq!(view.document.paragraph_text(paragraph).unwrap(), before);
            view.toggle_tracking(cx);
            assert!(!view.document.is_tracking_changes());
        });
    }

    /// Typed with changes tracked, text is drawn as Word marks an insertion
    /// — in the revision colour, underlined — and rejected, as before.
    #[gpui::test]
    fn tracked_typing_is_drawn_as_markup(cx: &mut gpui::TestAppContext) {
        /// Pixels of the pages in the renderer's insertion colour, and the
        /// longest horizontal line of them: an underline, not a glyph. The
        /// line is matched looser, as it is drawn a keystroke's run at a time
        /// and two runs' anti-aliased ends meet in a lighter pixel.
        fn inserted(document: &jade_docx_native_render::NativeDocument) -> (usize, usize) {
            let (mut count, mut longest) = (0, 0);
            for index in 0..document.page_count() {
                let (pixels, width, _) = document.page_pixels(index).unwrap();
                for row in pixels.chunks(width as usize * 4) {
                    let mut run = 0;
                    for pixel in row.chunks(4) {
                        // BGRA, against #1b5e20.
                        let off = [pixel[2], pixel[1], pixel[0]]
                            .iter()
                            .zip([0x1b_u8, 0x5e, 0x20])
                            .map(|(&have, want)| have.abs_diff(want))
                            .max()
                            .unwrap();
                        run = if off <= 64 { run + 1 } else { 0 };
                        count += usize::from(off <= 24);
                        longest = longest.max(run);
                    }
                }
            }
            (count, longest)
        }
        let (view, cx) = open_contract(cx);
        let paragraph = type_at_start(&view, cx, "");
        view.update(cx, |view, cx| {
            // On white paper, where the colour is the renderer's own.
            view.document.set_dark_paper(false).unwrap();
            assert_eq!(inserted(&view.document).0, 0);
            view.toggle_tracking(cx);
            view.insert_at = (paragraph, 0);
            view.caret = view.document.place_caret(paragraph, 0);
        });
        let before = view.read_with(cx, |view, _| view.current_paragraph_text());
        cx.simulate_input("Inserted words ");
        view.update(cx, |view, cx| {
            let (count, longest) = inserted(&view.document);
            assert!(count > 50, "the insertion is coloured: {count} pixels");
            assert!(longest > 80, "and underlined: its longest line {longest}px");
            view.insert_at = (paragraph, 1);
            view.caret = view.document.place_caret(paragraph, 1);
            view.decide_revision(false, cx);
            assert_eq!(view.document.paragraph_text(paragraph).unwrap(), before);
            assert_eq!(inserted(&view.document).0, 0, "rejected, no markup");
        });
    }

    /// A copy keeps its formatting when it is pasted back; a picture goes
    /// in at the caret, and a click on it lets its wrap be set.
    #[gpui::test]
    fn copies_keep_formatting_and_pictures_go_in(cx: &mut gpui::TestAppContext) {
        use super::{Bold, Copy, Paste, Undo};
        let (view, cx) = open_contract(cx);
        let paragraph = type_at_start(&view, cx, "Bold plain ");
        view.update(cx, |view, _| {
            view.document
                .select((paragraph, 0), (paragraph, 4), 1)
                .unwrap();
            view.insert_at = (paragraph, 4);
        });
        cx.dispatch_action(Bold);
        cx.dispatch_action(Copy);
        let end = view.update(cx, |view, _| {
            let end = view.document.paragraph_text(paragraph).unwrap().len();
            view.insert_at = (paragraph, end);
            view.caret = view.document.place_caret(paragraph, end);
            end
        });
        cx.dispatch_action(Paste);
        view.read_with(cx, |view, _| {
            assert_eq!(view.insert_at, (paragraph, end + 4));
            let style = view.document.run_style_at(paragraph, end + 1).unwrap();
            assert_eq!(style.bold, Some(true), "the paste kept the bold");
        });
        cx.dispatch_action(Undo);
        view.read_with(cx, |view, _| {
            assert_eq!(view.document.paragraph_text(paragraph).unwrap().len(), end)
        });

        // A 2×1 PNG.
        let mut png = Vec::new();
        image::RgbaImage::from_raw(2, 1, vec![255, 0, 0, 255, 0, 0, 255, 255])
            .unwrap()
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        view.update(cx, |view, cx| {
            view.insert_at = (paragraph, 0);
            view.insert_picture(png, cx);
            assert!(view.table_status.is_none(), "{:?}", view.table_status);
            let images = view
                .document
                .word_document()
                .paragraph(paragraph)
                .unwrap()
                .runs
                .iter()
                .filter(|run| run.image.is_some())
                .count();
            assert_eq!(images, 1);
        });
    }

    /// A landscape section among portrait ones: the pages centre on the
    /// widest, as Word sets them, and a landscape page wider than the
    /// window starts at its left edge, where scrolling reaches it, rather
    /// than hanging off to the left.
    #[gpui::test]
    fn the_pages_centre_on_a_landscape_sections_wider_page(cx: &mut gpui::TestAppContext) {
        use super::ribbon::Action;
        use crate::editor::Editor;
        use gpui::Focusable;
        use jade_office_model::word::page::PageCommand;
        let path = std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../jade-core/public/fixtures/section-break-types.docx"
        ));
        let (view, cx) =
            cx.add_window_view(|_window, cx| super::open_document_view(&path, cx).unwrap());
        cx.update(|window, cx| window.focus(&view.focus_handle(cx)));
        cx.run_until_parked();
        // The caret's section turns landscape; the others stay portrait.
        let (wide, narrow) = view.update(cx, |view, cx| {
            view.run_ribbon(Action::Page(PageCommand::Landscape(true)), cx);
            view.set_zoom(1.0, cx);
            let widths: Vec<f64> = (0..view.document.page_count())
                .map(|index| view.document.page_box(index).0)
                .collect();
            let wide =
                (0..widths.len()).find(|&i| widths[i] > widths[0].min(widths[widths.len() - 1]));
            let narrow =
                (0..widths.len()).find(|&i| widths[i] < widths[0].max(widths[widths.len() - 1]));
            (
                wide.expect("a landscape page"),
                narrow.expect("a portrait page"),
            )
        });
        cx.run_until_parked();
        let bounds = |view: &gpui::Entity<super::DocumentView>,
                      cx: &mut gpui::VisualTestContext| {
            view.read_with(cx, |view, _| {
                let store = view.page_bounds.borrow();
                (store[wide].unwrap(), store[narrow].unwrap())
            })
        };
        let (wide, narrow) = bounds(&view, cx);
        let centre =
            |b: gpui::Bounds<gpui::Pixels>| f32::from(b.origin.x) + f32::from(b.size.width) / 2.0;
        assert!(
            (centre(wide) - centre(narrow)).abs() < 1.0,
            "{wide:?} {narrow:?}"
        );
        // Zoomed past the window: the wide page starts in view.
        view.update(cx, |view, cx| view.set_zoom(4.0, cx));
        cx.run_until_parked();
        let (wide, narrow) = bounds(&view, cx);
        assert!(f32::from(wide.origin.x) >= 0.0, "{wide:?}");
        assert!(
            (centre(wide) - centre(narrow)).abs() < 1.0,
            "{wide:?} {narrow:?}"
        );
    }

    /// A page turned to landscape is laid out and painted as the same
    /// document opened landscape — its page count, its pitch and every
    /// page's pixels — and the view's page images follow.
    #[gpui::test]
    fn a_page_turned_to_landscape_paints_as_one_opened_landscape(cx: &mut gpui::TestAppContext) {
        use super::ribbon::Action;
        use jade_office_model::word::page::PageCommand;
        let (view, cx) = open_contract(cx);
        view.update(cx, |view, cx| {
            view.run_ribbon(Action::Page(PageCommand::Landscape(true)), cx);
            let mut reopened =
                super::open_document_bytes(&view.document.export_docx().unwrap()).unwrap();
            // Painted at the window's scale and on its paper, as the view's
            // document is.
            reopened
                .set_raster_scale(f64::from(view.raster_scale))
                .unwrap();
            reopened.set_dark_paper(view.document.dark_paper()).unwrap();
            let (width, height) = reopened.layout_page_size();
            assert!(width > height, "opened landscape: {width}x{height}");
            assert_eq!(view.document.layout_page_size(), (width, height));
            assert_eq!(view.document.page_pitch(), reopened.page_pitch());
            assert_eq!(view.document.page_count(), reopened.page_count());
            assert_eq!(view.images.len(), reopened.page_count());
            for index in 0..reopened.page_count() {
                let turned = view.document.page_pixels(index).unwrap();
                let opened = reopened.page_pixels(index).unwrap();
                assert_eq!((turned.1, turned.2), (opened.1, opened.2), "page {index}");
                assert!(turned.0 == opened.0, "page {index} is painted as opened");
                let image = view.images[index].size(0);
                assert_eq!(
                    (image.width.0, image.height.0),
                    (opened.1, opened.2),
                    "page {index}'s image"
                );
            }
        });
    }

    #[test]
    fn file_urls_decode_to_paths() {
        assert_eq!(
            percent_decode("/Users/me/My%20Deck%E8%B3%87%E6%96%99.pptx"),
            "/Users/me/My Deck資料.pptx"
        );
        assert_eq!(percent_decode("/a%2"), "/a%2");
    }

    /// Every action named in a menu, in order.
    fn menu_actions(menus: &[Menu]) -> Vec<&'static str> {
        fn walk(items: &[MenuItem], out: &mut Vec<&'static str>) {
            for item in items {
                match item {
                    MenuItem::Action { action, .. } => out.push(action.name()),
                    MenuItem::Submenu(menu) => walk(&menu.items, out),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        for menu in menus {
            walk(&menu.items, &mut out);
        }
        out
    }

    /// A menu item with no binding shows no shortcut, which is how a command
    /// ends up looking keyboard-inaccessible even when it is not.
    #[test]
    fn every_menu_item_has_a_shortcut() {
        let bound: HashSet<&str> = key_bindings()
            .iter()
            .map(|binding| binding.action().name())
            .collect();

        let missing: Vec<_> = menu_actions(&menus())
            .into_iter()
            .filter(|name| !bound.contains(name))
            .collect();

        assert!(
            missing.is_empty(),
            "menu items with no shortcut: {missing:?}"
        );
    }

    /// Two commands on one key means one of them silently never runs. The key
    /// handler used to resolve this by ordering its match arms — ⇧⌘E before ⌘E
    /// — and an action table has no such ordering to lean on.
    #[test]
    fn no_keystroke_is_bound_twice() {
        let mut seen: HashMap<String, &'static str> = HashMap::new();
        for binding in key_bindings() {
            let keystrokes = binding
                .keystrokes()
                .iter()
                .map(|keystroke| format!("{keystroke:?}"))
                .collect::<Vec<_>>()
                .join(" ");
            let action = binding.action().name();
            if let Some(previous) = seen.insert(keystrokes.clone(), action) {
                panic!("{keystrokes} is bound to both {previous} and {action}");
            }
        }
    }

    /// The shortcuts the key handler still owns must not be bound to an action:
    /// a binding is dispatched first and stops there, so binding one of these
    /// would take it away from the find bar or from caret movement.
    #[test]
    fn the_keys_the_handler_owns_are_not_bound() {
        let bound: HashSet<String> = key_bindings()
            .iter()
            .map(|binding| {
                binding
                    .keystrokes()
                    .iter()
                    .map(|keystroke| format!("{keystroke:?}"))
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();

        for reserved in ["escape", "tab", "enter", "shift-enter", "backspace"] {
            let keystrokes = gpui::KeyBinding::new(reserved, super::Save, None)
                .keystrokes()
                .iter()
                .map(|keystroke| format!("{keystroke:?}"))
                .collect::<Vec<_>>()
                .join(" ");
            assert!(
                !bound.contains(&keystrokes),
                "{reserved} is bound to an action, so the key handler will never see it",
            );
        }
    }
}
