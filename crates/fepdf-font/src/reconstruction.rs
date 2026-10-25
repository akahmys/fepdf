// `FontReconstructor`'s methods are in three files (ROADMAP Y-7): the entry and SFNT
// patching here, Type 1 transcoding in `type1`, and the tables built in `sfnt_tables`.
/// The SFNT tables a reconstructed program needs, and the container around them.
mod sfnt_tables;
/// A Type 1 program made a CFF one.
pub(crate) mod type1;
/// One Type 1 charstring run, and its outline written as Type 2.
mod type1_charstring;

use crate::cmap::CMap;
use crate::{FontError, FontResult};
use std::collections::BTreeMap;

/// Interface exposing font metadata needed for binary reconstruction.
pub trait FontInfo {
    /// PostScript base font name.
    fn base_font(&self) -> &str;
    /// Subtype of the font.
    fn subtype(&self) -> &str;
    /// Whether the font is CID-keyed.
    fn is_cid_keyed(&self) -> bool;
    /// Whether the font is a CJK font.
    fn is_cjk(&self) -> bool;
    /// CID ordering string.
    fn cid_ordering(&self) -> Option<&str>;
    /// Map of CID to GID.
    fn cid_to_gid_map(&self) -> Option<&BTreeMap<u32, u32>>;
    /// Unified mapping for CMap synthesis.
    fn unified_map(&self) -> &BTreeMap<String, u32>;
    /// Encoding CMap if present.
    fn encoding(&self) -> Option<&CMap>;
    /// Physical or PDF glyph width by GID.
    fn glyph_width_by_gid(&self, gid: u32) -> f32;
    /// Resolves GID for a CID or hint name.
    fn to_gid_hint(&self, cid: u32, hint_name: Option<&str>) -> u32;
    /// A Type 1 program's clear-text length, `/Length1` of its `/FontFile` (9.9).
    fn type1_cleartext_length(&self) -> Option<usize> {
        None
    }
}

/// A surgical patcher for SFNT binaries.
pub struct FontReconstructor;

pub(crate) struct DisassembledSfnt {
    pub(crate) magic: [u8; 4],
    pub(crate) tables: Vec<([u8; 4], Vec<u8>)>,
}

/// The result of a font reconstruction operation.
#[derive(Debug, Clone)]
pub struct ReconstructedFont {
    /// The patched SFNT binary data.
    pub data: Vec<u8>,
    /// Whether the font is CID-keyed.
    pub is_cid: bool,
    /// Discovered CID-to-GID mapping (Authoritative).
    pub cid_to_gid_map: Option<BTreeMap<u32, u32>>,
    /// Discovered Glyph Name to GID mapping.
    pub name_to_gid_map: Option<BTreeMap<String, u32>>,
    /// Discovered CFF SID to GID mapping.
    pub sid_to_gid_map: Option<BTreeMap<u32, u32>>,
    /// Discovered or synthesized glyph count.
    pub num_glyphs: Option<u32>,
}

struct Type1Data {
    charstrings: BTreeMap<String, Vec<u8>>,
    subrs: Vec<Vec<u8>>,
    len_iv: Option<usize>,
    /// `/FontMatrix` in thousandths of an em: the identity where it is the usual
    /// `[0.001 0 0 0.001 0 0]`.
    matrix: [f64; 6],
}

struct Type1Segments {
    pub ascii: Vec<u8>,
    pub binary: Vec<u8>,
    pub trailer: Vec<u8>,
}

/// Standard CFF SID for the last predefined standard string.
const CFF_LAST_STANDARD_SID: u32 = 390;

/// Font format identified from binary data signatures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontFormat {
    /// SFNT container (OpenType/TrueType).
    Sfnt,
    /// Naked CFF version 1.0.
    Cff1,
    /// Naked CFF version 2.0.
    Cff2,
    /// Adobe Type 1 Binary (PFB).
    Type1Pfb,
    /// Adobe Type 1 ASCII (PFA).
    Type1Pfa,
    /// Unrecognized format.
    Unknown,
}

impl FontFormat {
    /// Detects the font format from raw binary data, optionally using metadata hints.
    pub fn detect_with_resource(data: &[u8], resource: &impl FontInfo) -> Self {
        let format = Self::detect(data);

        // Hardening (RR-15): If metadata says CIDFontType0 (CFF) but we detected Type1Pfb,
        // it might be a misidentified CFF font or a CID-keyed Type 1 font.
        // We check if it's actually CFF but just has a weird start (coincidental 0x80 0x01).
        if format == FontFormat::Type1Pfb && resource.subtype() == "CIDFontType0" {
            // CFF should start with version 1.x or 2.x.
            // If data[0] is 1 or 2, it's likely CFF even if the first 2 bytes match PFB.
            if data.len() >= 4
                && let Some(&major @ (1 | 2)) = data.first()
            {
                return if major == 1 { FontFormat::Cff1 } else { FontFormat::Cff2 };
            }
        }

        format
    }

    /// Detects the font format from raw binary data.
    pub fn detect(data: &[u8]) -> Self {
        if data.len() < 2 {
            return FontFormat::Unknown;
        }

        // 1. SFNT Signatures (OTTO, 0x00 0x01 0x00 0x00, ttcf, true)
        if data.len() >= 4
            && (data.starts_with(b"OTTO")
                || data.starts_with(&[0, 1, 0, 0])
                || data.starts_with(b"ttcf")
                || data.starts_with(b"true"))
        {
            return FontFormat::Sfnt;
        }

        // 2. CFF Signatures
        // CFF1: major=1, minor=0 (Standard)
        if data.starts_with(&[1, 0]) {
            return FontFormat::Cff1;
        }
        // CFF2: major=2
        if data.first() == Some(&2) {
            return FontFormat::Cff2;
        }

        // 3. Type 1 Signatures
        // PFB: 0x80 0x01 (Segment start)
        if data.starts_with(&[0x80, 0x01]) {
            return FontFormat::Type1Pfb;
        }
        // PFA: %! (PostScript)
        if data.starts_with(b"%!") {
            return FontFormat::Type1Pfa;
        }

        FontFormat::Unknown
    }
}

impl FontReconstructor {
    /// Reconstructs a font by injecting PDF metrics into the provided SFNT data.
    ///
    /// This method performs surgical patching of font tables (hmtx, cmap) to align
    /// the physical font file with the metrics declared in the PDF document.
    pub fn reconstruct(resource: &impl FontInfo, raw_data: &[u8]) -> FontResult<ReconstructedFont> {
        let format = FontFormat::detect_with_resource(raw_data, resource);
        let sig = match raw_data.first_chunk::<4>() {
            Some([a, b, c, d]) => format!("{a:02x}{b:02x}{c:02x}{d:02x}"),
            None => "short".to_string(),
        };
        log::debug!(
            "[RECONSTRUCT] Starting reconstruction for {} (format: {:?}, size: {} bytes, sig: {})",
            resource.base_font(),
            format,
            raw_data.len(),
            sig
        );

        let normalized = Self::normalize_to_sfnt(format, raw_data, resource)?;
        Ok(Self::patch_sfnt_data(resource, raw_data, normalized))
    }

    fn get_native_metrics(tables: &[([u8; 4], Vec<u8>)]) -> (u16, Option<u16>) {
        let upem = tables
            .iter()
            .find(|(t, _)| t == b"head")
            .and_then(|(_, d)| crate::be::read_u16(d, 18))
            .unwrap_or(1000);
        let num_glyphs =
            tables.iter().find(|(t, _)| t == b"maxp").and_then(|(_, d)| crate::be::read_u16(d, 4));
        (upem, num_glyphs)
    }

    #[expect(
        clippy::too_many_lines,
        reason = "dispatcher: surgical patching of SFNT binary structures"
    )]
    fn patch_sfnt_data(
        resource: &impl FontInfo,
        raw_data: &[u8],
        normalized: ReconstructedFont,
    ) -> ReconstructedFont {
        let mut sfnt = normalized.data;
        let is_cid_font = normalized.is_cid;
        let discovered_map_bt = normalized.sid_to_gid_map.clone();
        let discovered_sid_map = normalized.sid_to_gid_map;
        let discovered_name_map = normalized.name_to_gid_map;

        if let Ok(mut sfnt_dis) = Self::disassemble_sfnt(&sfnt) {
            let (upem, native_num_glyphs) = Self::get_native_metrics(&sfnt_dis.tables);
            if let Some(n) = native_num_glyphs {
                log::debug!("[RECONSTRUCT] Discovered native num_glyphs: {n}");
            }
            Self::patch_hmtx_direct(&mut sfnt_dis.tables, resource, upem);

            let (cmap_data_opt, synthesized_cid_map) = Self::synthesize_bridged_cmap(
                resource,
                raw_data,
                discovered_map_bt.as_ref(),
                discovered_name_map.as_ref(),
                is_cid_font,
            );
            if let Some(cmap_data) = cmap_data_opt {
                if let Some((_, table)) = sfnt_dis.tables.iter_mut().find(|(t, _)| t == b"cmap") {
                    *table = cmap_data;
                } else {
                    sfnt_dis.tables.push((*b"cmap", cmap_data));
                }
                log::debug!("[RECONSTRUCT] Synthesized SFNT with {} tables", sfnt_dis.tables.len());
                if let Ok(new_data) = Self::assemble_sfnt(&sfnt_dis.magic, &sfnt_dis.tables) {
                    sfnt = new_data;
                }
            }

            let final_cid_map = if !synthesized_cid_map.is_empty() {
                Some(synthesized_cid_map)
            } else {
                normalized.cid_to_gid_map
            };
            return ReconstructedFont {
                data: sfnt,
                is_cid: is_cid_font,
                cid_to_gid_map: final_cid_map,
                name_to_gid_map: discovered_name_map,
                sid_to_gid_map: discovered_sid_map,
                num_glyphs: native_num_glyphs.map(u32::from),
            };
        }

        ReconstructedFont {
            data: sfnt,
            is_cid: is_cid_font,
            cid_to_gid_map: discovered_map_bt,
            name_to_gid_map: discovered_name_map,
            sid_to_gid_map: discovered_sid_map,
            num_glyphs: None,
        }
    }

    /// Attempts to rescue the CID-to-GID mapping by scanning internal SFNT cmap tables
    /// and bridging them via the PDF's ToUnicode map if available.
    /// Also attempts to rescue Glyph Name to GID mappings from the 'post' table.
    fn rescue_sid_map_from_sfnt(
        data: &[u8],
        resource: &impl FontInfo,
        name_to_gid: &mut BTreeMap<String, u32>,
    ) -> Option<BTreeMap<u32, u32>> {
        let mut map = BTreeMap::new();
        if let Ok(face) = ttf_parser::Face::parse(data, 0) {
            // 1. Build an internal Unicode -> GID map from the font's own cmap tables
            let mut internal_u2g = BTreeMap::new();

            // 1.1 Extract Glyph Names if available (Essential for subsetted fonts)
            for gid in 0..face.number_of_glyphs() {
                if let Some(name) = face.glyph_name(ttf_parser::GlyphId(gid)) {
                    name_to_gid.insert(name.to_string(), u32::from(gid));
                }
            }

            for table in face.tables().cmap.iter().flat_map(|t| t.subtables) {
                if table.is_unicode() {
                    table.codepoints(|cp| {
                        if let Some(gid) = table.glyph_index(cp) {
                            internal_u2g.insert(cp, u32::from(gid.0));
                        }
                    });
                } else {
                    table.codepoints(|cp| {
                        if let Some(gid) = table.glyph_index(cp) {
                            map.insert(cp, u32::from(gid.0));
                        }
                    });
                }
            }

            // 2. Bridge via unified_map (ToUnicode): maps logical Unicode back to character codes.
            // This allows us to find the correct GID for a character code even if the font's
            // internal cmap is strictly Unicode or has lying Identity entries.
            // Priority: PDF metrics (ToUnicode) ALWAYS override font internal cmaps.
            for (uni_str, &code) in resource.unified_map() {
                if let Some(c) = uni_str.chars().next()
                    && let Some(&gid) = internal_u2g.get(&(c as u32))
                {
                    map.insert(code, gid);
                }
            }
        }
        if map.is_empty() { None } else { Some(map) }
    }

    fn normalize_sfnt_format(
        data: &[u8],
        resource: &impl FontInfo,
    ) -> FontResult<ReconstructedFont> {
        let mut info = Self::inspect_cff(data).unwrap_or(CffInfo::empty());

        if info.sid_to_gid.is_none() {
            info.sid_to_gid = Self::rescue_sid_map_from_sfnt(
                data,
                resource,
                info.name_to_gid.get_or_insert_with(BTreeMap::new),
            );
        }

        let (synthesized_cmap, synthesized_cid_map) = Self::synthesize_bridged_cmap(
            resource,
            data,
            info.sid_to_gid.as_ref(),
            info.name_to_gid.as_ref(),
            info.is_cid,
        );

        let mut final_data = data.to_vec();

        if let Some(new_cmap_data) = synthesized_cmap
            && let Ok(mut sfnt_dis) = Self::disassemble_sfnt(data)
        {
            log::debug!("[RECONSTRUCT] Patching SFNT cmap table for {}", resource.base_font());
            if let Some((_, table)) = sfnt_dis.tables.iter_mut().find(|(t, _)| t == b"cmap") {
                *table = new_cmap_data;
            } else {
                sfnt_dis.tables.push((*b"cmap", new_cmap_data));
            }

            if let Ok(patched_data) = Self::assemble_sfnt(&sfnt_dis.magic, &sfnt_dis.tables) {
                final_data = patched_data;
            }
        }

        let cid_to_gid_map = if !synthesized_cid_map.is_empty() {
            Some(synthesized_cid_map)
        } else {
            Self::build_cid_to_gid_map(&info)
        };

        Ok(ReconstructedFont {
            data: final_data,
            is_cid: info.is_cid,
            cid_to_gid_map,
            name_to_gid_map: info.name_to_gid,
            sid_to_gid_map: info.sid_to_gid,
            num_glyphs: Some(info.num_glyphs as u32),
        })
    }

    fn normalize_to_sfnt(
        format: FontFormat,
        data: &[u8],
        resource: &impl FontInfo,
    ) -> FontResult<ReconstructedFont> {
        match format {
            FontFormat::Sfnt => Self::normalize_sfnt_format(data, resource),
            FontFormat::Cff1 | FontFormat::Cff2 => {
                let tag = if format == FontFormat::Cff1 { *b"CFF " } else { *b"CFF2" };
                Self::wrap_naked_outline(tag, data, resource)
            }
            FontFormat::Type1Pfb | FontFormat::Type1Pfa => {
                Self::transcode_type1_to_cff(data, resource)
            }
            FontFormat::Unknown => {
                // Deliberately silent, because the document-level fact is already
                // recorded and recorded better: `fepdf-model/src/font/mod.rs` raises a
                // 9.9 `Violation` — "embeds a program in no recognised format … skipped
                // it and fell back to a system font" — gated on the font actually
                // embedding something.
                //
                // Measured against the whole external corpus: this warned on exactly the
                // three `isartor-6-3-2-t01-fail-*` files and no others, which are exactly
                // the files carrying that `Violation`. It fired twice where the decision
                // fires once, so it was the same finding, duplicated and less precise.
                Ok(ReconstructedFont {
                    data: data.to_vec(),
                    is_cid: false,
                    cid_to_gid_map: None,
                    name_to_gid_map: None,
                    sid_to_gid_map: None,
                    num_glyphs: None,
                })
            }
        }
    }
}

/// What an inspection pass learned about a CFF font program.
pub struct CffInfo {
    /// Number of glyphs in the CharStrings index.
    pub num_glyphs: usize,
    /// Maps string identifiers to glyph indices, for non-CID fonts.
    pub sid_to_gid: Option<BTreeMap<u32, u32>>,
    /// Maps glyph names to glyph indices, for non-CID fonts.
    pub name_to_gid: Option<BTreeMap<String, u32>>,
    /// Whether the font is CID-keyed.
    pub is_cid: bool,
    /// The font's string index, used to resolve custom names.
    pub string_index: Vec<String>,
}

impl CffInfo {
    /// An inspection result describing no usable font.
    pub fn empty() -> Self {
        Self {
            num_glyphs: 1,
            sid_to_gid: None,
            name_to_gid: None,
            is_cid: false,
            string_index: Vec::new(),
        }
    }
}

impl FontReconstructor {
    fn parse_predefined_charset(o: usize, ng: u32) -> BTreeMap<u32, u32> {
        let mut sid_map = BTreeMap::new();
        if o == 0 {
            for gid in 1..std::cmp::min(ng, 229) {
                sid_map.insert(gid, gid);
            }
        } else if o == 1 {
            for gid in 1..std::cmp::min(ng, 166) {
                sid_map.insert(gid, gid);
            }
        } else if o == 2 {
            for gid in 1..std::cmp::min(ng, 87) {
                sid_map.insert(gid, gid);
            }
        }
        sid_map
    }

    fn parse_charset_map(cff_data: &[u8], o: usize, ng: u32) -> BTreeMap<u32, u32> {
        if o < cff_data.len() && o > 2 {
            Self::parse_cff_charset(cff_data, o, ng as u16).unwrap_or_default()
        } else {
            Self::parse_predefined_charset(o, ng)
        }
    }

    /// Reads a CFF program's indices without fully decoding its charstrings.
    pub fn inspect_cff(data: &[u8]) -> FontResult<CffInfo> {
        let cff_data = Self::extract_cff_stream(data)?;
        if cff_data.len() < 10 {
            return Ok(CffInfo::empty());
        }

        // The header's size byte; ten bytes are there, by the test above.
        let mut pos = cff_data.get(2).map_or(0, |&size| usize::from(size));
        pos = skip_index(cff_data, pos);
        let top_dict_pos = pos;
        let tc = crate::be::read_u16(cff_data, pos).unwrap_or(0);
        pos = skip_index(cff_data, pos);
        let string_idx_pos = pos;
        let string_index = Self::parse_string_index(cff_data, string_idx_pos);

        let gsubr_pos = skip_index(cff_data, string_idx_pos);
        let gsubr_count = crate::be::read_u16(cff_data, gsubr_pos).unwrap_or(0);
        log::debug!("[RECONSTRUCT] Global Subrs INDEX at {gsubr_pos}, count: {gsubr_count}");

        let (cso, cso2, is_cid) = Self::parse_cff_top_dict(cff_data, top_dict_pos, tc);
        let ng = Self::determine_glyph_count(cff_data, cso);
        if let Some(o) = cso {
            log::debug!("[RECONSTRUCT] CharStrings INDEX at {o}, count: {ng}");
        }
        log::debug!("[RECONSTRUCT] CFF glyphs: {ng}, Top DICT: {tc}, is_cid: {is_cid}");

        let mut sid_map = BTreeMap::new();
        if let Some(o) = cso2 {
            log::debug!(
                "[RECONSTRUCT] Charset: {}, format: {}",
                o,
                cff_data.get(o).unwrap_or(&255)
            );
            sid_map = Self::parse_charset_map(cff_data, o, ng.into());
        } else {
            Self::apply_default_charset(&mut sid_map, is_cid, ng);
        }

        let name_to_gid = if !sid_map.is_empty() {
            Some(Self::derive_name_map(cff_data, &sid_map, string_idx_pos))
        } else {
            None
        };
        Ok(CffInfo {
            num_glyphs: ng as usize,
            sid_to_gid: Some(sid_map),
            name_to_gid,
            is_cid,
            string_index,
        })
    }

    fn build_cid_to_gid_map(info: &CffInfo) -> Option<BTreeMap<u32, u32>> {
        if info.is_cid { info.sid_to_gid.clone() } else { None }
    }

    fn extract_cff_stream(data: &[u8]) -> FontResult<&[u8]> {
        // **A collection is an SFNT too**, and this did not say so: `detect` at the top of
        // this file lists `ttcf` beside `OTTO` and the version tag, and this second test
        // of the same thing left it out. So every CFF-based face installed on macOS —
        // which is all of the Japanese ones — fell through to being read as a bare CFF,
        // and answered with the count a failed parse leaves behind.
        let base = sfnt_base(data);
        let is_sfnt = data
            .get(base..)
            .is_some_and(|font| font.starts_with(b"OTTO") || font.starts_with(&[0, 1, 0, 0]));
        // The directory's range is its word, so one past the end is an error, not a slice.
        let table = |(o, e): (usize, usize)| {
            data.get(o..e).ok_or_else(|| {
                FontError::Other("CFF table runs past the end of the program".into())
            })
        };
        if is_sfnt {
            if let Some((o, e)) = find_table_range(data, b"CFF ") {
                log::debug!("[RECONSTRUCT] Found CFF table at {}-{} (size: {})", o, e, e - o);
                table((o, e))
            } else if let Some((o, e)) = find_table_range(data, b"CFF2") {
                log::debug!("[RECONSTRUCT] Found CFF2 table at {}-{} (size: {})", o, e, e - o);
                table((o, e))
            } else {
                // Deliberately silent. This warned, and it fired **918 times across six
                // of the nine conforming samples** — 342 on `intel_sdm.pdf` alone —
                // because an SFNT container with no `CFF ` table is an ordinary
                // *TrueType* font with `glyf` outlines. Every caller of `inspect_cff`
                // reaches it through `.unwrap_or(CffInfo::empty())`, which is to say it
                // is asked speculatively and this `Err` is the expected answer.
                //
                // Converting it to a `Decision` would have put 918 false departures on
                // clean files and made `is_conforming` false for all six — ADR-0008
                // exactly. The error still carries the reason to whoever wants it.
                Err(FontError::Other("CFF table not found in SFNT container".into()))
            }
        } else {
            Ok(data)
        }
    }

    fn parse_string_index(data: &[u8], pos: usize) -> Vec<String> {
        let mut string_index = Vec::new();
        let str_count = crate::be::read_u16(data, pos).map_or(0, usize::from);
        for i in 0..str_count {
            if let Some(item) = get_index_item(data, pos, i) {
                string_index.push(String::from_utf8_lossy(&item).to_string());
            }
        }
        string_index
    }

    fn determine_glyph_count(data: &[u8], char_strings_offset: Option<usize>) -> u16 {
        if let Some(o) = char_strings_offset {
            // The offset comes out of the font. One near `usize::MAX` overflowed the
            // addition that bounds it (ROADMAP Z-1).
            match data.get(o..o.saturating_add(2)) {
                Some(&[hi, lo]) => u16::from_be_bytes([hi, lo]),
                _ => 1024,
            }
        } else {
            1024
        }
    }

    fn apply_default_charset(map: &mut BTreeMap<u32, u32>, is_cid: bool, num_glyphs: u16) {
        if is_cid {
            for gid in 0..num_glyphs {
                map.insert(u32::from(gid), u32::from(gid));
            }
        } else {
            // ISOAdobe fallback for simple fonts
            for gid in 1..std::cmp::min(num_glyphs, 229) {
                map.insert(u32::from(gid), u32::from(gid));
            }
        }
    }

    #[expect(
        clippy::collapsible_if,
        reason = "the nested conditions keep the charset's two cases apart"
    )]
    fn derive_name_map(
        data: &[u8],
        sid_map: &BTreeMap<u32, u32>,
        string_idx_pos: usize,
    ) -> BTreeMap<String, u32> {
        let mut nm = BTreeMap::new();
        log::debug!(
            "[RECONSTRUCT] Deriving name map for {} SIDs, String INDEX at {}",
            sid_map.len(),
            string_idx_pos
        );
        use crate::cff_standard::CFF_STANDARD_STRINGS;

        for (&sid, &gid) in sid_map {
            let name = match CFF_STANDARD_STRINGS.get(sid as usize) {
                Some(standard) if sid <= CFF_LAST_STANDARD_SID => (*standard).to_string(),
                _ => sid
                    .checked_sub(CFF_LAST_STANDARD_SID + 1)
                    .and_then(|custom| get_index_item(data, string_idx_pos, custom as usize))
                    .map_or_else(
                        || format!("c{sid:03}"),
                        |item| String::from_utf8_lossy(&item).to_string(),
                    ),
            };
            nm.insert(name.clone(), gid);
            log::debug!("[RECONSTRUCT] Derived name: {name} -> GID {gid}");

            // Add Unicode alias for standard SIDs (e.g. "!" for "exclam")
            if sid <= CFF_LAST_STANDARD_SID {
                if let Some(c) = Self::standard_sid_to_unicode(sid) {
                    nm.insert(c.to_string(), gid);
                    log::debug!("[RECONSTRUCT] Added Unicode alias: {c} -> GID {gid}");
                }
            }
        }
        nm
    }

    fn standard_sid_to_unicode(sid: u32) -> Option<char> {
        // Subset of Adobe Glyph List for standard CFF SIDs
        match sid {
            1 => Some(' '),
            2 => Some('!'),
            3 => Some('"'),
            4 => Some('#'),
            5 => Some('$'),
            6 => Some('%'),
            7 => Some('&'),
            8 => Some('\''),
            9 => Some('('),
            10 => Some(')'),
            11 => Some('*'),
            12 => Some('+'),
            13 => Some(','),
            14 => Some('-'),
            15 => Some('.'),
            16 => Some('/'),
            17..=26 => u8::try_from(sid - 17).ok().map(|d| char::from(b'0' + d)), // 0-9
            27 => Some(':'),
            28 => Some(';'),
            29 => Some('<'),
            30 => Some('='),
            31 => Some('>'),
            32 => Some('?'),
            33 => Some('@'),
            34..=59 => u8::try_from(sid - 34).ok().map(|d| char::from(b'A' + d)), // A-Z
            60 => Some('['),
            61 => Some('\\'),
            62 => Some(']'),
            63 => Some('^'),
            64 => Some('_'),
            65 => Some('`'),
            66..=91 => u8::try_from(sid - 66).ok().map(|d| char::from(b'a' + d)), // a-z
            92 => Some('{'),
            93 => Some('|'),
            94 => Some('}'),
            95 => Some('~'),
            _ => None,
        }
    }

    fn unicode_to_agl_name(c: char) -> &'static str {
        match c {
            '!' => "exclam",
            '"' => "quotedbl",
            '#' => "numbersign",
            '$' => "dollar",
            '%' => "percent",
            '&' => "ampersand",
            '\'' => "quoteright",
            '(' => "parenleft",
            ')' => "parenright",
            '*' => "asterisk",
            '+' => "plus",
            ',' => "comma",
            '-' => "hyphen",
            '.' => "period",
            '/' => "slash",
            ':' => "colon",
            ';' => "semicolon",
            '<' => "less",
            '=' => "equal",
            '>' => "greater",
            '?' => "question",
            '@' => "at",
            '[' => "bracketleft",
            '\\' => "backslash",
            ']' => "bracketright",
            '^' => "asciicircum",
            '_' => "underscore",
            '`' => "grave",
            '{' => "braceleft",
            '|' => "bar",
            '}' => "braceright",
            '~' => "asciitilde",
            _ => ".notdef",
        }
    }

    fn parse_fdarray_subrs(data: &[u8], offset: usize) {
        log::debug!("[RECONSTRUCT] FDArray: offset {offset}");
        if offset > 0 && offset < data.len() {
            let (_, count, _) = Self::parse_index_header(data, offset).unwrap_or((0, 0, 0));
            for i in 0..count {
                if let Some(fd) = get_index_item(data, offset, i.into()) {
                    let mut fdp = 0;
                    let mut fdops = Vec::new();
                    while let Some(&b0) = fd.get(fdp) {
                        if b0 <= 21 {
                            let mut op = u16::from(b0);
                            fdp += 1;
                            if op == 12
                                && let Some(&b1) = fd.get(fdp)
                            {
                                op = (op << 8) | u16::from(b1);
                                fdp += 1;
                            }
                            if op == 18
                                && let [.., size, off] = fdops[..]
                                && let Some(priv_data) = data
                                    .get(off as usize..(off as usize).saturating_add(size as usize))
                            {
                                let mut pp = 0;
                                let mut pops = Vec::new();
                                while let Some(&pb0) = priv_data.get(pp) {
                                    if pb0 <= 21 {
                                        pp += 1;
                                        pops.clear();
                                    } else {
                                        let rest = priv_data.get(pp..).unwrap_or_default();
                                        let (v, l) = parse_dict_number(rest);
                                        pops.push(v);
                                        pp += l;
                                    }
                                }
                            }
                            fdops.clear();
                        } else {
                            let (v, l) = parse_dict_number(fd.get(fdp..).unwrap_or_default());
                            fdops.push(v);
                            fdp += l;
                        }
                    }
                }
            }
        }
    }

    fn parse_cff_top_dict(
        data: &[u8],
        start: usize,
        count: u16,
    ) -> (Option<usize>, Option<usize>, bool) {
        let mut cso = None;
        let mut cso2 = None;
        let mut is_cid = false;
        if count > 0
            && let Some(dd) = get_index_item(data, start, 0)
        {
            let mut dpos = 0;
            let mut ops = Vec::new();
            while let Some(&b0) = dd.get(dpos) {
                if b0 <= 21 {
                    let mut op = u16::from(b0);
                    dpos += 1;
                    if op == 12
                        && let Some(&b1) = dd.get(dpos)
                    {
                        op = (op << 8) | u16::from(b1);
                        dpos += 1;
                    }
                    match op {
                        17 => cso = ops.last().copied().and_then(|v| usize::try_from(v).ok()),
                        18 => {
                            if let [.., size, offset] = ops[..] {
                                log::debug!(
                                    "[RECONSTRUCT] Private DICT: offset {offset}, size {size}"
                                );
                            }
                        }
                        0x0C24 => {
                            let offset = ops.last().copied().unwrap_or(0) as usize;
                            Self::parse_fdarray_subrs(data, offset);
                        }
                        15 => cso2 = ops.last().copied().and_then(|v| usize::try_from(v).ok()),
                        0x0C1E | 0x0C1F | 0x0C22 | 0x0C23 | 0x0C16 => is_cid = true,
                        _ => {}
                    }
                    ops.clear();
                } else {
                    let (v, l) = parse_dict_number(dd.get(dpos..).unwrap_or_default());
                    ops.push(v);
                    dpos += l;
                }
            }
        }
        (cso, cso2, is_cid)
    }

    fn parse_cff_charset(data: &[u8], off: usize, num_glyphs: u16) -> Option<BTreeMap<u32, u32>> {
        let mut map = BTreeMap::new();
        let format = *data.get(off)?;
        let mut cpos = off + 1;
        if format == 0 {
            for gid in 1..num_glyphs {
                let Some(cid) = crate::be::read_u16(data, cpos) else { break };
                map.insert(u32::from(cid), u32::from(gid));
                cpos += 2;
            }
        } else if format == 1 || format == 2 {
            let mut gid = 1;
            while gid < num_glyphs {
                let sz = if format == 1 { 3 } else { 4 };
                let (Some(fc), Some(nl)) = (
                    crate::be::read_u16(data, cpos),
                    if format == 1 {
                        data.get(cpos + 2).map(|&n| u16::from(n))
                    } else {
                        crate::be::read_u16(data, cpos + 2)
                    },
                ) else {
                    break;
                };
                cpos += sz;
                for i in 0..=nl {
                    if (u32::from(fc) + u32::from(i)) < 65536 {
                        let cid = u32::from(fc) + u32::from(i);
                        map.insert(cid, u32::from(gid));
                    }
                    gid += 1;
                    if gid >= num_glyphs {
                        break;
                    }
                }
            }
        }
        Some(map)
    }

    fn parse_index_header(data: &[u8], pos: usize) -> Option<(usize, u16, usize)> {
        let count = crate::be::read_u16(data, pos)?;
        if count == 0 {
            return Some((pos + 2, 0, 0));
        }
        let off_size = usize::from(*data.get(pos + 2)?);
        Some((pos + 3, count, off_size))
    }
}

pub(crate) fn skip_index(data: &[u8], pos: usize) -> usize {
    let Some(count) = crate::be::read_u16(data, pos).map(usize::from) else { return pos };
    if count == 0 {
        return pos + 2;
    }
    // The offset size is the third byte, and an INDEX cut off after its count has none:
    // read unchecked, that indexed one past the end (ROADMAP Z-1).
    let Some(&os) = data.get(pos + 2) else { return pos };
    // OffSize is 1 to 4 (Technical Note 5176, Table 2). A larger one read an eight-byte
    // offset whose sum with the position overflowed (ROADMAP Z-1).
    if !(1..=4).contains(&os) {
        return pos;
    }
    let os = os as usize;
    let is = 2 + 1 + (count + 1) * os;
    if pos + is > data.len() {
        return pos;
    }
    let lo = pos + 3 + count * os;
    let Some(last) = data.get(lo..lo + os) else { return pos };
    let off = last.iter().fold(0, |off, &b| (off << 8) | usize::from(b));
    (pos + is + off).checked_sub(1).filter(|&end| end <= data.len()).unwrap_or(pos)
}

/// One item of a CFF INDEX, by position.
///
/// Every offset here comes out of the file, and every read was unchecked. A font whose
/// INDEX names an item running past the end walked straight off the buffer:
/// `isartor-6-3-2-t01-fail-b.pdf` panicked with "the len is 37458 but the index is
/// 37458" — one byte past — where an error was the correct answer. The nine files in
/// `samples/` contain no such font and never produced it; 205 files this project did not
/// choose produced it on the first run.
///
/// The function already returned `Option` and every caller already handles `None`, so
/// bounds-checking each read is the whole fix. Arithmetic is checked too, because a
/// wrapped offset panics in a debug build before `get` ever sees it — and `cli_smoke.sh`
/// runs a debug build for exactly that class of reason.
pub(crate) fn get_index_item(data: &[u8], ip: usize, i: usize) -> Option<Vec<u8>> {
    let count = u16::from_be_bytes([*data.get(ip)?, *data.get(ip + 1)?]) as usize;
    if i >= count {
        return None;
    }
    let offset_size = *data.get(ip + 2)? as usize;
    let start_pos = ip.checked_add(3)?.checked_add(i.checked_mul(offset_size)?)?;
    let end_pos = start_pos.checked_add(offset_size)?;

    let mut s = 0usize;
    let mut e = 0usize;
    for j in 0..offset_size {
        s = (s << 8) | *data.get(start_pos + j)? as usize;
        e = (e << 8) | *data.get(end_pos + j)? as usize;
    }

    let base = ip.checked_add(3)?.checked_add(count.checked_add(1)?.checked_mul(offset_size)?)?;
    let ds = base.checked_add(s)?.checked_sub(1)?;
    let de = base.checked_add(e)?.checked_sub(1)?;
    // `ds <= de` was not checked either. A backwards pair panics on a slice even when both
    // ends are inside the buffer; `get` answers it, and one past the end, with `None`.
    data.get(ds..de).map(<[u8]>::to_vec)
}

/// One DICT operand (Technical Note 5176, Table 3), and how many bytes it took. An operand
/// cut off by the end of the DICT reads as 0 and takes the rest: its bytes were read
/// unchecked, and a DICT ending inside one indexed past it (ROADMAP Z-1).
fn parse_dict_number(d: &[u8]) -> (i32, usize) {
    let Some(&b0) = d.first() else { return (0, 0) };
    let truncated = (0, d.len());
    if b0 == 30 {
        let mut len = 1;
        while let Some(&b) = d.get(len) {
            len += 1;
            if (b & 0x0F) == 0x0F || (b >> 4) == 0x0F {
                break;
            }
        }
        (0, len)
    } else if b0 == 28 {
        d.get(1..)
            .and_then(<[u8]>::first_chunk::<2>)
            .map_or(truncated, |&v| (i32::from(i16::from_be_bytes(v)), 3))
    } else if b0 == 29 {
        d.get(1..)
            .and_then(<[u8]>::first_chunk::<4>)
            .map_or(truncated, |&v| (i32::from_be_bytes(v), 5))
    } else if (32..=246).contains(&b0) {
        (i32::from(b0) - 139, 1)
    } else if (247..=250).contains(&b0) {
        d.get(1).map_or(truncated, |&w| ((i32::from(b0) - 247) * 256 + i32::from(w) + 108, 2))
    } else if (251..=254).contains(&b0) {
        d.get(1).map_or(truncated, |&w| (-(i32::from(b0) - 251) * 256 - i32::from(w) - 108, 2))
    } else {
        (0, 1)
    }
}

/// Where the first font's table directory starts.
///
/// **A collection puts its fonts behind a header**, and every face installed on a macOS
/// system is one: all four of the platform faces this engine finds there are `ttcf`,
/// measured 2026-09-19. Reading a table directory at offset 0 of one of those reads the
/// collection header as if it were a font, so `OS/2` is not found, `glyf` is not found,
/// and the face reads as carrying neither — which is indistinguishable from a face that
/// states no permission and has no outlines.
///
/// Font 0 is the one taken here, which is a choice a collection does not make for us.
/// Where a face is chosen to embed, [`crate::metrics::regular_face`] chooses it and
/// [`crate::subset::standalone_face`] takes it out, so that what reaches this is a font of
/// its own.
pub(crate) fn sfnt_base(s: &[u8]) -> usize {
    sfnt_base_at(s, 0)
}

/// Where the table directory of face `index` starts.
///
/// **A collection is several faces and the first is not a choice.** Hiragino ships
/// `ProN W3`, `Pro W3`, `ProN W6` and `Pro W6` in one file, and Helvetica six weights, so
/// which one is wanted is decided by what each states ([`crate::metrics::regular_face`]),
/// not by its position.
pub(crate) fn sfnt_base_at(s: &[u8], index: u32) -> usize {
    if s.len() < 16 || !s.starts_with(b"ttcf") {
        return 0;
    }
    let at = 12 + (index as usize) * 4;
    let Some(base) = crate::be::read_u32(s, at).map(|base| base as usize) else { return 0 };
    if base + 12 <= s.len() { base } else { 0 }
}

/// How many faces `s` holds: one, unless it is a collection.
#[must_use]
pub fn face_count(s: &[u8]) -> u32 {
    if !s.starts_with(b"ttcf") {
        return 1;
    }
    crate::be::read_u32(s, 8).unwrap_or(1)
}

/// Where the table tagged `t` lies in the sfnt program `s` — its first face, in a
/// collection — as the start and end byte offsets its directory states.
///
/// **The range is the directory's word**, not checked against the program's length, so a
/// caller slices it with `get` rather than indexing.
pub fn find_table_range(s: &[u8], t: &[u8; 4]) -> Option<(usize, usize)> {
    find_table_range_at(s, t, sfnt_base(s))
}

/// The same, in the face whose directory starts at `base`.
pub(crate) fn find_table_range_at(s: &[u8], t: &[u8; 4], base: usize) -> Option<(usize, usize)> {
    if s.len() < 12 {
        return None;
    }
    let nt = crate::be::read_u16(s, base + 4)?;
    for i in 0..usize::from(nt) {
        let e = base + 12 + i * 16;
        let Some(&[t0, t1, t2, t3, _, _, _, _, o0, o1, o2, o3, l0, l1, l2, l3]) =
            s.get(e..).and_then(<[u8]>::first_chunk::<16>)
        else {
            break;
        };
        if &[t0, t1, t2, t3] == t {
            let o = u32::from_be_bytes([o0, o1, o2, o3]) as usize;
            let l = u32::from_be_bytes([l0, l1, l2, l3]) as usize;
            return Some((o, o + l));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_font_format_detection() {
        // SFNT
        assert_eq!(FontFormat::detect(b"OTTO"), FontFormat::Sfnt);
        assert_eq!(FontFormat::detect(&[0, 1, 0, 0]), FontFormat::Sfnt);
        assert_eq!(FontFormat::detect(b"ttcf"), FontFormat::Sfnt);
        assert_eq!(FontFormat::detect(b"true"), FontFormat::Sfnt);

        // CFF
        assert_eq!(FontFormat::detect(&[1, 0, 4, 1]), FontFormat::Cff1);
        assert_eq!(FontFormat::detect(&[2, 0, 5]), FontFormat::Cff2);

        // Type 1
        assert_eq!(FontFormat::detect(&[0x80, 0x01, 0x01]), FontFormat::Type1Pfb);
        assert_eq!(FontFormat::detect(b"%!PS-AdobeFont"), FontFormat::Type1Pfa);
        assert_eq!(FontFormat::detect(b"%!FontType1"), FontFormat::Type1Pfa);

        // Unknown
        assert_eq!(FontFormat::detect(b"abc"), FontFormat::Unknown);
        assert_eq!(FontFormat::detect(&[0x12, 0x34]), FontFormat::Unknown);
    }

    pub(super) struct TestFontInfo;
    #[expect(
        clippy::unnecessary_literal_bound,
        reason = "the trait returns a borrowed str; this test stand-in happens to hold literals"
    )]
    impl FontInfo for TestFontInfo {
        fn base_font(&self) -> &str {
            "Test"
        }
        fn subtype(&self) -> &str {
            "TrueType"
        }
        fn is_cid_keyed(&self) -> bool {
            false
        }
        fn is_cjk(&self) -> bool {
            false
        }
        fn cid_ordering(&self) -> Option<&str> {
            None
        }
        fn cid_to_gid_map(&self) -> Option<&BTreeMap<u32, u32>> {
            None
        }
        fn unified_map(&self) -> &BTreeMap<String, u32> {
            static EMPTY: std::sync::OnceLock<BTreeMap<String, u32>> = std::sync::OnceLock::new();
            EMPTY.get_or_init(BTreeMap::new)
        }
        fn encoding(&self) -> Option<&CMap> {
            None
        }
        fn glyph_width_by_gid(&self, _gid: u32) -> f32 {
            1000.0
        }
        fn to_gid_hint(&self, cid: u32, _hint_name: Option<&str>) -> u32 {
            cid
        }
    }

    /// A collection header cut short of its first font's offset is refused, not read past.
    #[test]
    fn a_collection_header_cut_short_is_refused() {
        let mut header = b"ttcf".to_vec();
        header.extend([0, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0]);
        assert_eq!(header.len(), 15);
        assert!(FontReconstructor::disassemble_sfnt(&header).is_err());
    }

    #[test]
    fn test_cff2_wrapping() {
        let dummy_cff2 = vec![2, 0, 5, 1, 2, 3, 4, 5];
        let resource = TestFontInfo;

        let res = FontReconstructor::wrap_naked_outline(*b"CFF2", &dummy_cff2, &resource).unwrap();
        assert_eq!(FontFormat::detect(&res.data), FontFormat::Sfnt);

        let dis = FontReconstructor::disassemble_sfnt(&res.data).unwrap();
        assert!(dis.tables.iter().any(|(t, _)| t == b"CFF2"));
    }

    #[test]
    fn test_ttcf_disassembly() {
        let mut ttcf = vec![0; 64];
        ttcf[0..4].copy_from_slice(b"ttcf");
        ttcf[8..12].copy_from_slice(&1u32.to_be_bytes()); // numFonts
        ttcf[12..16].copy_from_slice(&32u32.to_be_bytes()); // offset to first font at 32

        // First font header at offset 32
        ttcf[32..36].copy_from_slice(b"OTTO");
        ttcf[36..38].copy_from_slice(&1u16.to_be_bytes()); // numTables = 1

        // Table entry at offset 32 + 12 = 44
        ttcf[44..48].copy_from_slice(b"TEST");
        ttcf[52..56].copy_from_slice(&60u32.to_be_bytes()); // offset to data at 60
        ttcf[56..60].copy_from_slice(&4u32.to_be_bytes()); // length

        // Table data at offset 60
        ttcf[60..64].copy_from_slice(b"DATA");

        let dis = FontReconstructor::disassemble_sfnt(&ttcf).expect("Failed to disassemble TTCF");
        assert_eq!(dis.magic, *b"OTTO");
        assert_eq!(dis.tables.len(), 1);
        assert_eq!(dis.tables[0].0, *b"TEST");
        assert_eq!(dis.tables[0].1, b"DATA");
    }

    // `test_reconstructed_font_parsing` stood here, `#[ignore]`d, reading
    // `exports/font-0003.otf` — a path no fixture produces, in a directory
    // `DIRECTORY_LAYOUT.md` does not register. It had therefore never run, in either
    // sense: the attribute stopped it, and the file was not there if the attribute had
    // not. A test that has never executed is not evidence of anything, and this one read
    // as coverage of font reconstruction. `TESTING.md` records the same removal being
    // made once before for the same reason.
    //
    // What it was reaching for is worth building: parse a reconstructed font with an
    // independent implementation and pull an outline out of GID 1. That needs a fixture
    // this crate generates, not a file left behind by a debug command. Its `NoopBuilder`
    // went with it — clippy under `-D warnings` named it the moment its only constructor
    // was gone, which is more than the ignored test had managed in its whole existence.
}

#[cfg(test)]
mod index_bounds_tests {
    use super::{FontReconstructor, get_index_item, skip_index};

    /// A CharStrings offset from past the end of the font is no count: 1,024 is assumed,
    /// as when there is no offset at all.
    #[test]
    fn a_charstrings_offset_past_the_end_counts_no_glyphs() {
        assert_eq!(FontReconstructor::determine_glyph_count(&[0, 5], Some(usize::MAX)), 1024);
        assert_eq!(FontReconstructor::determine_glyph_count(&[0, 5], Some(0)), 5);
    }

    /// A DICT operand cut off by the end of the DICT reads as 0 and takes the rest.
    #[test]
    fn a_dict_operand_cut_off_takes_the_rest() {
        assert_eq!(super::parse_dict_number(&[28, 1]), (0, 2));
        assert_eq!(super::parse_dict_number(&[29, 0, 0]), (0, 3));
        assert_eq!(super::parse_dict_number(&[247]), (0, 1));
        assert_eq!(super::parse_dict_number(&[28, 0x01, 0x00]), (256, 3));
    }

    /// An INDEX cut off after its count has no offset size to read, and is not skipped.
    #[test]
    fn an_index_cut_off_after_its_count_is_not_skipped() {
        assert_eq!(skip_index(&[0x00, 0x01], 0), 0);
        assert_eq!(skip_index(&[0x00, 0x00], 0), 2, "an empty INDEX is its count alone");
        // An offset size of eight, past the four Technical Note 5176 allows, and offsets
        // of all ones: the end they name overflowed.
        let mut huge = vec![0x00, 0x01, 0x08];
        huge.extend([0xFF; 16]);
        assert_eq!(skip_index(&huge, 0), 0);
        // One item of two bytes, offsets one byte each: the INDEX is five bytes and two.
        assert_eq!(skip_index(&[0x00, 0x01, 0x01, 0x01, 0x03, b'h', b'i'], 0), 7);
    }

    /// A CFF INDEX whose offsets run past the end of the buffer must return `None`.
    ///
    /// `isartor-6-3-2-t01-fail-b.pdf` panicked here — "the len is 37458 but the index is
    /// 37458", one byte past — because every read in this function indexed the slice
    /// directly. None of the nine files in `samples/` contains such a font, which is why
    /// it took a corpus this project did not choose to find it.
    #[test]
    fn an_index_pointing_past_the_end_is_declined_rather_than_panicking() {
        // count = 1, offset size = 1, offsets [1, 200] — the item ends far outside.
        let data = [0x00, 0x01, 0x01, 0x01, 0xC8];
        assert_eq!(get_index_item(&data, 0, 0), None);

        // Truncated before the offsets can even be read.
        assert_eq!(get_index_item(&[0x00, 0x01], 0, 0), None);
        assert_eq!(get_index_item(&[0x00, 0x01, 0x01], 0, 0), None);

        // An `ip` past the end of the buffer entirely.
        assert_eq!(get_index_item(&data, 900, 0), None);

        // Backwards offsets: both ends inside the buffer, and the slice would still
        // panic. The old guard checked only the far end.
        let backwards = [0x00, 0x01, 0x01, 0x05, 0x02, 0, 0, 0, 0, 0];
        assert_eq!(get_index_item(&backwards, 0, 0), None);

        // And an item that is genuinely present still comes back.
        let good = [0x00, 0x01, 0x01, 0x01, 0x03, b'h', b'i'];
        assert_eq!(get_index_item(&good, 0, 0), Some(vec![b'h', b'i']));
    }
}

#[cfg(test)]
mod charstring_number_tests {
    use super::FontReconstructor;

    /// Decodes one operand the way a conforming reader does, and says which form it was.
    ///
    /// The arms are `read-fonts` 0.37.0 `postscript::dict::parse_int` and
    /// `postscript::charstring`, which is the reader this workspace renders with: 28 is a
    /// 16-bit integer in both a DICT and a charstring, 29 a 32-bit integer in a DICT
    /// only, and 255 a 16.16 fixed-point value in a charstring and a real number in a
    /// DICT. Neither reads 255 as an integer.
    fn decode(bytes: &[u8]) -> (&'static str, f64) {
        match bytes[0] {
            32..=246 => ("small", f64::from(i32::from(bytes[0]) - 139)),
            247..=250 => {
                ("small", f64::from((i32::from(bytes[0]) - 247) * 256 + i32::from(bytes[1]) + 108))
            }
            251..=254 => {
                ("small", f64::from(-(i32::from(bytes[0]) - 251) * 256 - i32::from(bytes[1]) - 108))
            }
            28 => ("int16", f64::from(i16::from_be_bytes([bytes[1], bytes[2]]))),
            29 => {
                ("int32", f64::from(i32::from_be_bytes([bytes[1], bytes[2], bytes[3], bytes[4]])))
            }
            255 => (
                "fixed16.16",
                f64::from(i32::from_be_bytes([bytes[1], bytes[2], bytes[3], bytes[4]])) / 65536.0,
            ),
            other => panic!("no operand form begins {other}"),
        }
    }

    /// A Type 2 operand past ±1131 was written in Type 1's form and read at 1/65536.
    ///
    /// `push_t2_number` emitted 255 followed by a big-endian `i32`. In a Type 2
    /// charstring 255 introduces a 16.16 fixed-point value, so a 2,000-unit coordinate
    /// came back as 0.03. The 28 form — the only integer a Type 2 charstring has — was
    /// never emitted for any value.
    #[test]
    fn a_type_2_operand_is_never_written_in_type_1s_form() {
        for val in [1132, -1132, 2000, -2000, 16384, -16384, 32767, -32768] {
            let mut out = Vec::new();
            FontReconstructor::push_t2_number(&mut out, val);
            let (form, got) = decode(&out);
            assert_eq!(form, "int16", "{val} took the {form} form");
            assert_eq!(got, f64::from(val), "{val} reads back as {got}");
        }
    }

    /// The shared forms are still the shared forms, and still shared.
    #[test]
    fn the_small_forms_encode_alike_in_both_a_dict_and_a_charstring() {
        for val in [0, 1, -1, 107, -107, 108, -108, 1131, -1131] {
            let (mut dict, mut cs) = (Vec::new(), Vec::new());
            FontReconstructor::push_cff_dict_number(&mut dict, val);
            FontReconstructor::push_t2_number(&mut cs, val);
            assert_eq!(dict, cs, "{val} is encoded differently by the two");
            assert_eq!(decode(&dict), ("small", f64::from(val)), "{val}");
        }
    }

    /// A DICT keeps both of its wide forms; only the charstring lost one.
    #[test]
    fn a_dict_operand_still_widens_to_32_bits() {
        for (val, form) in [(1132, "int16"), (-32768, "int16"), (70000, "int32")] {
            let mut out = Vec::new();
            FontReconstructor::push_cff_dict_number(&mut out, val);
            let (got_form, got) = decode(&out);
            assert_eq!(got_form, form, "{val}");
            assert_eq!(got, f64::from(val), "{val}");
        }
    }
}

#[cfg(test)]
mod type1_subroutine_fan_out_tests {
    use super::type1_charstring::{Type1Program, convert_glyph};
    use std::collections::BTreeMap;
    use std::sync::mpsc;
    use std::time::Duration;

    /// Encrypts a charstring the way 7.2 of the Type 1 specification does, with `len_iv`
    /// leading zero bytes, so that `decrypt_charstring` gives `plain` back.
    fn encrypt_charstring(plain: &[u8], len_iv: usize) -> Vec<u8> {
        let mut r: u16 = 4330;
        let mut out = Vec::with_capacity(len_iv + plain.len());
        for &p in std::iter::repeat_n(&0u8, len_iv).chain(plain) {
            let c = p ^ (r >> 8) as u8;
            r = u16::from(c).wrapping_add(r).wrapping_mul(52845).wrapping_add(22719);
            out.push(c);
        }
        out
    }

    /// A subroutine that calls itself sixteen times finishes converting.
    ///
    /// The depth cap of 10 bounds how deep the calls go and not how many there are: a
    /// subroutine making k calls of its own costs k^10. Measured 2026-10-07 in a debug
    /// build, k = 5 took 2.3 s, 6 took 15.5 s and 7 took 79 s; at 16 it does not finish.
    /// It is reached through `perform_reconstruction` by a `/FontFile` holding a PFB
    /// program, which a hostile file can embed; a conforming PFA-style program fails
    /// `parse_pfb` before any charstring is converted (ROADMAP Z-2). PrintCraft found the
    /// same shape in Type 3 glyphs that show themselves.
    #[test]
    fn a_subroutine_that_calls_itself_many_times_finishes() {
        // `0 callsubr` sixteen times: 139 is the operand 0, 10 is callsubr.
        let subr: Vec<u8> = std::iter::repeat_n([139u8, 10], 16).flatten().collect();
        let subrs = vec![encrypt_charstring(&subr, 4)];
        let glyph = encrypt_charstring(&[139, 10, 14], 4);

        let (done, finished) = mpsc::channel();
        std::thread::spawn(move || {
            let charstrings = BTreeMap::new();
            let program = Type1Program {
                charstrings: &charstrings,
                subrs: &subrs,
                len_iv: Some(4),
                matrix: [1.0, 0.0, 0.0, 1.0, 0.0, 0.0],
            };
            let converted = convert_glyph(&glyph, &program);
            let _ = done.send(converted);
        });
        let converted = finished
            .recv_timeout(Duration::from_secs(10))
            .expect("a self-calling subroutine is still converting after 10 s");
        assert_eq!(converted.last(), Some(&14), "the glyph still ends with endchar");
    }
}

#[cfg(test)]
mod type1_program_tests {
    use super::FontReconstructor;
    use super::tests::TestFontInfo;

    /// Type 1 encryption (7.1, 7.2): `r` is 55665 for the eexec portion and 4330 for a
    /// charstring, and four zero bytes go first, as `lenIV 4` and eexec both expect.
    fn encrypt(plain: &[u8], mut r: u16) -> Vec<u8> {
        let mut out = Vec::with_capacity(plain.len() + 4);
        for &p in [0u8; 4].iter().chain(plain) {
            let c = p ^ (r >> 8) as u8;
            r = u16::from(c).wrapping_add(r).wrapping_mul(52845).wrapping_add(22719);
            out.push(c);
        }
        out
    }

    /// A Type 1 operand in the charstring number encoding (6.2).
    fn n(v: i32) -> Vec<u8> {
        match v {
            -107..=107 => vec![(v + 139) as u8],
            108..=1131 => vec![((v - 108) / 256 + 247) as u8, ((v - 108) % 256) as u8],
            -1131..=-108 => vec![((-v - 108) / 256 + 251) as u8, ((-v - 108) % 256) as u8],
            _ => [vec![255], v.to_be_bytes().to_vec()].concat(),
        }
    }

    /// A charstring from operands and operators: a number is an operand, and an operator
    /// is given as its byte, or as `[12, b]` for an escaped one.
    fn charstring(parts: &[&[i32]], ops: &[&[u8]]) -> Vec<u8> {
        parts
            .iter()
            .zip(ops)
            .flat_map(|(args, op)| args.iter().flat_map(|&a| n(a)).chain(op.iter().copied()))
            .collect()
    }

    /// A program as `/FontFile` holds one: clear text through `eexec`, then the Private
    /// dictionary and `/CharStrings` eexec-encrypted, with no PFB segment headers.
    fn program(glyphs: &[(&str, Vec<u8>)]) -> Vec<u8> {
        program_in(b"", glyphs)
    }

    /// The same, with `cleartext` added to the clear text before `eexec`.
    fn program_in(cleartext: &[u8], glyphs: &[(&str, Vec<u8>)]) -> Vec<u8> {
        let mut private = b"dup /Private 8 dict dup begin\n/lenIV 4 def\n/Subrs 0 array\nND\n\
            2 index /CharStrings 8 dict dup begin\n"
            .to_vec();
        for (name, cs) in glyphs {
            let cs = encrypt(cs, 4330);
            private.extend(format!("/{name} {} RD ", cs.len()).bytes());
            private.extend(cs);
            private.extend(b" ND\n");
        }
        private.extend(b"end\nend\nmark currentfile closefile\n");
        let mut data = b"%!FontType1-1.0: Test 001\n/FontName /Test def\n\
            /Encoding StandardEncoding def\n"
            .to_vec();
        data.extend(cleartext);
        data.extend(b"currentfile eexec\n");
        data.extend(encrypt(&private, 55665));
        data
    }

    #[derive(Default)]
    struct Outline(Vec<(char, Vec<f32>)>);
    impl ttf_parser::OutlineBuilder for Outline {
        fn move_to(&mut self, x: f32, y: f32) {
            self.0.push(('M', vec![x, y]));
        }
        fn line_to(&mut self, x: f32, y: f32) {
            self.0.push(('L', vec![x, y]));
        }
        fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
            self.0.push(('Q', vec![x1, y1, x, y]));
        }
        fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
            self.0.push(('C', vec![x1, y1, x2, y2, x, y]));
        }
        fn close(&mut self) {}
    }

    /// A glyph name of bytes that are not UTF-8, at the end of the program, is read without
    /// slicing past it. The name was read lossily, each invalid byte becoming three, and
    /// its length taken as the offset of what followed it: a slice from past the end, and
    /// a panic. The fuzzer found it (ROADMAP Z-1).
    #[test]
    fn a_glyph_name_that_is_not_utf8_reads_without_panicking() {
        let tail = b"/CharStrings 1 dict dup begin\n/\xff\xff\xff\xff";
        let data = FontReconstructor::parse_type1_data(b"", tail).expect("it parses");
        assert!(data.charstrings.is_empty());
        let subrs = b"/Subrs 1 array\ndup \xff\xff\xff\xff";
        assert!(FontReconstructor::parse_type1_data(b"", subrs).is_ok());
    }

    /// An embedded Type 1 program becomes a CFF program whose glyphs draw.
    ///
    /// Every assertion here failed on 2026-10-07 before the converter was rewritten: a
    /// `/FontFile` with no PFB headers was refused as "no valid segments", and a PFB one
    /// came out with its CharStrings INDEX three bytes off and no charset, so a reader
    /// found no glyphs at all (ROADMAP Z-2a). The rest are what Type 1 does that Type 2
    /// has no operator for: the sidebearing `hsbw` starts the outline at, `seac`, and flex.
    #[test]
    #[expect(
        clippy::too_many_lines,
        reason = "a test reads as one scenario, from its setup to its assertions"
    )]
    fn an_embedded_type1_program_converts_to_glyphs_that_draw() {
        const RMOVETO: &[u8] = &[21];
        const RLINETO: &[u8] = &[5];
        const HSBW: &[u8] = &[13];
        const ENDCHAR: &[u8] = &[14];
        const CLOSEPATH: &[u8] = &[9];
        const OTHERSUBR: &[u8] = &[12, 16];
        const POP: &[u8] = &[12, 17];
        const SEAC: &[u8] = &[12, 6];
        const SETCURRENTPOINT: &[u8] = &[12, 33];

        let a = charstring(
            &[&[50, 600], &[0, 0], &[500, 0], &[-250, 700], &[], &[]],
            &[HSBW, RMOVETO, RLINETO, RLINETO, CLOSEPATH, ENDCHAR],
        );
        let acute = charstring(
            &[&[100, 300], &[0, 600], &[100, 100], &[]],
            &[HSBW, RMOVETO, RLINETO, ENDCHAR],
        );
        // `A` (65) with `acute` (194) over it, the accent's origin 150 - 100 to the right.
        let a_acute = charstring(&[&[50, 600], &[100, 150, 0, 65, 194]], &[HSBW, SEAC]);
        // A flex: start it, a reference point, six points, end it.
        let mut flex_parts: Vec<Vec<i32>> = vec![vec![0, 500], vec![0, 0], vec![0, 1]];
        let mut flex_ops: Vec<&[u8]> = vec![HSBW, RMOVETO, OTHERSUBR];
        for (dx, dy) in [(100, 0), (0, 50), (50, 50), (50, 0), (50, 0), (50, -50), (0, -50)] {
            flex_parts.extend([vec![dx, dy], vec![0, 2]]);
            flex_ops.extend([RMOVETO, OTHERSUBR]);
        }
        flex_parts.extend([vec![50, 300, 0, 3, 0], vec![], vec![], vec![], vec![]]);
        flex_ops.extend([OTHERSUBR, POP, POP, SETCURRENTPOINT, ENDCHAR]);
        let flex_refs: Vec<&[i32]> = flex_parts.iter().map(Vec::as_slice).collect();
        let flexed = charstring(&flex_refs, &flex_ops);
        let notdef = charstring(&[&[0, 500], &[]], &[HSBW, ENDCHAR]);

        let data = program(&[
            (".notdef", notdef),
            ("A", a),
            ("Aacute", a_acute),
            ("acute", acute),
            ("flexed", flexed),
        ]);
        let font = FontReconstructor::transcode_type1_to_cff(&data, &TestFontInfo)
            .expect("a /FontFile program without PFB headers converts");
        let face = ttf_parser::Face::parse(&font.data, 0).expect("the result parses");

        assert_eq!(face.number_of_glyphs(), 5);
        let names: Vec<&str> =
            (0..5).filter_map(|g| face.glyph_name(ttf_parser::GlyphId(g))).collect();
        assert_eq!(names, [".notdef", "A", "Aacute", "acute", "flexed"]);

        let outline = |name: &str| {
            let gid = (0..5)
                .map(ttf_parser::GlyphId)
                .find(|&g| face.glyph_name(g) == Some(name))
                .expect("named");
            let mut o = Outline::default();
            face.outline_glyph(gid, &mut o);
            o.0
        };
        assert_eq!(
            outline("A"),
            [('M', vec![50.0, 0.0]), ('L', vec![550.0, 0.0]), ('L', vec![300.0, 700.0])],
            "the outline starts at hsbw's sidebearing"
        );
        let composed = outline("Aacute");
        assert_eq!(composed[..3], outline("A")[..], "the base is drawn where it is");
        assert_eq!(
            composed[3..],
            [('M', vec![150.0, 600.0]), ('L', vec![250.0, 700.0])],
            "the accent's origin is adx - asb, and its own sidebearing follows"
        );
        assert_eq!(
            outline("flexed"),
            [
                ('M', vec![0.0, 0.0]),
                ('C', vec![100.0, 50.0, 150.0, 100.0, 200.0, 100.0]),
                ('C', vec![250.0, 100.0, 300.0, 50.0, 300.0, 0.0]),
            ],
            "a flex is two curves, through the six points after the reference point"
        );
    }

    /// A program on a grid other than 1000 units is drawn at its size.
    ///
    /// The CFF states no `FontMatrix` and a reader takes 0.001, so a program stating
    /// `[0.0005 0 0 0.0005 0 0]` — 2000 units to the em — came out twice as large, and a
    /// skewed one upright (ROADMAP Z-2a). Its points are mapped through the matrix.
    #[test]
    fn a_program_on_another_grid_is_drawn_at_its_size() {
        let glyph = charstring(
            &[&[100, 1200], &[0, 0], &[1000, 0], &[0, 1400], &[]],
            &[&[13], &[21], &[5], &[5], &[14]],
        );
        let outline_of = |cleartext: &[u8]| {
            let data = program_in(cleartext, &[("A", glyph.clone())]);
            let font = FontReconstructor::transcode_type1_to_cff(&data, &TestFontInfo)
                .expect("it converts");
            let face = ttf_parser::Face::parse(&font.data, 0).expect("the result parses");
            let gid = (0..face.number_of_glyphs())
                .map(ttf_parser::GlyphId)
                .find(|&g| face.glyph_name(g) == Some("A"))
                .expect("named");
            let mut o = Outline::default();
            face.outline_glyph(gid, &mut o);
            let width = crate::program_glyphs::cff_name_advances(&font.data)
                .and_then(|advances| advances.get("A").copied())
                .map(f64::round);
            (o.0, width)
        };
        assert_eq!(
            outline_of(b"/FontMatrix [0.0005 0 0 0.0005 0 0] readonly def\n"),
            (
                vec![('M', vec![50.0, 0.0]), ('L', vec![550.0, 0.0]), ('L', vec![550.0, 700.0])],
                Some(600.0)
            ),
            "a 2000-unit program is halved, its advance with it"
        );
        let (oblique, _) = outline_of(b"/FontMatrix {0.001 0 0.0005 0.001 0 0} def\n");
        assert_eq!(oblique[2], ('L', vec![1800.0, 1400.0]), "a skew moves x by y");
        let (standard, _) = outline_of(b"");
        assert_eq!(standard[2], ('L', vec![1100.0, 1400.0]), "the usual matrix changes nothing");
    }
}
