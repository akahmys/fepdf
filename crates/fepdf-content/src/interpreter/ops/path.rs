use crate::interpreter::Interpreter;
use fepdf_model::graphics::WindingRule;
use fepdf_model::interpretation::Decision;
use fepdf_model::{PdfError, PdfResult};

impl Interpreter<'_> {
    pub(crate) fn handle_path_operator(&mut self, op: &str) -> PdfResult<()> {
        if matches!(op, "l" | "c" | "v" | "y" | "h") && !self.path.has_current_point() {
            self.record_segment_without_a_subpath(op);
        }
        match op {
            "m" => {
                let y = self.pop_f64()?;
                let x = self.pop_f64()?;
                self.path.move_to(x, y);
            }
            "l" => {
                let y = self.pop_f64()?;
                let x = self.pop_f64()?;
                self.path.line_to(x, y);
            }
            "c" => {
                let y3 = self.pop_f64()?;
                let x3 = self.pop_f64()?;
                let y2 = self.pop_f64()?;
                let x2 = self.pop_f64()?;
                let y1 = self.pop_f64()?;
                let x1 = self.pop_f64()?;
                self.path.curve_to(x1, y1, x2, y2, x3, y3);
            }
            "v" => {
                let y3 = self.pop_f64()?;
                let x3 = self.pop_f64()?;
                let y2 = self.pop_f64()?;
                let x2 = self.pop_f64()?;
                self.path.curve_v(x2, y2, x3, y3);
            }
            "y" => {
                let y3 = self.pop_f64()?;
                let x3 = self.pop_f64()?;
                let y1 = self.pop_f64()?;
                let x1 = self.pop_f64()?;
                self.path.curve_y(x1, y1, x3, y3);
            }
            "re" => {
                let h = self.pop_f64()?;
                let w = self.pop_f64()?;
                let y = self.pop_f64()?;
                let x = self.pop_f64()?;
                self.path.rectangle(x, y, w, h);
            }
            "h" => self.path.close_path(),
            "W" => self.pending_clip = Some(WindingRule::NonZero),
            "W*" => self.pending_clip = Some(WindingRule::EvenOdd),
            _ => return Err(PdfError::internal(format!("Invalid path op: {op}"))),
        }
        Ok(())
    }

    /// Records a segment or `h` with no subpath open (8.5.2.1: a path begins with `m` or
    /// `re`, and every other construction operator continues from the current point).
    ///
    /// **It was accepted silently** (ROADMAP AE-6c): `PathBuilder` starts the segment at
    /// the origin and ignores the `h`, which a reader may also do, but Rule 20 holds that
    /// a departure is said even when what is drawn is right.
    fn record_segment_without_a_subpath(&self, op: &str) {
        let done = if op == "h" {
            "closed nothing and carried on"
        } else {
            "began the subpath at the origin, as though `0 0 m` had come first"
        };
        self.doc.record(Decision::violation(
            "8.5.2.1",
            format!(
                "operator {op:?} at index {:?} has no current point: no `m` or `re` opened \
                 a subpath",
                self.op_index
            ),
            done,
        ));
    }
}
