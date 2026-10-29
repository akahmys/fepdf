//! The host objects a document script runs against, and the run itself.

use boa_engine::context::HostHooks;
use boa_engine::context::time::FixedClock;
use boa_engine::property::Attribute;
use boa_engine::{Context, JsResult, JsValue, NativeFunction, Script, Source, js_string};
use boa_gc::{Finalize, Trace};
use fepdf::PdfDocument;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// What went wrong running a script.
///
/// A typed error and not a `String` (RR-15 Rule 11): a caller distinguishes "the document
/// asked for something this engine does not provide" from "the script threw", and only
/// the first is a statement about the engine.
#[derive(Debug, thiserror::Error)]
pub enum ScriptError {
    /// The script did not parse or did not run to completion.
    #[error("the script did not complete: {0}")]
    DidNotComplete(String),
    /// A host object could not be installed, which is this engine's fault rather than
    /// the document's.
    #[error("the host environment could not be built: {0}")]
    HostUnavailable(String),
}

/// The host properties a script can observe, supplied rather than read from the machine.
///
/// `new Date()`, `Math.random` and `app.viewerVersion` decide output, and RR-15's
/// determinism rules bind anything that does. Injecting them makes the same document
/// produce the same result twice.
///
/// **This is not tidiness.** Measured on the corpus: Adobe's stock file-attachment script
/// branches on `app.viewerVersion`, and at 7 it does nothing while at 6 it reaches
/// `syncAnnotScan` and fails. The injected value decides whether a script completes.
///
/// **All three are wired. Two of them were not, for as long as this struct existed**, and
/// the sentence above was written as though they had been — `ROADMAP.md` carried the gap
/// while this paragraph denied it. Measured with `now_ms` at `1577836800000`,
/// `new Date().getTime()` answered `1787477586267`, the wall clock, and `Math.random`
/// gave a different number every run.
///
/// What let it last is worth more than the fix:
/// `the_same_environment_gives_the_same_answer_twice` asserted that two runs agree, and
/// read only `app.viewerVersion` — the field that worked. Two runs of the wall clock also
/// agree, to the millisecond. The test asserts the value *handed in* now, which is the
/// claim the struct actually makes.
#[derive(Debug, Clone)]
pub struct ScriptEnvironment {
    /// Milliseconds since the Unix epoch, for `new Date()` and `Date.now()`.
    ///
    /// `u64` and not the `f64` ECMAScript uses: boa's clock counts forward from the
    /// epoch and cannot hold an instant before it, so an `f64` would be cast at the
    /// boundary and a negative one would arrive as some other time. The value this
    /// engine cannot honour is refused by the type rather than clamped in silence.
    pub now_ms: u64,
    /// Seed for `Math.random`.
    pub seed: u64,
    /// What `app.viewerVersion` reports.
    pub viewer_version: f64,
}

impl Default for ScriptEnvironment {
    fn default() -> Self {
        // A fixed instant rather than the clock: two runs of the same document agree.
        // 2020-01-01T00:00:00Z, chosen because it is the year ISO 32000-2 was published
        // and because any constant is better than one that moves.
        Self { now_ms: 1_577_836_800_000, seed: 0, viewer_version: 7.0 }
    }
}

/// The document, reachable from a boa capture.
///
/// `Rc<RefCell<…>>` is not a workaround for the borrow checker; it is the only shape
/// boa's capture API admits. See the crate documentation.
#[derive(Trace, Finalize, Clone)]
pub struct DocumentHandle {
    #[unsafe_ignore_trace]
    inner: Rc<RefCell<PdfDocument>>,
}

impl DocumentHandle {
    /// Wraps a document so a script can reach it.
    #[must_use]
    pub fn new(document: PdfDocument) -> Self {
        Self { inner: Rc::new(RefCell::new(document)) }
    }

    /// Borrows the document for a query.
    ///
    /// Reads go through the facade's existing queries — there is no third path
    /// (ADR-0025). A script asking `this.numPages` is asking what `page_count` answers.
    pub fn with<T>(&self, f: impl FnOnce(&PdfDocument) -> T) -> T {
        f(&self.inner.borrow())
    }

    /// Borrows the document to apply an `Operation`.
    ///
    /// The document is **not** handed back by value: `#[derive(Finalize)]` gives this
    /// type a `Drop`, so it cannot be moved out of, and a caller keeps its own handle
    /// rather than extracting one. Saving is a query on the document like any other.
    pub fn with_mut<T>(&self, f: impl FnOnce(&mut PdfDocument) -> T) -> T {
        f(&mut self.inner.borrow_mut())
    }
}

/// What a run left behind.
#[derive(Debug, Default, Clone)]
pub struct ScriptOutcome {
    /// Every `app.alert` the script raised, in order.
    pub alerts: Vec<String>,
}

/// How many iterations one loop in one call may make (AE-8d).
///
/// boa's default is `u64::MAX`, no limit. It counts per call frame, so it does not bound
/// a script on its own — [`SLICES`] does that — but it is what stops a loop inside a
/// function a builtin calls back, which runs outside the budget.
const LOOP_LIMIT: u64 = 1_000_000;

/// The cost boa runs between yields, and how many yields a script is given (AE-8d).
///
/// A document's script is the document's, and a document can be anyone's. boa counts a
/// cost for every instruction and yields each time `SLICE` of it has run; after `SLICES`
/// yields the script is abandoned. The bound is in instructions, not seconds, so the same
/// script stops at the same place on every machine (RR-15's determinism rules).
const SLICE: u32 = 10_000;
const SLICES: u32 = 10_000;

/// `source` as the body of a method of the Doc, called, so `this` is the document.
///
/// **A method call and not `Function.prototype.call`.** `.call` is a builtin, and boa
/// runs whatever a builtin calls outside the budget [`evaluate_bounded`] counts, so the
/// script ran unbudgeted inside it: measured, a branching recursion ran on past a minute
/// with the budget in place, and stopped within it once called this way.
fn as_method_of_the_document(source: &str) -> String {
    format!(
        "__fepdf_doc__.__fepdf_run__ = function () {{\n{source}\n}};\n__fepdf_doc__.__fepdf_run__();"
    )
}

/// Evaluates `source` in `context`, abandoning it once it has run its budget.
///
/// # Errors
/// [`ScriptError::DidNotComplete`] when the script throws, will not parse, reaches a
/// runtime limit, or runs past its budget.
fn evaluate_bounded(context: &mut Context, source: &str) -> Result<JsValue, ScriptError> {
    use std::future::Future as _;
    use std::task::Poll;
    let script = Script::parse(Source::from_bytes(source.as_bytes()), None, context)
        .map_err(|e| ScriptError::DidNotComplete(e.to_string()))?;
    let mut run = std::pin::pin!(script.evaluate_async_with_budget(context, SLICE));
    let mut poll = std::task::Context::from_waker(std::task::Waker::noop());
    for _ in 0..SLICES {
        if let Poll::Ready(done) = run.as_mut().poll(&mut poll) {
            return done.map_err(|e| ScriptError::DidNotComplete(e.to_string()));
        }
    }
    Err(ScriptError::DidNotComplete(format!(
        "the script ran past its limit of {} instruction costs",
        u64::from(SLICE) * u64::from(SLICES)
    )))
}

/// Runs document scripts against a document.
pub struct ScriptHost {
    handle: DocumentHandle,
    environment: ScriptEnvironment,
    outcome: Rc<RefCell<ScriptOutcome>>,
}

impl ScriptHost {
    /// Prepares a host for a document.
    #[must_use]
    pub fn new(handle: DocumentHandle, environment: ScriptEnvironment) -> Self {
        Self { handle, environment, outcome: Rc::new(RefCell::new(ScriptOutcome::default())) }
    }

    /// Runs one script and reports what it did.
    ///
    /// # Errors
    /// [`ScriptError::DidNotComplete`] when the script throws or will not parse, which
    /// includes reaching an Acrobat global this engine does not provide.
    pub fn run(&self, source: &str) -> Result<ScriptOutcome, ScriptError> {
        let mut context = self.context()?;
        self.install_helpers(&mut context)?;
        // The script runs as the body of a function called on the Doc, so `this` is the
        // document. **A global property named `this` does not work**: in a non-strict
        // script `this` *is* `globalThis`, so the identifier never reaches a property
        // called "this" and every `this.x` reads `undefined`. Measured — the first
        // version of this crate did exactly that and `this.numPages` came back undefined.
        //
        // What it costs: a top-level `var` or `function` in the script becomes
        // function-scoped rather than global, so a document-level script cannot define a
        // helper for a *later* script this way. Nothing here runs two scripts yet; when
        // something does, this is the line to revisit.
        let wrapped = as_method_of_the_document(source);
        evaluate_bounded(&mut context, &wrapped)?;
        Ok(self.outcome.borrow().clone())
    }

    /// Runs a field's `/AA /C` script and reports the value it produced.
    ///
    /// A calculation does not *return* a value: it writes `event.value`, which the host
    /// supplies (12.6.3). `current` seeds it, so a script that leaves it alone produces
    /// what was already there rather than `undefined`.
    ///
    /// `Ok(None)` means the script ran and set nothing, which is a legitimate outcome —
    /// a calculation guarded by a condition that was false.
    ///
    /// # Errors
    /// [`ScriptError::DidNotComplete`] when the script throws or reaches something this
    /// engine does not provide.
    pub fn run_calculation(
        &self,
        source: &str,
        current: Option<&str>,
    ) -> Result<Option<String>, ScriptError> {
        let mut context = self.context()?;
        self.install_event(&mut context, current)?;
        self.install_helpers(&mut context)?;
        let wrapped = as_method_of_the_document(source);
        evaluate_bounded(&mut context, &wrapped)?;
        let produced = context
            .eval(Source::from_bytes(b"String(event.value)"))
            .map_err(|e| ScriptError::DidNotComplete(e.to_string()))?;
        let text = produced
            .to_string(&mut context)
            .map_err(|e| ScriptError::DidNotComplete(e.to_string()))?
            .to_std_string_escaped();
        if text == "undefined" { Ok(None) } else { Ok(Some(text)) }
    }

    /// A context whose clock, time zone and random sequence come from the environment.
    ///
    /// Built rather than `Context::default()`, because two of the three things RR-15's
    /// determinism rules bind here are decided *before* a global is installed.
    /// `Date.now()` and `new Date()` read boa's clock, and the default one is
    /// `SystemTime::now`; every `getHours`, `getDate` and `toString` then shifts by
    /// boa's default time-zone hook, which asks the machine for its local offset. UTC is
    /// the offset a PDF's own date strings are read at when they carry no relationship
    /// to UT (7.9.4.2), so it is the one already assumed elsewhere in this engine.
    fn context(&self) -> Result<Context, ScriptError> {
        let mut context = Context::builder()
            .clock(Rc::new(FixedClock::from_millis(self.environment.now_ms)))
            .host_hooks(Rc::new(UtcHost))
            .build()
            .map_err(|e| ScriptError::HostUnavailable(e.to_string()))?;
        context.runtime_limits_mut().set_loop_iteration_limit(LOOP_LIMIT);
        self.install_app(&mut context)?;
        self.install_doc(&mut context)?;
        self.install_random(&mut context)?;
        crate::locale::install(&self.handle, &mut context)?;
        Ok(context)
    }

    /// `Math.random`, replaced by a sequence the environment's seed decides.
    ///
    /// The property is overwritten rather than the builtin deleted: a script calling
    /// `Math.random` must still receive a number — 12.6 says nothing about which one —
    /// and what RR-15 requires is that it be the same number on the second run.
    fn install_random(&self, context: &mut Context) -> Result<(), ScriptError> {
        let native = NativeFunction::from_copy_closure_with_captures(
            |_t: &JsValue,
             _a: &[JsValue],
             state: &RandomState,
             _ctx: &mut Context|
             -> JsResult<JsValue> { Ok(JsValue::from(state.draw())) },
            RandomState(Rc::new(Cell::new(self.environment.seed))),
        );
        let function = native.to_js_function(context.realm());
        let global = context.global_object();
        let math = global
            .get(js_string!("Math"), context)
            .map_err(|e| ScriptError::HostUnavailable(e.to_string()))?;
        let math = math
            .as_object()
            .ok_or_else(|| ScriptError::HostUnavailable("Math is not an object".to_string()))?;
        // `true`: a failure to install is this engine's fault and is raised, not dropped.
        math.set(js_string!("random"), function, true, context)
            .map(|_| ())
            .map_err(|e| ScriptError::HostUnavailable(e.to_string()))
    }

    /// Adobe's `AF*` helpers, loaded into this context.
    ///
    /// **Per context, not once at startup.** A script may redefine a helper — defining
    /// functions is what scripts do — and in a shared context the redefinition reaches
    /// the next document. Measured: one context, a document that redefines
    /// `AFSimple_Calculate`, and the next document computes 999.
    fn install_helpers(&self, context: &mut Context) -> Result<(), ScriptError> {
        context
            .eval(Source::from_bytes(crate::AFORM_JS.as_bytes()))
            .map(|_| ())
            .map_err(|e| ScriptError::HostUnavailable(format!("aform.js: {e}")))
    }

    /// `event`: what a field action reads and writes (12.6.3, Table 199).
    fn install_event(
        &self,
        context: &mut Context,
        current: Option<&str>,
    ) -> Result<(), ScriptError> {
        let seed = current.unwrap_or("");
        let event = boa_engine::object::ObjectInitializer::new(context)
            .property(js_string!("value"), js_string!(seed), Attribute::all())
            .property(js_string!("willCommit"), true, Attribute::all())
            .build();
        context
            .register_global_property(js_string!("event"), event, Attribute::all())
            .map_err(|e| ScriptError::HostUnavailable(e.to_string()))
    }

    /// `app`: the viewer. Its properties are injected, never read from the machine.
    fn install_app(&self, context: &mut Context) -> Result<(), ScriptError> {
        let alerts = Rc::clone(&self.outcome);
        let alert = NativeFunction::from_copy_closure_with_captures(
            |_t: &JsValue,
             args: &[JsValue],
             sink: &AlertSink,
             ctx: &mut Context|
             -> JsResult<JsValue> {
                let text = args.first().cloned().unwrap_or_default().to_string(ctx)?;
                sink.0.borrow_mut().alerts.push(text.to_std_string_escaped());
                Ok(JsValue::undefined())
            },
            AlertSink(alerts),
        );
        let app = boa_engine::object::ObjectInitializer::new(context)
            .function(alert, js_string!("alert"), 1)
            .property(
                js_string!("viewerVersion"),
                self.environment.viewer_version,
                Attribute::all(),
            )
            .property(js_string!("viewerVariation"), js_string!("Full"), Attribute::all())
            .build();
        context
            .register_global_property(js_string!("app"), app, Attribute::all())
            .map_err(|e| ScriptError::HostUnavailable(e.to_string()))
    }

    /// `this.getField(name)`: the field object a calculation reads and writes.
    ///
    /// `value` is an **accessor**, not a data property. A plain property would accept
    /// `getField("x").value = 3` and drop it — the caller told it worked and nothing
    /// changed, which is the shape `fepdf-wasm::render_page` was just fixed out of. The
    /// setter applies `SetFormFieldValue`, so a write from a script goes through the same
    /// vocabulary a CLI write does and there is no third path (ADR-0025).
    fn field_accessor(&self) -> NativeFunction {
        NativeFunction::from_copy_closure_with_captures(
            |_t: &JsValue,
             args: &[JsValue],
             h: &DocumentHandle,
             ctx: &mut Context|
             -> JsResult<JsValue> {
                let name = args.first().cloned().unwrap_or_default().to_string(ctx)?;
                let name = name.to_std_string_escaped();
                let current = h.with(|doc| fepdf::field_value(doc.inner(), &name));
                let Some(current) = current else {
                    // A field the form does not have. `null` is what Acrobat answers, and
                    // a script testing for it is the ordinary way to be defensive.
                    return Ok(JsValue::null());
                };
                // The caller's realm, not a fresh one: a function built in another
                // realm is a different object graph and belongs to nobody.
                let realm = ctx.realm().clone();
                let getter = read_field(current, &realm);
                let setter = write_field(h.clone(), name, &realm);
                let object = boa_engine::object::ObjectInitializer::new(ctx)
                    .accessor(js_string!("value"), Some(getter), Some(setter), Attribute::all())
                    .build();
                Ok(object.into())
            },
            self.handle.clone(),
        )
    }

    /// The document object a script sees as `this` (12.6.4.16).
    ///
    /// Registered under an internal name and bound as `this` by [`ScriptHost::run`],
    /// because `this` is not a name that can be registered.
    fn install_doc(&self, context: &mut Context) -> Result<(), ScriptError> {
        let pages = self.handle.with(|doc| doc.page_count().unwrap_or(0));
        let numeric = u32::try_from(pages).map_or(0.0, f64::from);
        let get_field = self.field_accessor();
        let doc = boa_engine::object::ObjectInitializer::new(context)
            .function(get_field, js_string!("getField"), 1)
            .property(js_string!("numPages"), numeric, Attribute::all())
            .property(js_string!("external"), false, Attribute::all())
            .property(js_string!("dataObjects"), JsValue::null(), Attribute::all())
            .build();
        context
            .register_global_property(js_string!("__fepdf_doc__"), doc, Attribute::all())
            .map_err(|e| ScriptError::HostUnavailable(e.to_string()))
    }
}

/// The host hooks, which exist for one method.
///
/// boa's default `local_timezone_offset_seconds` asks the machine, so the same document
/// read in Tokyo and in Berlin gives a calculation a different `getDate()`. Nothing else
/// on the trait is overridden.
struct UtcHost;

impl HostHooks for UtcHost {
    fn local_timezone_offset_seconds(&self, _unix_time_seconds: i64) -> i32 {
        0
    }
}

/// The `Math.random` sequence, captured for the closure.
///
/// SplitMix64, which is five lines and no dependency. The requirement is that the
/// sequence repeat for a given seed, not that it be unguessable: a document script is
/// not a place where a nonce would be safe to generate whatever the algorithm.
#[derive(Trace, Finalize, Clone)]
struct RandomState(#[unsafe_ignore_trace] Rc<Cell<u64>>);

impl RandomState {
    /// The next value in `[0, 1)`, which is what `Math.random` is specified to return.
    ///
    /// Thirty-two bits of it, taken from the high half and divided by 2^32. An f64 holds
    /// 53 bits exactly and the generator produces 64, so the wider draw would need a cast
    /// that loses precision; a narrower one that is exact says what it does.
    fn draw(&self) -> f64 {
        let mut z = self.0.get().wrapping_add(0x9E37_79B9_7F4A_7C15);
        self.0.set(z);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let bits = u32::try_from(z >> 32).unwrap_or(0);
        f64::from(bits) / 4_294_967_296.0_f64
    }
}

/// Where `app.alert` accumulates. A named type because boa's captures must implement
/// `Trace`, and a bare `Rc<RefCell<…>>` does not.
#[derive(Trace, Finalize, Clone)]
struct AlertSink(#[unsafe_ignore_trace] Rc<RefCell<ScriptOutcome>>);

/// The getter half of a field's `value`: what the document says now.
fn read_field(
    current: String,
    realm: &boa_engine::realm::Realm,
) -> boa_engine::object::builtins::JsFunction {
    let value = FieldValue(current);
    let native = NativeFunction::from_copy_closure_with_captures(
        |_t: &JsValue, _a: &[JsValue], v: &FieldValue, _ctx: &mut Context| -> JsResult<JsValue> {
            Ok(js_string!(v.0.as_str()).into())
        },
        value,
    );
    native.to_js_function(realm)
}

/// The setter half: a write from a script is an `Operation`, like every other write.
fn write_field(
    handle: DocumentHandle,
    name: String,
    realm: &boa_engine::realm::Realm,
) -> boa_engine::object::builtins::JsFunction {
    let target = FieldTarget { handle, name };
    let native = NativeFunction::from_copy_closure_with_captures(
        |_t: &JsValue,
         args: &[JsValue],
         target: &FieldTarget,
         ctx: &mut Context|
         -> JsResult<JsValue> {
            let text = args.first().cloned().unwrap_or_default().to_string(ctx)?;
            let text = text.to_std_string_escaped();
            // The failure is raised into the script rather than dropped. A setter that
            // swallows it tells the caller the write happened and leaves the old value —
            // the same shape `fepdf-wasm::render_page` was fixed out of this week.
            target
                .handle
                .with_mut(|doc| {
                    doc.apply(fepdf::Operation::SetFormFieldValue(fepdf::FormFieldSpec {
                        name: target.name.clone(),
                        value: fepdf::FormValue::Text(text),
                    }))
                })
                .map_err(|e| {
                    boa_engine::JsError::from_opaque(
                        js_string!(format!("setting {} failed: {e:?}", target.name).as_str())
                            .into(),
                    )
                })?;
            Ok(JsValue::undefined())
        },
        target,
    );
    native.to_js_function(realm)
}

/// A field's text, captured for the getter.
#[derive(Trace, Finalize, Clone)]
struct FieldValue(#[unsafe_ignore_trace] String);

/// Which field a setter writes to.
#[derive(Trace, Finalize, Clone)]
struct FieldTarget {
    handle: DocumentHandle,
    #[unsafe_ignore_trace]
    name: String,
}
