use crate::RenderBackend;
use crate::interpreter::Interpreter;
use fepdf_model::{FromPdfObject, Handle, LineCap, LineJoin, Matrix, Object, PdfName, PdfResult};
use std::collections::BTreeMap;

const MAX_GSTATE_STACK_DEPTH: usize = 64;

impl Interpreter<'_> {
    #[expect(
        clippy::many_single_char_names,
        reason = "the operands keep the single-letter names the graphics-state operators give them"
    )]
    #[expect(
        clippy::too_many_lines,
        reason = "dispatcher: one arm per graphics-state operator of Table 57, each"
    )]
    pub(crate) fn handle_state_operator(&mut self, op: &str) -> PdfResult<()> {
        // popping that operator's own operands. Splitting it moves the operand order away
        // from the operator name, which is the one thing a reader checks here.
        match op {
            "q" => {
                if self.state_stack.len() < MAX_GSTATE_STACK_DEPTH {
                    self.state_stack.push(self.state.clone());
                    self.backend.push_state();
                }
            }
            "Q" => {
                let current_clips = self.state.clip_count;
                if let Some(old) = self.state_stack.pop() {
                    let target_clips = old.clip_count;

                    // Restore clip stack by popping the difference BEFORE popping state
                    if current_clips > target_clips {
                        for _ in 0..(current_clips - target_clips) {
                            self.backend.pop_clip();
                        }
                    }

                    self.state = old;
                    self.backend.pop_state();
                    self.update_backend_transform();
                    // A soft mask lasts until the state that set it is restored
                    // (11.6.5.2), so this is where its bracket closes and the group
                    // that defines it is replayed.
                    self.close_mask_scopes_above(self.state_stack.len())?;
                }
            }
            "cm" => {
                let f = self.pop_f64()?;
                let e = self.pop_f64()?;
                let d = self.pop_f64()?;
                let c = self.pop_f64()?;
                let b = self.pop_f64()?;
                let a = self.pop_f64()?;
                let mat = Matrix::new(a, b, c, d, e, f);
                self.state.ctm = self.state.ctm.concat(&mat);
                self.update_backend_transform();
            }
            "gs" => {
                let name = self.pop_name()?;
                self.handle_gs_operator(&name)?;
            }
            "w" => {
                self.state.stroke_style.width = self.pop_f64()?;
            }
            "J" => {
                let val = self.pop_i64()?;
                self.state.stroke_style.cap = LineCap::from_i64(val).unwrap_or_else(|| {
                    self.record_undefined_enumerant("8.4.3.3", "Table 53", "J", val);
                    LineCap::Butt
                });
            }
            "j" => {
                let val = self.pop_i64()?;
                self.state.stroke_style.join = LineJoin::from_i64(val).unwrap_or_else(|| {
                    self.record_undefined_enumerant("8.4.3.4", "Table 54", "j", val);
                    LineJoin::Miter
                });
            }
            "M" => {
                self.state.stroke_style.miter_limit = self.pop_f64()?;
            }
            "d" => {
                let phase = self.pop_f64()?;
                let arr_h = self.pop_array()?;
                let mut dash = Vec::new();
                if let Some(arr) = self.doc.arena().get_array(arr_h) {
                    for item in arr {
                        if let Some(f) = item.as_f64() {
                            dash.push(f);
                        }
                    }
                }
                self.state.stroke_style.dash_pattern = Some((dash, phase));
            }
            // Consumed, not modelled. Flatness tolerance and rendering intent are the
            // two graphics-state parameters this engine keeps nothing for — unlike `w`,
            // `J`, `j`, `M` and `d` above — and until now they consumed *no* operands
            // either, because they fell into the arm below.
            //
            // An operator that does not consume its operands leaves them for the next
            // one. `/Perceptual ri` ahead of a `scn` made the colour operator count one
            // operand too many and take its fallback arm, which is how the cyan square
            // of `UnknownFilter-ICC.pdf` came to be painted black. Found by measuring
            // that file, not by reading this function.
            //
            // `pop` rather than `pop_f64`: the arity is what is being fixed here, and a
            // malformed stream that writes `i` with nothing under it should not start
            // failing a whole page over an operator whose value is discarded anyway.
            "i" | "ri" => {
                self.stack.pop();
            }
            _ => {}
        }
        Ok(())
    }

    /// Table 57's `/Font`: `[font size]`, where the font is an indirect reference to a
    /// font dictionary rather than a resource name.
    ///
    /// Ignored until `NegativeFontSize.pdf` was measured — its page sets the font this
    /// way before it ever reaches a `Tf`, so `show_text` found no font, failed, and took
    /// the whole content stream with it. PDFKit read 327 characters from that page and
    /// this engine read none.
    fn apply_gs_font(&mut self, gs_dict: &BTreeMap<Handle<PdfName>, Object>) {
        let key = self.doc.arena().intern_name(PdfName::new("Font"));
        let Some(entry) = gs_dict.get(&key) else { return };
        let Some(pair) = entry.resolve(self.doc.arena()).as_array() else { return };
        let Some(items) = self.doc.arena().get_array(pair) else { return };
        let [font, size] = &items[..] else { return };
        let Some(handle) = font.as_reference() else { return };

        self.state.text_state.font_ref = Some(handle);
        // At most one of the two is ever set: whichever of `Tf` and `gs` came last wins.
        self.state.text_state.font = None;
        if let Some(size) = size.resolve(self.doc.arena()).as_f64() {
            self.state.text_state.font_size = size;
        }
    }

    /// Applies Table 57's line parameters — `/LW`, `/LC`, `/LJ`, `/ML`, `/D`.
    ///
    /// **`gs` reached none of these until 2026-09-06**, so a page that set its stroke
    /// width through an `/ExtGState` drew at the initial width and was indistinguishable
    /// from one that set nothing. `StrokeStyle`'s own fields are documented by these
    /// key names, which is how long the gap had been visible without being seen.
    ///
    /// An enumerant the standard does not define is substituted and recorded, exactly as
    /// `J` and `j` do for the same values (Rule 20). `/LW` and `/ML` take any number, so
    /// there is nothing to refuse in them.
    fn apply_gs_stroke_style(&mut self, gs_dict: &BTreeMap<Handle<PdfName>, Object>) {
        let arena = self.doc.arena();
        let at = |key: &str| gs_dict.get(&arena.intern_name(PdfName::new(key))).cloned();

        if let Some(width) = at("LW").and_then(|o| o.resolve(arena).as_f64()) {
            self.state.stroke_style.width = width;
        }
        if let Some(limit) = at("ML").and_then(|o| o.resolve(arena).as_f64()) {
            self.state.stroke_style.miter_limit = limit;
        }
        if let Some(val) = at("LC").and_then(|o| o.resolve(arena).as_integer()) {
            self.state.stroke_style.cap = LineCap::from_i64(val).unwrap_or_else(|| {
                self.record_undefined_enumerant("8.4.3.3", "Table 53, reached as /LC", "gs", val);
                LineCap::Butt
            });
        }
        if let Some(val) = at("LJ").and_then(|o| o.resolve(arena).as_integer()) {
            self.state.stroke_style.join = LineJoin::from_i64(val).unwrap_or_else(|| {
                self.record_undefined_enumerant("8.4.3.4", "Table 54, reached as /LJ", "gs", val);
                LineJoin::Miter
            });
        }
        if let Some(pattern) = at("D").and_then(|o| self.dash_from_ext_g_state(&o)) {
            self.state.stroke_style.dash_pattern = Some(pattern);
        }
    }

    /// `/D` is `[dashArray dashPhase]`, where `d` takes the two as separate operands.
    fn dash_from_ext_g_state(&self, entry: &Object) -> Option<(Vec<f64>, f64)> {
        let arena = self.doc.arena();
        let items = arena.get_array(entry.resolve(arena).as_array()?)?;
        let [array, phase] = &items[..] else { return None };
        let dashes = arena.get_array(array.resolve(arena).as_array()?)?;
        let lengths: Vec<f64> =
            dashes.iter().filter_map(|item| item.resolve(arena).as_f64()).collect();
        Some((lengths, phase.resolve(arena).as_f64()?))
    }

    fn handle_gs_operator(&mut self, name: &PdfName) -> PdfResult<()> {
        let entry =
            self.find_resource(&self.doc.arena().intern_name(PdfName::new("ExtGState")), name)?;
        let gs_obj = entry.resolve(self.doc.arena());
        if let Object::Dictionary(h) = gs_obj
            && let Some(gs_dict) = self.doc.arena().get_dict(h)
        {
            let ca_key = self.doc.arena().intern_name(PdfName::new("ca"));
            let ca_up_key = self.doc.arena().intern_name(PdfName::new("CA"));
            let bm_key = self.doc.arena().intern_name(PdfName::new("BM"));
            let smask_key = self.doc.arena().intern_name(PdfName::new("SMask"));
            self.apply_gs_font(&gs_dict);
            self.apply_gs_stroke_style(&gs_dict);

            if let Some(ca) = gs_dict.get(&ca_key).and_then(|o| o.as_f64()) {
                self.state.fill_alpha = ca;
                self.backend.set_fill_alpha(ca);
            }
            if let Some(ca_up) = gs_dict.get(&ca_up_key).and_then(|o| o.as_f64()) {
                self.state.stroke_alpha = ca_up;
                self.backend.set_stroke_alpha(ca_up);
            }
            if let Some(bm_obj) = gs_dict.get(&bm_key)
                && let Ok(bm) = fepdf_model::graphics::BlendMode::from_pdf_object(
                    bm_obj.resolve(self.doc.arena()),
                    self.doc.arena(),
                )
            {
                self.state.blend_mode = bm;
                self.backend.set_blend_mode(bm);
            }
            if let Some(smask_obj) = gs_dict.get(&smask_key) {
                self.handle_soft_mask_entry(&smask_obj.clone())?;
            }
        }
        Ok(())
    }
}
