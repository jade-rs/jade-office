//! The plain text, HTML and native RTF representations of the Word clipboard.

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
    External(External),
}

pub(crate) enum Paste {
    Text(String),
    Rich(RichClip),
}

#[derive(Default)]
pub(crate) struct External {
    text: Option<String>,
    html: Option<String>,
    #[cfg(target_os = "macos")]
    rtf: Option<mac::Rtf>,
}

impl External {
    fn has_rtf(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.rtf.is_some()
        }
        #[cfg(not(target_os = "macos"))]
        false
    }

    fn text_from_rtf(&self) -> Option<String> {
        #[cfg(target_os = "macos")]
        {
            self.rtf.as_ref()?.plain_text()
        }
        #[cfg(not(target_os = "macos"))]
        None
    }

    fn html_clip(&self) -> Option<RichClip> {
        self.html.as_deref().and_then(import_html)
    }

    fn rtf_clip(&self) -> Option<RichClip> {
        #[cfg(target_os = "macos")]
        {
            self.rtf.as_ref()?.clip()
        }
        #[cfg(not(target_os = "macos"))]
        None
    }

    fn into_paste(mut self, mode: PasteMode) -> Option<Paste> {
        if mode == PasteMode::TextOnly {
            return self
                .text
                .take()
                .or_else(|| self.text_from_rtf())
                .map(Paste::Text)
                .or_else(|| self.html_clip().map(Paste::Rich));
        }
        if let Some(clip) = self.html_clip().or_else(|| self.rtf_clip()) {
            return Some(Paste::Rich(clip));
        }
        self.text
            .take()
            .or_else(|| self.text_from_rtf())
            .map(Paste::Text)
    }
}

impl Contents {
    pub(crate) fn is_internal(&self) -> bool {
        matches!(self, Self::Internal(_))
    }

    pub(crate) fn formats(&self) -> Vec<PasteFormat> {
        match self {
            Self::Internal(_) => PasteFormat::available(true),
            Self::External(external) => {
                let mut formats = Vec::new();
                if external.html.is_some() {
                    formats.push(PasteFormat::Html);
                }
                if external.has_rtf() {
                    formats.push(PasteFormat::FormattedText);
                }
                formats.extend(PasteFormat::available(false));
                formats
            }
        }
    }

    pub(crate) fn into_paste(self, mode: PasteMode) -> Option<Paste> {
        match self {
            Self::Internal(clip) => Some(Paste::Rich(clip)),
            Self::External(external) => external.into_paste(mode),
        }
    }

    pub(crate) fn into_clip(self, mode: PasteMode) -> Option<RichClip> {
        match self.into_paste(mode)? {
            Paste::Rich(clip) => Some(clip),
            Paste::Text(text) => Some(RichClip::from_text(&text)),
        }
    }

    pub(crate) fn into_format(self, format: PasteFormat) -> Option<RichClip> {
        match self {
            Self::Internal(clip) => Some(clip),
            Self::External(external) => match format {
                PasteFormat::Html => external.html_clip(),
                PasteFormat::FormattedText => external.rtf_clip(),
                PasteFormat::UnformattedText | PasteFormat::UnicodeText => {
                    Self::External(external).into_clip(PasteMode::TextOnly)
                }
                PasteFormat::WordDocument => None,
            },
        }
    }

    pub(crate) fn preview(&self) -> String {
        match self {
            Self::Internal(clip) => clip.plain_text(),
            Self::External(external) => external
                .text
                .clone()
                .or_else(|| external.text_from_rtf())
                .or_else(|| external.html_clip().map(|clip| clip.plain_text()))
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
    if let Some(external) = mac::read(&mac::general()) {
        if external.html.is_some() || external.has_rtf() {
            return Some(classify(external));
        }
    }
    let item = cx.read_from_clipboard()?;
    let html = match item.entries() {
        [ClipboardEntry::String(entry)] => entry
            .metadata_json::<BTreeMap<String, String>>()
            .and_then(|mut values| values.remove(HTML)),
        _ => None,
    };
    let text = item.text();
    (text.is_some() || html.is_some()).then(|| {
        classify(External {
            text,
            html,
            ..External::default()
        })
    })
}

fn classify(external: External) -> Contents {
    let clip = external.text.as_deref().and_then(|text| {
        COPIED.with(|kept| {
            kept.borrow()
                .as_ref()
                .filter(|copy| copy.matches(text, external.html.as_deref()))
                .map(|copy| copy.clip.clone())
        })
    });
    match clip {
        Some(clip) => Contents::Internal(clip),
        None => Contents::External(external),
    }
}

#[cfg(target_os = "macos")]
mod mac {
    use std::cell::OnceCell;

    use objc2::rc::Retained;
    use objc2::runtime::{AnyObject, ProtocolObject};
    use objc2::AnyThread;
    use objc2_app_kit::{
        NSAttributedStringAppKitDocumentFormats, NSAttributedStringDocumentFormats,
        NSCharacterEncodingDocumentAttribute, NSDocumentTypeDocumentAttribute,
        NSExcludedElementsDocumentAttribute, NSHTMLTextDocumentType, NSPasteboard,
        NSPasteboardItem, NSPasteboardTypeHTML, NSPasteboardTypeRTF, NSPasteboardTypeString,
    };
    use objc2_foundation::{
        NSArray, NSAttributedString, NSData, NSDictionary, NSNumber, NSRange, NSString,
        NSUTF8StringEncoding,
    };

    use super::{External, RichClip};

    const MAX_RTF_BYTES: usize = 32 * 1024 * 1024;

    pub(super) struct Rtf {
        data: Retained<NSData>,
        document: OnceCell<Option<Retained<NSAttributedString>>>,
    }

    impl Rtf {
        fn document(&self) -> Option<&NSAttributedString> {
            self.document
                .get_or_init(|| {
                    // AppKit reads RTF data and would populate the document attributes
                    // dictionary only if an output pointer was provided.
                    unsafe {
                        NSAttributedString::initWithRTF_documentAttributes(
                            NSAttributedString::alloc(),
                            &self.data,
                            None,
                        )
                    }
                })
                .as_deref()
        }

        pub(super) fn plain_text(&self) -> Option<String> {
            let text = self.document()?.string().to_string();
            (!text.is_empty()).then_some(text)
        }

        pub(super) fn clip(&self) -> Option<RichClip> {
            let document = self.document()?;
            // Excluding the style sheet has AppKit write the declarations inline.
            let excluded = NSArray::from_retained_slice(
                &["HEAD", "STYLE", "FONT", "XML"].map(NSString::from_str),
            );
            let encoding = NSNumber::new_usize(NSUTF8StringEncoding);
            // The document type is an NSString, the encoding an NSNumber and
            // the excluded elements an NSArray of NSStrings.
            let data = unsafe {
                let values: [&AnyObject; 3] = [NSHTMLTextDocumentType, &encoding, &excluded];
                let options = NSDictionary::from_slices(
                    &[
                        NSDocumentTypeDocumentAttribute,
                        NSCharacterEncodingDocumentAttribute,
                        NSExcludedElementsDocumentAttribute,
                    ],
                    &values,
                );
                document
                    .dataFromRange_documentAttributes_error(
                        NSRange::new(0, document.length()),
                        &options,
                    )
                    .ok()?
            };
            let html = String::from_utf8(data.to_vec()).ok()?;
            let clip = RichClip::from_cocoa_html(&html);
            (!clip.paragraphs.is_empty()).then_some(clip)
        }
    }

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

    pub(super) fn read(board: &NSPasteboard) -> Option<External> {
        let items = board.pasteboardItems()?;
        let item = items.firstObject()?;
        // Read all representations from the same pasteboard item.
        let (plain_type, html_type, rtf_type) = unsafe {
            (
                NSPasteboardTypeString,
                NSPasteboardTypeHTML,
                NSPasteboardTypeRTF,
            )
        };
        let types = item.types();
        let text = item
            .stringForType(plain_type)
            .map(|value| value.to_string());
        let html = types
            .containsObject(html_type)
            .then(|| item.stringForType(html_type))
            .flatten()
            .map(|value| value.to_string());
        let rtf = types
            .containsObject(rtf_type)
            .then(|| item.dataForType(rtf_type))
            .flatten()
            .filter(|data| (1..=MAX_RTF_BYTES).contains(&data.length()))
            .map(|data| Rtf {
                data,
                document: OnceCell::new(),
            });
        (text.is_some() || html.is_some() || rtf.is_some()).then_some(External { text, html, rtf })
    }

    #[cfg(test)]
    #[test]
    fn appkit_reads_standard_html_and_plain_text_on_the_same_item() {
        let board = NSPasteboard::pasteboardWithUniqueName();
        let html = "<table><tr><td>表</td></tr></table>";
        assert!(write(&board, "表", html));
        let item = read(&board).unwrap();
        assert_eq!(item.text.as_deref(), Some("表"));
        assert_eq!(item.html.as_deref(), Some(html));
        assert_eq!(item.html_clip().unwrap().tables.len(), 1);
    }

    #[cfg(test)]
    #[test]
    fn appkit_reads_a_pasteboard_with_only_rtf() {
        use super::{Contents, PasteFormat};

        let board = NSPasteboard::pasteboardWithUniqueName();
        let item = NSPasteboardItem::new();
        let rtf = NSData::with_bytes(
            br"{\rtf1\ansi\deff0{\fonttbl{\f0 Times New Roman;}{\f1 Helvetica;}}{\colortbl;\red0\green85\blue153;}\fs26 Before\par\trowd\trgaph108\cellx2400\cellx4800\intbl\qc\f1\fs32\cf1\b A\b0\cf0\cell\intbl\ql\f0\fs20 B\cell\row\pard\par \u26085?\u26412?}",
        );
        // AppKit supplies the immutable pasteboard type constant.
        assert!(item.setData_forType(&rtf, unsafe { NSPasteboardTypeRTF }));
        assert!(board.writeObjects(&NSArray::from_slice(&[ProtocolObject::from_ref(&*item)])));
        let item = read(&board).unwrap();
        assert!(item.html.is_none());
        let contents = Contents::External(item);
        assert_eq!(contents.formats()[0], PasteFormat::FormattedText);
        let clip = contents.into_format(PasteFormat::FormattedText).unwrap();
        let table = &clip.tables[0];
        assert_eq!(table.columns, 2);
        let first = &clip.paragraphs[table.first];
        assert_eq!(first.alignment.as_deref(), Some("center"));
        let styled = &first.runs[0];
        assert_eq!(styled.text, "A");
        assert_eq!(styled.style.bold, Some(true));
        assert_eq!(styled.style.color.as_deref(), Some("005599"));
        assert_eq!(styled.style.font_size, Some(16.0));
        assert_eq!(
            clip.paragraphs[table.first + 1].runs[0]
                .style
                .font_family
                .as_deref(),
            Some("Times New Roman")
        );
        assert!(clip.plain_text().ends_with("日本"));
    }

    #[cfg(test)]
    #[test]
    fn appkit_paste_special_selects_the_requested_representation() {
        use super::{Contents, PasteFormat, PasteMode};

        let board = NSPasteboard::pasteboardWithUniqueName();
        let item = NSPasteboardItem::new();
        // These types select the corresponding standard representations.
        unsafe {
            assert!(item.setData_forType(
                &NSData::with_bytes(br"{\rtf1\ansi\b RTF}"),
                NSPasteboardTypeRTF
            ));
            assert!(
                item.setString_forType(&NSString::from_str("<p>HTML</p>"), NSPasteboardTypeHTML)
            );
            assert!(item.setString_forType(&NSString::from_str("Plain"), NSPasteboardTypeString));
        }
        assert!(board.writeObjects(&NSArray::from_slice(&[ProtocolObject::from_ref(&*item)])));
        let contents = || Contents::External(read(&board).unwrap());
        assert_eq!(
            contents().formats()[..2],
            [PasteFormat::Html, PasteFormat::FormattedText]
        );
        assert_eq!(
            contents()
                .into_clip(PasteMode::KeepSource)
                .unwrap()
                .plain_text(),
            "HTML"
        );
        assert_eq!(
            contents()
                .into_format(PasteFormat::FormattedText)
                .unwrap()
                .plain_text(),
            "RTF"
        );
        assert_eq!(
            contents()
                .into_format(PasteFormat::UnformattedText)
                .unwrap()
                .plain_text(),
            "Plain"
        );
    }
}
