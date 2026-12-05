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
    rtf: Option<Box<mac::Rtf>>,
}

impl External {
    fn has_rtf_data(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.rtf.as_ref().is_some_and(|rtf| rtf.data().is_some())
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

    fn take_rtf_clip(&mut self) -> Option<RichClip> {
        #[cfg(target_os = "macos")]
        {
            (*self.rtf.take()?).into_clip()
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
        if let Some(clip) = self.html_clip().or_else(|| self.take_rtf_clip()) {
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
                // Capture the bytes while the dialog opens, in case the
                // pasteboard is replaced before the user confirms.
                if external.has_rtf_data() {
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
            Self::External(mut external) => match format {
                PasteFormat::Html => external.html_clip(),
                PasteFormat::FormattedText => external.take_rtf_clip(),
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

#[cfg(all(target_os = "macos", not(test)))]
pub(crate) fn has_native_plain_text() -> bool {
    mac::has_plain_text(&mac::general())
}

pub(crate) fn read(cx: &App) -> Option<Contents> {
    #[cfg(all(target_os = "macos", not(test)))]
    if let Some(external) = mac::read(&mac::general()) {
        if external.html.is_some() || external.rtf.is_some() {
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
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{
        NSPasteboard, NSPasteboardItem, NSPasteboardTypeHTML, NSPasteboardTypeRTF,
        NSPasteboardTypeString,
    };
    use objc2_foundation::{NSArray, NSData, NSString};

    use super::{External, RichClip};

    const MAX_RTF_BYTES: usize = 32 * 1024 * 1024;

    pub(super) struct Rtf {
        item: Retained<NSPasteboardItem>,
        data: OnceCell<Option<Retained<NSData>>>,
        clip: OnceCell<Option<RichClip>>,
    }

    impl Rtf {
        pub(super) fn data(&self) -> Option<&NSData> {
            // Reading promised data can ask the source application to generate it.
            self.data
                .get_or_init(|| {
                    self.item
                        .dataForType(unsafe { NSPasteboardTypeRTF })
                        .filter(|data| (1..=MAX_RTF_BYTES).contains(&data.length()))
                })
                .as_deref()
        }

        fn decode(&self) -> Option<RichClip> {
            let clip = RichClip::from_rtf(&self.data()?.to_vec()).ok()?;
            (!clip.paragraphs.is_empty()).then_some(clip)
        }

        pub(super) fn plain_text(&self) -> Option<String> {
            let clip = self.clip.get_or_init(|| self.decode()).as_ref()?;
            let text = clip.plain_text();
            (!text.is_empty()).then_some(text)
        }

        pub(super) fn into_clip(mut self) -> Option<RichClip> {
            self.clip.take().unwrap_or_else(|| self.decode())
        }
    }

    #[cfg(not(test))]
    pub(super) fn general() -> Retained<NSPasteboard> {
        NSPasteboard::generalPasteboard()
    }

    pub(super) fn has_plain_text(board: &NSPasteboard) -> bool {
        // GPUI returns a string before trying image types when this type is listed.
        let plain_type = unsafe { NSPasteboardTypeString };
        board
            .types()
            .is_some_and(|types| types.containsObject(plain_type))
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
        let rtf = types.containsObject(rtf_type).then(|| {
            Box::new(Rtf {
                item,
                data: OnceCell::new(),
                clip: OnceCell::new(),
            })
        });
        (text.is_some() || html.is_some() || rtf.is_some()).then_some(External { text, html, rtf })
    }

    #[cfg(test)]
    #[test]
    fn appkit_picture_probe_can_skip_a_board_that_advertises_text() {
        use objc2_app_kit::NSPasteboardTypePNG;

        let board = NSPasteboard::pasteboardWithUniqueName();
        let image_only = NSPasteboardItem::new();
        let png = NSData::with_bytes(b"\x89PNG\r\n\x1a\n");
        let (png_type, plain_type) = unsafe { (NSPasteboardTypePNG, NSPasteboardTypeString) };
        assert!(image_only.setData_forType(&png, png_type));
        assert!(
            board.writeObjects(&NSArray::from_slice(&[ProtocolObject::from_ref(
                &*image_only
            )]))
        );
        assert!(!has_plain_text(&board));

        let both = NSPasteboardItem::new();
        assert!(both.setData_forType(&png, png_type));
        assert!(both.setString_forType(&NSString::from_str(""), plain_type));
        board.clearContents();
        assert!(board.writeObjects(&NSArray::from_slice(&[ProtocolObject::from_ref(&*both)])));
        assert!(has_plain_text(&board));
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
            concat!(
                r"{\rtf1\ansi\deff0{\fonttbl{\f0 Times New Roman;}{\f1 Helvetica;}}",
                r"{\colortbl;\red0\green85\blue153;}\fs26 Before\par",
                r"\trowd\trgaph108\cellx2400\cellx4800\intbl\qc\f1\fs32\cf1\b A\b0\cf0\cell",
                r"\intbl\ql\f0\fs20 B{\pict\pngblip\picw1\pich1\picwgoal240\pichgoal240 ",
                "89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c02",
                "0000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082",
                r"}\cell\row\pard\par \u26085?\u26412?}"
            )
            .as_bytes(),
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
        assert_eq!(clip.pictures.len(), 1);
        let picture = &clip.pictures[0];
        assert_eq!((picture.paragraph, picture.offset), (table.first + 1, 1));
        assert_eq!(
            (picture.mime.as_str(), picture.width, picture.height),
            ("image/png", 16.0, 16.0)
        );
        assert_eq!(picture.bytes.len(), 68);
        assert!(picture.bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        assert!(clip.plain_text().ends_with("日本"));
    }

    #[cfg(test)]
    #[test]
    fn appkit_requests_promised_rtf_only_when_used() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        use objc2::runtime::{NSObject, NSObjectProtocol};
        use objc2::{define_class, msg_send, AnyThread, DefinedClass};
        use objc2_app_kit::NSPasteboardItemDataProvider;

        use super::{Contents, PasteFormat, PasteMode};

        define_class!(
            #[unsafe(super(NSObject))]
            #[ivars = Arc<AtomicUsize>]
            struct TestRtfProvider;

            unsafe impl NSObjectProtocol for TestRtfProvider {}

            unsafe impl NSPasteboardItemDataProvider for TestRtfProvider {
                #[unsafe(method(pasteboard:item:provideDataForType:))]
                fn provide_data(&self, _board: Option<&NSPasteboard>, item: &NSPasteboardItem, kind: &NSString) {
                    self.ivars().fetch_add(1, Ordering::Relaxed);
                    item.setData_forType(&NSData::with_bytes(br"{\rtf1\ansi\b RTF}"), kind);
                }
            }
        );

        let board = NSPasteboard::pasteboardWithUniqueName();
        let requests = Arc::new(AtomicUsize::new(0));
        let provider: Retained<TestRtfProvider> = unsafe {
            msg_send![
                super(TestRtfProvider::alloc().set_ivars(requests.clone())),
                init
            ]
        };
        let item = NSPasteboardItem::new();
        let rtf_type = unsafe { NSPasteboardTypeRTF };
        assert!(item.setDataProvider_forTypes(
            ProtocolObject::from_ref(&*provider),
            &NSArray::from_slice(&[rtf_type]),
        ));
        assert!(
            item.setString_forType(&NSString::from_str("<p>HTML</p>"), unsafe {
                NSPasteboardTypeHTML
            })
        );
        assert!(
            item.setString_forType(&NSString::from_str("Plain"), unsafe {
                NSPasteboardTypeString
            })
        );
        assert!(board.writeObjects(&NSArray::from_slice(&[ProtocolObject::from_ref(&*item)])));

        let contents = Contents::External(read(&board).unwrap());
        assert_eq!(
            contents
                .into_clip(PasteMode::KeepSource)
                .unwrap()
                .plain_text(),
            "HTML"
        );
        assert_eq!(requests.load(Ordering::Relaxed), 0);
        let contents = Contents::External(read(&board).unwrap());
        assert_eq!(
            contents
                .into_clip(PasteMode::TextOnly)
                .unwrap()
                .plain_text(),
            "Plain"
        );
        assert_eq!(requests.load(Ordering::Relaxed), 0);

        let dialog = Contents::External(read(&board).unwrap());
        assert!(dialog.formats().contains(&PasteFormat::FormattedText));
        assert_eq!(requests.load(Ordering::Relaxed), 1);
        assert!(write(&board, "new copy", "<p>new copy</p>"));
        assert_eq!(
            dialog
                .into_format(PasteFormat::FormattedText)
                .unwrap()
                .plain_text(),
            "RTF"
        );
        assert_eq!(requests.load(Ordering::Relaxed), 1);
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
