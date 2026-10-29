//! Accumulates PDF path-construction operators into a `kurbo` path.

use kurbo::{BezPath, Point};

/// Helper to build Kurbo paths from PDF path operations.
#[derive(Debug, Clone)]
pub struct PathBuilder {
    path: BezPath,
    current_point: Option<Point>,
    /// Where the subpath `h` closes back to (8.5.2.1). `None` until an `m` opens one,
    /// which is what tells `close_path` there is nothing to close.
    subpath_start: Option<Point>,
}

impl Default for PathBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl PathBuilder {
    /// Starts an empty path with no current point.
    #[must_use]
    pub fn new() -> Self {
        Self { path: BezPath::new(), current_point: None, subpath_start: None }
    }

    /// Whether a subpath is open, so that a segment or `h` has somewhere to start.
    #[must_use]
    pub const fn has_current_point(&self) -> bool {
        self.current_point.is_some()
    }

    /// PDF `m`: begins a new subpath at (`x`, `y`).
    pub fn move_to(&mut self, x: f64, y: f64) {
        let p = Point::new(x, y);
        self.path.move_to(p);
        self.current_point = Some(p);
        self.subpath_start = Some(p);
    }

    fn ensure_current_point(&mut self) {
        if self.current_point.is_none() {
            self.move_to(0.0, 0.0);
        }
    }

    /// PDF `l`: appends a straight segment to (`x`, `y`).
    pub fn line_to(&mut self, x: f64, y: f64) {
        self.ensure_current_point();
        let p = Point::new(x, y);
        self.path.line_to(p);
        self.current_point = Some(p);
    }

    /// PDF `c`: appends a cubic Bezier with both control points given.
    pub fn curve_to(&mut self, x1: f64, y1: f64, x2: f64, y2: f64, x3: f64, y3: f64) {
        self.ensure_current_point();
        let p3 = Point::new(x3, y3);
        self.path.curve_to(Point::new(x1, y1), Point::new(x2, y2), p3);
        self.current_point = Some(p3);
    }

    /// PDF 'v' operator: Append curve using current point as first control point.
    pub fn curve_v(&mut self, x2: f64, y2: f64, x3: f64, y3: f64) {
        self.ensure_current_point();
        let p0 = self.current_point.unwrap_or(Point::ORIGIN);
        let p3 = Point::new(x3, y3);
        self.path.curve_to(p0, Point::new(x2, y2), p3);
        self.current_point = Some(p3);
    }

    /// PDF 'y' operator: Append curve using final point as second control point.
    pub fn curve_y(&mut self, x1: f64, y1: f64, x3: f64, y3: f64) {
        self.ensure_current_point();
        let p3 = Point::new(x3, y3);
        self.path.curve_to(Point::new(x1, y1), p3, p3);
        self.current_point = Some(p3);
    }

    /// PDF `h`: closes the current subpath (8.5.2.1).
    ///
    /// **A stream that closes a subpath it never opened is malformed, and used to abort
    /// the process.** `kurbo::BezPath::close_path` debug-asserts on an empty path, so
    /// `h` before any `m` panicked rather than being ignored — found in `samples/fugaku.pdf`
    /// by `crates/fepdf/tests/suite/parser_twin_test.rs`. A document defect is not a crash.
    ///
    /// The clause also says where the current point goes: to the start of the subpath
    /// being closed, not where the last segment ended. This tracked neither, and a
    /// comment in its place asked the question instead of answering it.
    pub fn close_path(&mut self) {
        if self.subpath_start.is_none() {
            return;
        }
        self.path.close_path();
        self.current_point = self.subpath_start;
    }

    /// PDF `re`: appends a closed rectangle as a complete subpath.
    pub fn rectangle(&mut self, x: f64, y: f64, w: f64, h: f64) {
        // PDF 're' operator: x y w h
        self.move_to(x, y);
        self.line_to(x + w, y);
        self.line_to(x + w, y + h);
        self.line_to(x, y + h);
        self.close_path();
    }

    /// Consumes the builder and yields the accumulated path.
    #[must_use]
    pub fn finish(self) -> BezPath {
        self.path
    }
}
