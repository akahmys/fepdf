#![expect(
    clippy::suboptimal_flops,
    reason = "text placement keeps the multiply-then-add order of the text-space formulas (9.4.4), so a fused rounding does not move glyphs"
)]
use crate::RenderBackend;
use crate::interpreter::{Interpreter, Type3Advance};
use crate::{TextGlyph, TextState};
use fepdf_model::font::FontResource;
use fepdf_model::graphics::{Matrix, TextMatrices};
use fepdf_model::{Handle, Object, PdfError, PdfResult};

use fepdf_model::object::sublimation::Command;

impl Interpreter<'_> {
    /// Dispatches a normalized text command to the appropriate operator handler.
    #[expect(
        clippy::too_many_lines,
        reason = "dispatcher: one arm per `Command` a text object can carry, each"
    )]
    pub(crate) fn handle_text_command(&mut self, cmd: &Command) -> PdfResult<()> {
        // pushing that command's operands and calling the handler for that operator.
        // Bytes reach here the same way, by being sublimated first, so this is the only
        // place a text operator is acted on.
        match cmd {
            Command::BeginText => self.handle_text_scope_operator("BT"),
            Command::EndText => self.handle_text_scope_operator("ET"),
            Command::ShowText(s) => self.show_text(s),
            Command::ShowTextArray(arr) => self.handle_show_text_array_ir(arr),
            Command::SetFont { font, size } => {
                self.push_name(font);
                self.push_real(*size);
                self.handle_text_state_operator("Tf")
            }
            Command::MoveText(p) => {
                self.push_point(*p);
                self.handle_text_positioning_operator("Td")
            }
            Command::SetTextMatrix(m) => {
                self.push_affine(m);
                self.handle_text_positioning_operator("Tm")
            }
            Command::SetTextRise(f) => {
                self.push_real(*f);
                self.handle_text_state_operator("Ts")
            }
            Command::SetTextLeading(f) => {
                self.push_real(*f);
                self.handle_text_state_operator("TL")
            }
            Command::MoveToNextLine => self.handle_text_positioning_operator("T*"),
            Command::SetCharSpacing(s) => {
                self.push_real(*s);
                self.handle_text_state_operator("Tc")
            }
            Command::SetWordSpacing(s) => {
                self.push_real(*s);
                self.handle_text_state_operator("Tw")
            }
            Command::SetHorizontalScaling(s) => {
                self.push_real(*s);
                self.handle_text_state_operator("Tz")
            }
            Command::SetTextRenderMode(m) => {
                self.push_integer(*m as i64);
                self.handle_text_state_operator("Tr")
            }
            Command::SetWritingMode(w) => {
                self.state.text_state.wmode = *w;
                Ok(())
            }
            Command::Type3SetMetrics { wx, wy, bbox } => {
                if let Some(r) = bbox {
                    self.set_type3_metrics_bbox(*wx, *wy, r.x0, r.y0, r.x1, r.y1)?;
                } else {
                    self.set_type3_metrics(*wx, *wy)?;
                }
                Ok(())
            }
            // Handled by other handlers, but must be listed for Rule 5
            Command::PushState
            | Command::PopState
            | Command::Transform(_)
            | Command::MoveTo(_)
            | Command::LineTo(_)
            | Command::CurveTo(..)
            | Command::ClosePath
            | Command::Rect(_)
            | Command::Fill(_)
            | Command::Stroke(_)
            | Command::FillStroke(..)
            | Command::Clip(_)
            | Command::SetFillColor(_)
            | Command::SetStrokeColor(_)
            | Command::SetFillColorSpace(_)
            | Command::SetStrokeColorSpace(_)
            | Command::DrawXObject(_)
            | Command::BeginMarkedContent { .. }
            | Command::EndMarkedContent
            | Command::SetLineWidth(_)
            | Command::SetLineCap(_)
            | Command::SetLineJoin(_)
            | Command::SetMiterLimit(_)
            | Command::SetDashPattern(..) => Ok(()),
            Command::DrawInlineImage { width, height, format, data, source } => {
                self.draw_inline_image(source, data, (*width, *height, *format));
                Ok(())
            }
            Command::RawOperator { .. } => Ok(()),
        }
    }

    /// Handles operators that manage the scope of a text object (BT, ET).
    pub(crate) fn handle_text_scope_operator(&mut self, op: &str) -> PdfResult<()> {
        match op {
            "BT" => {
                self.text_matrices = Some(TextMatrices::default());
            }
            "ET" => {
                self.text_matrices = None;
            }
            _ => {}
        }
        Ok(())
    }

    /// Handles operators that modify the text state (Tf, Ts, Tc, Tw, Tz, Tr).
    pub(crate) fn handle_text_state_operator(&mut self, op: &str) -> PdfResult<()> {
        match op {
            "Tf" => {
                let size = self.pop_f64()?;
                let name = self.pop_name()?;
                self.state.text_state.font = Some(name.clone());
                // `Tf` and an `ExtGState` `/Font` are two ways to say the same thing, so
                // the later one wins and clears the other.
                self.state.text_state.font_ref = None;
                self.state.text_state.font_size = size;
                let _ = self.resolve_font_resource(&name).map_err(|e| {
                    log::debug!("[SDK] Failed to resolve font {}: {:?}", name.as_str(), e);
                    e
                })?;
            }
            "Ts" => {
                self.state.text_state.rise = self.pop_f64()?;
            }
            "Tc" => {
                let spacing = self.pop_f64()?;
                self.state.text_state.char_spacing = spacing;
                self.backend.set_char_spacing(spacing);
            }
            "Tw" => {
                let spacing = self.pop_f64()?;
                self.state.text_state.word_spacing = spacing;
                self.backend.set_word_spacing(spacing);
            }
            "Tz" => {
                self.state.text_state.horizontal_scaling = self.pop_f64()?;
            }
            "Tr" => {
                let mode = self.pop_i64()?;
                let m =
                    fepdf_model::graphics::TextRenderingMode::from_i64(mode).unwrap_or_else(|| {
                        self.record_undefined_enumerant("9.3.6", "Table 106", "Tr", mode);
                        fepdf_model::graphics::TextRenderingMode::Fill
                    });
                self.state.text_state.rendering_mode = m;
                self.backend.set_text_render_mode(m);
            }
            "TL" => {
                self.state.text_state.leading = self.pop_f64()?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Handles operators that position the text (Td, TD, Tm, T*).
    #[expect(
        clippy::many_single_char_names,
        reason = "the operands keep the names 9.4.2 gives them (tx, ty, a to f)"
    )]
    pub(crate) fn handle_text_positioning_operator(&mut self, op: &str) -> PdfResult<()> {
        match op {
            "Td" => {
                let ty = self.pop_f64()?;
                let tx = self.pop_f64()?;
                let m = self.text_matrices.get_or_insert_with(TextMatrices::default);
                let nl = Matrix::new(1.0, 0.0, 0.0, 1.0, tx, ty);
                m.tlm = m.tlm.concat(&nl);
                m.tm = m.tlm;
            }
            "TD" => {
                let ty = self.pop_f64()?;
                let tx = self.pop_f64()?;
                self.state.text_state.leading = -ty;
                let m = self.text_matrices.get_or_insert_with(TextMatrices::default);
                let nl = Matrix::new(1.0, 0.0, 0.0, 1.0, tx, ty);
                m.tlm = m.tlm.concat(&nl);
                m.tm = m.tlm;
            }
            "Tm" => {
                let f = self.pop_f64()?;
                let e = self.pop_f64()?;
                let d = self.pop_f64()?;
                let c = self.pop_f64()?;
                let b = self.pop_f64()?;
                let a = self.pop_f64()?;
                let mat = Matrix::new(a, b, c, d, e, f);
                let m = self.text_matrices.get_or_insert_with(TextMatrices::default);
                m.tm = mat;
                m.tlm = m.tm;
            }
            "T*" => {
                let leading = self.state.text_state.leading;
                let m = self.text_matrices.get_or_insert_with(TextMatrices::default);
                let nl = Matrix::new(1.0, 0.0, 0.0, 1.0, 0.0, -leading);
                m.tlm = m.tlm.concat(&nl);
                m.tm = m.tlm;
            }
            _ => {}
        }
        Ok(())
    }

    /// Handles operators that show text (Tj, TJ, ', ").
    pub(crate) fn set_type3_metrics(&mut self, wx: f64, wy: f64) -> PdfResult<()> {
        log::debug!("[SDK] d0 wx={wx}, wy={wy}");
        self.type3_advance = Some(Type3Advance { wx, wy, llx: 0.0, lly: 0.0, urx: 0.0, ury: 0.0 });
        Ok(())
    }

    pub(crate) fn set_type3_metrics_bbox(
        &mut self,
        wx: f64,
        wy: f64,
        llx: f64,
        lly: f64,
        urx: f64,
        ury: f64,
    ) -> PdfResult<()> {
        log::debug!("[SDK] d1 wx={wx}, wy={wy}, bbox=({llx:?}, {lly:?}, {urx:?}, {ury:?})");
        self.type3_advance = Some(Type3Advance { wx, wy, llx, lly, urx, ury });
        Ok(())
    }

    pub(crate) fn handle_text_showing_operator(&mut self, op: &str) -> PdfResult<()> {
        match op {
            "Tj" => {
                let s = self.pop_string()?;
                self.show_text(&s)?;
            }
            "TJ" => {
                let a = self.pop_array()?;
                self.show_text_array(a)?;
            }
            "'" => {
                self.handle_text_positioning_operator("T*")?;
                let s = self.pop_string()?;
                self.show_text(&s)?;
            }
            "\"" => {
                let s = self.pop_string()?;
                let tc = self.pop_f64()?;
                let tw = self.pop_f64()?;
                self.state.text_state.word_spacing = tw;
                self.backend.set_word_spacing(tw);
                self.state.text_state.char_spacing = tc;
                self.backend.set_char_spacing(tc);
                self.stack.push(Object::String(s));
                self.handle_text_showing_operator("'")?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Handles the execution of a pre-sublimated text array command (TJ).
    ///
    /// This method preserves numeric offsets for kerning and precise character positioning,
    /// ensuring correct layout for complex vertical and horizontal text blocks.
    pub(crate) fn handle_show_text_array_ir(
        &mut self,
        arr: &[fepdf_model::object::sublimation::TextArrayItem],
    ) -> PdfResult<()> {
        use fepdf_model::object::sublimation::TextArrayItem;

        let font_name = self.state.text_state.font.clone();
        let wmode = if let Some(ref f) = font_name {
            self.resolve_font_resource(f).map_or(0, |r| r.wmode())
        } else {
            0
        };

        for item in arr {
            match item {
                TextArrayItem::Text(s) => self.show_text(s)?,
                TextArrayItem::Offset(n) => {
                    let th = self.state.text_state.horizontal_scaling / 100.0;
                    let displacement = n / 1000.0 * self.state.text_state.font_size;
                    let m = self.text_matrices.get_or_insert_with(TextMatrices::default);
                    let shift = if wmode == 1 {
                        Matrix::new(1.0, 0.0, 0.0, 1.0, 0.0, -displacement)
                    } else {
                        Matrix::new(1.0, 0.0, 0.0, 1.0, -displacement * th, 0.0)
                    };
                    m.tm = m.tm.concat(&shift);
                }
            }
        }
        Ok(())
    }

    /// The font in force, however it was selected.
    ///
    /// `Tf` names a resource; an `ExtGState` `/Font` gives the dictionary directly
    /// (Table 57). Both end here so that no caller has to know which happened.
    pub(crate) fn current_font(&mut self) -> PdfResult<std::sync::Arc<FontResource>> {
        if let Some(handle) = self.state.text_state.font_ref {
            return self.get_font(handle, None);
        }
        let name = self
            .state
            .text_state
            .font
            .as_ref()
            .ok_or_else(|| {
                PdfError::violation("9.3", "no font is selected: neither Tf nor an ExtGState /Font")
            })?
            .clone();
        self.resolve_font_resource(&name).map_err(|e| {
            log::debug!("[SDK] failed to resolve font {}: {:?}", name.as_str(), e);
            e
        })
    }

    pub(crate) fn show_text(&mut self, text: &[u8]) -> PdfResult<()> {
        let res = self.current_font()?;
        let glyphs: Vec<TextGlyph> = self.map_text_to_glyphs(text, &res)?;

        let tm = self.text_matrices.as_ref().map(|m| m.tm).unwrap_or_default();
        let rise = self.state.text_state.rise;
        let rise_mat = if res.wmode() == 1 {
            Matrix::new(1.0, 0.0, 0.0, 1.0, rise, 0.0)
        } else {
            Matrix::new(1.0, 0.0, 0.0, 1.0, 0.0, rise)
        };
        let render = tm.concat(&rise_mat);

        let font_size = self.state.text_state.font_size;
        let th = self.state.text_state.horizontal_scaling / 100.0;
        let text_state = TextState {
            tc: self.state.text_state.char_spacing,
            tw: self.state.text_state.word_spacing,
            th,
            is_vertical: res.wmode() == 1,
        };

        // **Type 3 draws through `render_type3_glyphs` and advances by what it drew**, so
        // it neither reaches the backend here nor uses the width table below. This used to
        // be asked twice, the first time with an empty body.
        let (total_adv_x, total_adv_y) = if res.subtype.as_str() == "Type3" {
            self.render_type3_glyphs(&glyphs)?
        } else {
            if self.text_matrices.is_some() {
                self.backend.show_text(
                    &glyphs,
                    font_size,
                    render.as_affine(),
                    text_state,
                    self.op_index,
                );
            }
            self.advance_of(&glyphs, font_size, th, res.wmode() == 1)
        };

        let advance_mat = Matrix::new(1.0, 0.0, 0.0, 1.0, total_adv_x, total_adv_y);
        if let Some(m) = self.text_matrices.as_mut() {
            m.tm = m.tm.concat(&advance_mat);
        }
        Ok(())
    }

    /// How far a run moves the text matrix (9.4.4).
    ///
    /// **Word spacing applies to the single byte 32 and not to a two-byte code that
    /// happens to be 32** — the glyph's `char_code` is what is compared, so a CID font
    /// whose code 0x20 is not a space does not gain the extra advance. `th` scales the
    /// horizontal advance and, per 9.3.5, does not scale the vertical one.
    fn advance_of(
        &self,
        glyphs: &[TextGlyph],
        font_size: f64,
        th: f64,
        is_vertical: bool,
    ) -> (f64, f64) {
        let (tc, tw) = (self.state.text_state.char_spacing, self.state.text_state.word_spacing);
        let mut total = (0.0, 0.0);
        for glyph in glyphs {
            let width_pt = f64::from(glyph.width) / 1000.0 * font_size;
            let is_space = glyph.char_code == 0x20;
            if is_vertical {
                total.1 += width_pt * th - tc - if is_space { tw } else { 0.0 };
            } else {
                total.0 += (width_pt + tc) * th + if is_space { tw * th } else { 0.0 };
            }
        }
        total
    }

    pub(crate) fn render_type3_glyphs(&mut self, glyphs: &[TextGlyph]) -> PdfResult<(f64, f64)> {
        let res = self.current_font()?;

        let _font_matrix = res.font_matrix.unwrap_or([0.001, 0.0, 0.0, 0.001, 0.0, 0.0]);
        let mut total_adv_x = 0.0;
        let mut total_adv_y = 0.0;

        let font_size = self.state.text_state.font_size;
        let th = self.state.text_state.horizontal_scaling / 100.0;

        for glyph in glyphs {
            let (adv_x, adv_y) = self.render_single_type3_glyph(
                &res,
                glyph,
                total_adv_x,
                total_adv_y,
                font_size,
                th,
            )?;
            total_adv_x += adv_x;
            total_adv_y += adv_y;
        }

        Ok((total_adv_x, total_adv_y))
    }

    fn setup_type3_transform(
        &mut self,
        res: &FontResource,
        total_adv_x: f64,
        total_adv_y: f64,
        font_size: f64,
        th: f64,
    ) {
        if let Some(m) = self.text_matrices {
            let fm_f32 = res.font_matrix.unwrap_or([0.001, 0.0, 0.0, 0.001, 0.0, 0.0]);
            let fm_f64 = [
                f64::from(fm_f32[0]),
                f64::from(fm_f32[1]),
                f64::from(fm_f32[2]),
                f64::from(fm_f32[3]),
                f64::from(fm_f32[4]),
                f64::from(fm_f32[5]),
            ];
            let h_scale = if res.wmode() == 1 { 1.0 } else { th };
            let v_scale = if res.wmode() == 1 { th } else { 1.0 };
            let text_to_pt =
                kurbo::Affine::scale_non_uniform(font_size * h_scale, font_size * v_scale);
            let local_to_text = kurbo::Affine::new(fm_f64);
            let translate = kurbo::Affine::translate((total_adv_x, total_adv_y));

            let target_mat = self.state.ctm.as_affine()
                * m.tm.as_affine()
                * translate
                * text_to_pt
                * local_to_text;
            self.state.ctm = Matrix(target_mat.as_coeffs());
            self.update_backend_transform();
        }
    }

    fn execute_type3_stream(&mut self, stream_h: Handle<Object>, glyph_name: &str) {
        if !self.may_nest(&format!("Type 3 glyph {glyph_name}")) {
            return;
        }
        self.type3_advance = None;
        self.in_type3_glyph = true;
        let old_stack = std::mem::take(&mut self.state_stack);
        // A glyph stream gets its own marked-content stack for the same reason a form
        // does: an unbalanced `EMC` inside one glyph must not reveal a hidden section
        // that the text it belongs to sits inside.
        if let Err(e) = self.in_nested_content(|me| me.execute(stream_h)) {
            // 9.6.5: a Type 3 glyph *is* a content stream, so one that will not run
            // leaves a hole in the text with the advance still applied — the line keeps
            // its spacing and loses its character, which reads as a rendering bug rather
            // than as a file this engine could not draw.
            self.doc.record(fepdf_model::interpretation::Decision::violation(
                "9.6.5",
                format!("the /CharProcs stream for glyph {glyph_name} would not run: {e}"),
                "drew nothing for it and kept the glyph's advance",
            ));
        }
        self.state_stack = old_stack;
        self.in_type3_glyph = false;
    }

    fn calculate_type3_advance(
        &self,
        res: &FontResource,
        glyph: &TextGlyph,
        font_size: f64,
        th: f64,
    ) -> (f64, f64) {
        let (wx, mut wy) = if let Some(adv) = self.type3_advance {
            (adv.wx, adv.wy)
        } else {
            (f64::from(glyph.width), 0.0)
        };

        if res.wmode() == 1 && wy == 0.0 {
            wy = 1000.0;
        }

        let fm_f32 = res.font_matrix.unwrap_or([0.001, 0.0, 0.0, 0.001, 0.0, 0.0]);
        let dx_text = f64::from(fm_f32[0]) * wx + f64::from(fm_f32[2]) * wy;
        let dy_text = f64::from(fm_f32[1]) * wx + f64::from(fm_f32[3]) * wy;
        let mut dx = dx_text * font_size * th;
        let mut dy = dy_text * font_size;

        if res.wmode() == 1 {
            dy -= self.state.text_state.char_spacing;
            if glyph.char_code == 0x20 {
                dy -= self.state.text_state.word_spacing;
            }
        } else {
            dx += self.state.text_state.char_spacing * th;
            if glyph.char_code == 0x20 {
                dx += self.state.text_state.word_spacing * th;
            }
        }
        (dx, dy)
    }

    fn render_single_type3_glyph(
        &mut self,
        res: &FontResource,
        glyph: &TextGlyph,
        total_adv_x: f64,
        total_adv_y: f64,
        font_size: f64,
        th: f64,
    ) -> PdfResult<(f64, f64)> {
        let mut glyph_name =
            glyph.name.clone().unwrap_or_else(|| format!("g{:X}", glyph.char_code));

        if glyph_name.starts_with('/') {
            glyph_name = glyph_name[1..].to_string();
        }

        let stream_h = match res.char_procs.as_ref().and_then(|cp| cp.get(&glyph_name)) {
            Some(h) => h,
            None => {
                log::debug!("[SDK] Type 3 glyph {glyph_name} not found in CharProcs");
                return Ok((0.0, 0.0));
            }
        };

        let old_state = self.state.clone();
        self.backend.push_state();

        self.setup_type3_transform(res, total_adv_x, total_adv_y, font_size, th);
        self.execute_type3_stream(*stream_h, &glyph_name);

        self.backend.pop_state();
        self.state = old_state;
        self.update_backend_transform();

        let (dx, dy) = self.calculate_type3_advance(res, glyph, font_size, th);
        Ok((dx, dy))
    }

    pub(crate) fn show_text_array(&mut self, arr: Handle<Vec<Object>>) -> PdfResult<()> {
        if let Some(array) = self.doc.arena().get_array(arr) {
            let font_name = self.state.text_state.font.clone();
            let wmode = if let Some(ref f) = font_name {
                self.resolve_font_resource(f).map_or(0, |r| r.wmode())
            } else {
                0
            };

            for obj in array {
                match obj {
                    Object::String(s) => self.show_text(&s)?,
                    Object::Hex(s) => self.show_text(&s)?,
                    Object::Text(s) => self.show_text(s.as_bytes())?,
                    _ if obj.as_f64().is_some() => {
                        let n = obj
                            .as_f64()
                            .ok_or_else(|| PdfError::violation("9.4.3", "Invalid number in TJ"))?;
                        let th = self.state.text_state.horizontal_scaling / 100.0;
                        let displacement = n / 1000.0 * self.state.text_state.font_size;
                        let m = self.text_matrices.get_or_insert_with(TextMatrices::default);
                        let shift = if wmode == 1 {
                            Matrix::new(1.0, 0.0, 0.0, 1.0, 0.0, -displacement)
                        } else {
                            Matrix::new(1.0, 0.0, 0.0, 1.0, -displacement * th, 0.0)
                        };
                        m.tm = m.tm.concat(&shift);
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    pub(crate) fn map_text_to_glyphs(
        &self,
        text: &[u8],
        font: &FontResource,
    ) -> PdfResult<Vec<TextGlyph>> {
        let mut glyphs = Vec::new();
        let mut i = 0;
        while let Some(rest) = text.get(i..).filter(|rest| !rest.is_empty()) {
            let (consumed, u, source) = font.decode_next_sourced(rest);
            let Some(code) = rest.get(..consumed).filter(|code| !code.is_empty()) else {
                break;
            };
            glyphs.push(self.glyph_of(font, code, u, source));
            i += consumed;
        }
        Ok(glyphs)
    }

    /// One glyph, from the bytes one code occupies and what `/ToUnicode` made of them.
    fn glyph_of(
        &self,
        font: &FontResource,
        code: &[u8],
        unicode: Option<String>,
        source: fepdf_model::font::UnicodeSource,
    ) -> TextGlyph {
        let cid = font.to_cid(code);
        let char_code = match code {
            [byte] => u32::from(*byte),
            [high, low] => (u32::from(*high) << 8) | u32::from(*low),
            _ => cid,
        };

        let vertical = font.wmode() == 1;
        let (w1_y, vx, vy) =
            if vertical { font.glyph_vertical_metrics(cid) } else { (0.0, 0.0, 0.0) };
        let width = if vertical { w1_y } else { font.glyph_width_by_cid(cid) };

        let unicode = unicode.or_else(|| space_for_low_cid(font, cid));
        let hint = unicode.as_ref().and_then(|s| s.chars().next());
        let resolved_gid = font.resolve_gid(cid, hint, None);

        TextGlyph {
            gid: resolved_gid.unwrap_or(0),
            name: font.encoding.as_ref().and_then(|enc| enc.mappings.get(code).cloned()),
            char_code,
            unicode: unicode.unwrap_or_default(),
            width,
            vx,
            vy,
            is_fallback: resolved_gid.is_none(),
            source,
        }
    }
}

/// The space a Japanese CID font puts at CID 1, 2 or 3 and does not map in `/ToUnicode`.
///
/// **A guess, and it is here rather than inline so that it reads as one.** The three CIDs
/// are the proportional, half-width and third-width spaces of Adobe-Japan1, and a file
/// that omits them from `/ToUnicode` extracts as three empty strings without this. The
/// font is taken for Japanese from its `/BaseFont` name or from being CID-keyed at all,
/// which is broader than the collection and is why this only fires for those three CIDs.
fn space_for_low_cid(font: &FontResource, cid: u32) -> Option<String> {
    if !matches!(cid, 1..=3) {
        return None;
    }
    let name = font.base_font.as_str();
    let lower = name.to_lowercase();
    let japanese = lower.contains("mincho")
        || lower.contains("gothic")
        || name.contains("明朝")
        || name.contains("ゴシック")
        || font.is_cid_keyed;
    japanese.then(|| " ".to_string())
}
