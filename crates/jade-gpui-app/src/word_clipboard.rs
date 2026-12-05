//! The plain text and HTML representations of the desktop Word clipboard.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{App, ClipboardEntry, ClipboardItem};
use jade_office_model::word::clipboard::{PasteFormat, PasteMode, RichClip, RichClipboardCopy};

const HTML: &str = "text/html";

thread_local! {
    static COPIED: RefCell<Option<RichClipboardCopy>> = const { RefCell::new(None) };
}

pub(crate) fn write(cx: &App, text: String, clip: Option<RichClip>) {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let copy = clip.map(|clip| {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let marker = format!("{}-{time}-{sequence}", std::process::id());
        RichClipboardCopy::new(clip, text.clone(), marker)
    });
    if let Some(copy) = &copy {
        #[cfg(all(target_os = "macos", not(test)))]
        let written = mac::write(&mac::general(), &text, copy.html());
        #[cfg(any(not(target_os = "macos"), test))]
        let written = false;
        if !written {
            cx.write_to_clipboard(ClipboardItem::new_string_with_json_metadata(
                text,
                BTreeMap::from([(HTML, copy.html())]),
            ));
        }
    } else {
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }
    COPIED.with(|kept| *kept.borrow_mut() = copy);
}

pub(crate) enum Contents {
    Internal(RichClip),
    External {
        text: Option<String>,
        html: Option<String>,
    },
}

impl Contents {
    pub(crate) fn is_internal(&self) -> bool {
        matches!(self, Self::Internal(_))
    }

    pub(crate) fn formats(&self) -> Vec<PasteFormat> {
        match self {
            Self::Internal(_) => PasteFormat::available(true),
            Self::External { html: Some(_), .. } => vec![
                PasteFormat::Html,
                PasteFormat::UnformattedText,
                PasteFormat::UnicodeText,
            ],
            Self::External { .. } => PasteFormat::available(false),
        }
    }

    pub(crate) fn into_clip(self, mode: PasteMode) -> Option<RichClip> {
        match self {
            Self::Internal(clip) => Some(clip),
            Self::External { text, html } => {
                if mode != PasteMode::TextOnly || text.is_none() {
                    if let Some(clip) = html.as_deref().and_then(import_html) {
                        return Some(clip);
                    }
                }
                text.as_deref().map(RichClip::from_text)
            }
        }
    }

    pub(crate) fn preview(&self) -> String {
        match self {
            Self::Internal(clip) => clip.plain_text(),
            Self::External {
                text: Some(text), ..
            } => text.clone(),
            Self::External { html, .. } => html
                .as_deref()
                .and_then(import_html)
                .map(|clip| clip.plain_text())
                .unwrap_or_default(),
        }
    }
}

pub(crate) fn import_html(html: &str) -> Option<RichClip> {
    let clip = RichClip::from_html(html);
    (!clip.paragraphs.is_empty()).then_some(clip)
}

pub(crate) fn read(cx: &App) -> Option<Contents> {
    #[cfg(all(target_os = "macos", not(test)))]
    if let Some((text, Some(html))) = mac::read(&mac::general()) {
        return Some(classify(text, Some(html)));
    }
    let item = cx.read_from_clipboard()?;
    let html = match item.entries() {
        [ClipboardEntry::String(entry)] => entry
            .metadata_json::<BTreeMap<String, String>>()
            .and_then(|mut values| values.remove(HTML)),
        _ => None,
    };
    let text = item.text();
    (text.is_some() || html.is_some()).then(|| classify(text, html))
}

fn classify(text: Option<String>, html: Option<String>) -> Contents {
    let clip = text.as_deref().and_then(|text| {
        COPIED.with(|kept| {
            kept.borrow()
                .as_ref()
                .filter(|copy| copy.matches(text, html.as_deref()))
                .map(|copy| copy.clip.clone())
        })
    });
    match clip {
        Some(clip) => Contents::Internal(clip),
        None => Contents::External { text, html },
    }
}

#[cfg(target_os = "macos")]
mod mac {
    #[cfg(not(test))]
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{
        NSPasteboard, NSPasteboardItem, NSPasteboardTypeHTML, NSPasteboardTypeString,
    };
    use objc2_foundation::{NSArray, NSString};

    #[cfg(not(test))]
    pub(super) fn general() -> Retained<NSPasteboard> {
        NSPasteboard::generalPasteboard()
    }

    pub(super) fn write(board: &NSPasteboard, text: &str, html: &str) -> bool {
        let item = NSPasteboardItem::new();
        // AppKit provides immutable string constants for these standard types.
        let (plain_type, html_type) = unsafe { (NSPasteboardTypeString, NSPasteboardTypeHTML) };
        if !item.setString_forType(&NSString::from_str(text), plain_type)
            || !item.setString_forType(&NSString::from_str(html), html_type)
        {
            return false;
        }
        let objects = NSArray::from_slice(&[ProtocolObject::from_ref(&*item)]);
        board.clearContents();
        board.writeObjects(&objects)
    }

    pub(super) fn read(board: &NSPasteboard) -> Option<(Option<String>, Option<String>)> {
        let items = board.pasteboardItems()?;
        let item = items.firstObject()?;
        // Read both representations from the same pasteboard item.
        let (plain_type, html_type) = unsafe { (NSPasteboardTypeString, NSPasteboardTypeHTML) };
        let text = item
            .stringForType(plain_type)
            .map(|value| value.to_string());
        let html = item.stringForType(html_type).map(|value| value.to_string());
        (text.is_some() || html.is_some()).then_some((text, html))
    }

    #[cfg(test)]
    #[test]
    fn appkit_reads_standard_html_and_plain_text_on_the_same_item() {
        let board = NSPasteboard::pasteboardWithUniqueName();
        let html = "<table><tr><td>表</td></tr></table>";
        assert!(write(&board, "表", html));
        let (plain, rich) = read(&board).unwrap();
        assert_eq!(plain.as_deref(), Some("表"));
        assert_eq!(rich.as_deref(), Some(html));
        assert_eq!(super::import_html(&rich.unwrap()).unwrap().tables.len(), 1);
    }
}
