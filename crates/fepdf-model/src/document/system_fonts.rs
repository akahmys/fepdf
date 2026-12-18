//! The fonts this machine has, found where each platform keeps them, for a page whose
//! fonts are not embedded.

use super::{Document, fallback_fonts};
use crate::font::FallbackFontType;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

impl Document {
    #[cfg(target_os = "macos")]
    pub(super) fn load_mac_fallbacks(
        fonts: &mut BTreeMap<FallbackFontType, Arc<Vec<u8>>>,
        missing_types: &[FallbackFontType],
    ) {
        let mac_paths = [
            (
                crate::font::FallbackFontType::JapaneseSerif,
                "/System/Library/Fonts/ヒラギノ明朝 ProN.ttc",
            ),
            (
                crate::font::FallbackFontType::JapaneseSans,
                "/System/Library/Fonts/ヒラギノ角ゴ Interface.ttc",
            ),
            (crate::font::FallbackFontType::Serif, "/System/Library/Fonts/Times.ttc"),
            (crate::font::FallbackFontType::SansSerif, "/System/Library/Fonts/Helvetica.ttc"),
            (crate::font::FallbackFontType::Monospace, "/System/Library/Fonts/Courier.dfont"),
        ];
        for (ftype, path) in mac_paths {
            if missing_types.contains(&ftype)
                && let Ok(data) = std::fs::read(path)
            {
                fonts.insert(ftype, Arc::new(data));
            }
        }
    }

    #[cfg(target_os = "windows")]
    pub(super) fn load_windows_fallbacks(
        fonts: &mut BTreeMap<FallbackFontType, Arc<Vec<u8>>>,
        missing_types: &[FallbackFontType],
    ) {
        let win_paths = [
            (crate::font::FallbackFontType::JapaneseSerif, "C:\\Windows\\Fonts\\msmincho.ttc"),
            (crate::font::FallbackFontType::JapaneseSans, "C:\\Windows\\Fonts\\msgothic.ttc"),
            (crate::font::FallbackFontType::Serif, "C:\\Windows\\Fonts\\times.ttf"),
            (crate::font::FallbackFontType::SansSerif, "C:\\Windows\\Fonts\\arial.ttf"),
            (crate::font::FallbackFontType::Monospace, "C:\\Windows\\Fonts\\cour.ttf"),
        ];
        for (ftype, path) in win_paths {
            if missing_types.contains(&ftype)
                && let Ok(data) = std::fs::read(path)
            {
                fonts.insert(ftype, Arc::new(data));
            }
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    pub(super) fn load_linux_fallbacks(
        fonts: &mut BTreeMap<FallbackFontType, Arc<Vec<u8>>>,
        missing_types: &[FallbackFontType],
    ) {
        // Each type takes the first of its paths that is there. `fonts-japanese-*` are the
        // links Debian's Japanese font packages make; Noto CJK is what an Ubuntu desktop
        // ships, and with only the links named, a Japanese page found no font at all.
        let linux_paths = [
            (
                crate::font::FallbackFontType::JapaneseSerif,
                "/usr/share/fonts/truetype/fonts-japanese-mincho.ttf",
            ),
            (
                crate::font::FallbackFontType::JapaneseSerif,
                "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
            ),
            (
                crate::font::FallbackFontType::JapaneseSans,
                "/usr/share/fonts/truetype/fonts-japanese-gothic.ttf",
            ),
            (
                crate::font::FallbackFontType::JapaneseSans,
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            ),
            (
                crate::font::FallbackFontType::Serif,
                "/usr/share/fonts/truetype/dejavu/DejaVuSerif.ttf",
            ),
            (
                crate::font::FallbackFontType::SansSerif,
                "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
            ),
            (
                crate::font::FallbackFontType::Monospace,
                "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            ),
        ];
        for (ftype, path) in linux_paths {
            if missing_types.contains(&ftype)
                && !fonts.contains_key(&ftype)
                && let Ok(data) = std::fs::read(path)
            {
                fonts.insert(ftype, Arc::new(data));
            }
        }
    }

    pub(super) fn load_platform_fallback_fonts(
        fonts: &mut BTreeMap<FallbackFontType, Arc<Vec<u8>>>,
        missing_types: &[FallbackFontType],
    ) {
        #[cfg(target_os = "macos")]
        Self::load_mac_fallbacks(fonts, missing_types);

        #[cfg(target_os = "windows")]
        Self::load_windows_fallbacks(fonts, missing_types);

        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        Self::load_linux_fallbacks(fonts, missing_types);
    }

    /// Gives this document the fallback faces, read from disk the first time one is asked
    /// for rather than here.
    ///
    /// **Read on use, not on open** (ROADMAP AE-8b). Reading them here put about 25 MB
    /// into every document opened, 2.3 to 5.8 ms of it on this machine, which was most of
    /// opening a small file; and a document whose fonts are all embedded never asks.
    ///
    /// The assembly itself is [`crate::document::fallback_fonts`], because three callers
    /// wanted it and each had written its own: this one, `VelloBackend::load_system_fonts`
    /// with no platform fallback under it, and `fepdf-cli`'s `host_cjk_fallbacks` with a
    /// hand-written path list that named macOS and Debian and no Windows at all.
    pub fn load_system_fonts(&mut self) {
        self.system_fonts = SystemFonts::on_first_use();
    }
}

/// The fallback faces, keyed by the kind of face each stands in for.
pub type FontMap = Arc<BTreeMap<FallbackFontType, Arc<Vec<u8>>>>;

/// The fallback faces a document draws with when it embeds none, read once and only when
/// one is first asked for. Copies share what was read.
#[derive(Clone, Debug)]
pub struct SystemFonts(Arc<OnceLock<FontMap>>);

impl SystemFonts {
    /// None at all, and none read later: what a document has while it is being read, so
    /// that ingestion finds the same faces it always did.
    #[must_use]
    pub fn none() -> Self {
        Self::given(BTreeMap::new())
    }

    /// These faces, and no others.
    #[must_use]
    pub fn given(fonts: BTreeMap<FallbackFontType, Arc<Vec<u8>>>) -> Self {
        Self(Arc::new(OnceLock::from(Arc::new(fonts))))
    }

    /// The platform's faces, read by [`fallback_fonts`] when one is first asked for.
    #[must_use]
    pub fn on_first_use() -> Self {
        Self(Arc::new(OnceLock::new()))
    }

    /// Every face, reading them if nothing has yet.
    #[must_use]
    pub fn all(&self) -> &FontMap {
        self.0.get_or_init(|| Arc::new(fallback_fonts()))
    }

    /// Whether the faces are in memory: given, or read because one was asked for.
    #[must_use]
    pub fn is_read(&self) -> bool {
        self.0.get().is_some()
    }

    /// The face that stands in for `kind`, reading them if nothing has yet.
    #[must_use]
    pub fn get(&self, kind: &FallbackFontType) -> Option<&Arc<Vec<u8>>> {
        self.all().get(kind)
    }
}
