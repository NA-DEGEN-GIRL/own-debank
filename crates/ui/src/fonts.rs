//! Which system font has the Korean (and other non-Latin) letters.
//!
//! Slint 1.19.1 (fontique 0.12) only learns this from `/system/etc/fonts.xml`, and only from fonts listed with a
//! `postScriptName` that exists. Phone makers edit that file: on a Galaxy Z Fold8 every Korean letter was an empty
//! box. So Android itself is asked, and if it does not answer, the installed fonts are searched.
use slint::fontique_012::fontique::{Collection, FallbackKey, FamilyId, FamilyInfo, FontInfo, FontStyle, GenericFamily, Script, SourceKind};
use std::{
    ffi::{CStr, CString, OsStr, c_char, c_int, c_void},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
};

/// Script, a language that uses it and a letter only its fonts have.
const SCRIPTS: &[(&[u8; 4], &str, char)] = &[
    (b"Hang", "ko-KR", '가'),
    (b"Hani", "zh-Hans", '们'),
    (b"Hira", "ja-JP", 'あ'),
    (b"Kana", "ja-JP", 'ア'),
    (b"Thai", "th-TH", 'ก'),
    (b"Arab", "ar", 'ب'),
    (b"Hebr", "he", 'א'),
    (b"Deva", "hi", 'क'),
];

/// Call once Slint is set up and before the first text is drawn.
pub fn set_fallbacks() {
    let mut fonts = slint::fontique_012::shared_collection();
    let matcher = Matcher::load();
    for (script, language, letter) in SCRIPTS {
        if let Some(family) = family_with(&mut fonts, matcher.as_ref(), language, *letter) {
            fonts.set_fallbacks(FallbackKey::new(Script::from_bytes(**script), None), std::iter::once(family));
        }
    }
    // Known by the name "Noto Color Emoji" only; Samsung has its own.
    if fonts.generic_families(GenericFamily::Emoji).next().is_none()
        && let Some(family) = family_with(&mut fonts, matcher.as_ref(), "und-Zsye", '😀')
    {
        fonts.set_generic_families(GenericFamily::Emoji, std::iter::once(family));
    }
}

fn family_with(fonts: &mut Collection, matcher: Option<&Matcher>, language: &str, letter: char) -> Option<FamilyId> {
    if let Some((path, index)) = matcher.and_then(|m| m.find(language, letter)) {
        let find = |fonts: &mut Collection| {
            let is_it = |f: &FontInfo| f.index() == index && matches!(f.source().kind(), SourceKind::Path(p) if **p == *path);
            families(fonts).iter().find(|f| f.fonts().iter().any(|f| is_it(f) && has(f, letter))).map(FamilyInfo::id)
        };
        let known = find(fonts).or_else(|| {
            // Slint knows only /system/fonts; updated or vendor fonts are elsewhere.
            fonts.load_fonts_from_paths([&path]);
            find(fonts)
        });
        if known.is_some() {
            return known;
        }
    }
    families(fonts)
        .iter()
        .filter(|f| f.default_font().is_some_and(|f| f.style() == FontStyle::Normal && has(f, letter)))
        .min_by_key(|f| {
            let name = f.name().to_lowercase();
            let odd = ["serif", "mono", "condensed"].iter().any(|w| name.contains(w));
            (odd, !name.contains("sans"), name)
        })
        .map(FamilyInfo::id)
}
fn families(fonts: &mut Collection) -> Vec<FamilyInfo> {
    let ids: Vec<_> = fonts.family_ids().collect();
    ids.into_iter().filter_map(|id| fonts.family(id)).collect()
}
fn has(font: &FontInfo, letter: char) -> bool {
    // Files are mapped, not read.
    font.load(None).is_some_and(|data| {
        font.charmap_index().charmap(data.as_ref()).and_then(|m| m.map(letter)).is_some_and(|glyph| glyph != 0)
    })
}

unsafe extern "C" {
    fn dlopen(name: *const c_char, flags: c_int) -> *mut c_void;
    fn dlsym(library: *mut c_void, name: *const c_char) -> *mut c_void;
}

/// `AFontMatcher` of the NDK. Looked up at run time because it needs Android 10 and the app runs from 8.
struct Matcher {
    create: unsafe extern "C" fn() -> *mut c_void,
    destroy: unsafe extern "C" fn(*mut c_void),
    set_locales: unsafe extern "C" fn(*mut c_void, *const c_char),
    find: unsafe extern "C" fn(*const c_void, *const c_char, *const u16, u32, *mut u32) -> *mut c_void,
    path: unsafe extern "C" fn(*const c_void) -> *const c_char,
    index: unsafe extern "C" fn(*const c_void) -> usize,
    close: unsafe extern "C" fn(*mut c_void),
}
impl Matcher {
    #[expect(clippy::missing_transmute_annotations, reason = "the fields give the types")]
    fn load() -> Option<Self> {
        const RTLD_NOW: c_int = 2;
        // Safety: a system library that is never closed; the signatures are those of font_matcher.h and font.h.
        unsafe {
            let library = dlopen(c"libandroid.so".as_ptr(), RTLD_NOW);
            if library.is_null() {
                return None;
            }
            macro_rules! function {
                ($name:literal) => {{
                    let f = dlsym(library, $name.as_ptr());
                    if f.is_null() {
                        return None;
                    }
                    std::mem::transmute(f)
                }};
            }
            Some(Self {
                create: function!(c"AFontMatcher_create"),
                destroy: function!(c"AFontMatcher_destroy"),
                set_locales: function!(c"AFontMatcher_setLocales"),
                find: function!(c"AFontMatcher_match"),
                path: function!(c"AFont_getFontFilePath"),
                index: function!(c"AFont_getCollectionIndex"),
                close: function!(c"AFont_close"),
            })
        }
    }

    /// File and index in it of the font Android draws `letter` with.
    fn find(&self, language: &str, letter: char) -> Option<(PathBuf, u32)> {
        let language = CString::new(language).ok()?;
        let mut buffer = [0; 2];
        let text = letter.encode_utf16(&mut buffer);
        // Safety: `text` is not empty, and the font stays open until its path is copied.
        unsafe {
            let matcher = (self.create)();
            (self.set_locales)(matcher, language.as_ptr());
            let font = (self.find)(matcher, c"sans-serif".as_ptr(), text.as_ptr(), text.len() as u32, std::ptr::null_mut());
            (self.destroy)(matcher);
            if font.is_null() {
                return None;
            }
            let path = PathBuf::from(OsStr::from_bytes(CStr::from_ptr((self.path)(font)).to_bytes()));
            let index = (self.index)(font) as u32;
            (self.close)(font);
            Some((path, index))
        }
    }
}
