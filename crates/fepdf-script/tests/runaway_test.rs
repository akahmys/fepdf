//! A document's script runs to a bound (ROADMAP AE-8d).
//!
//! A calculation script is the document's, and a document can be anyone's. boa bounds the
//! depth of recursion by default and nothing else: its loop limit defaults to `u64::MAX`,
//! and even set, it counts per call frame, so a loop that calls a function, or a
//! recursion that branches, is bounded by neither. Each script here ran past a minute
//! before `host.rs` bounded it (measured 2026-10-29).
//!
//! **Not held: a recursion through a builtin's callback.** boa runs what `forEach`, a
//! getter or `valueOf` calls outside the budget, and has no other way to stop a run, so
//! `[0, 0].forEach(function () { g(n - 1); })` still runs on. ROADMAP AE-8f carries it.

use fepdf::PdfDocument;
use fepdf_fixtures::{FormField, acroform};
use fepdf_script::{DocumentHandle, ScriptEnvironment, ScriptError, run_calculations};
use std::sync::mpsc::channel;
use std::time::Duration;

/// Runs a form whose one calculation is `script`, and answers what the run returned, or
/// `None` when it had not returned after a minute.
fn run(script: &'static str) -> Option<Result<(), String>> {
    let (send, receive) = channel();
    std::thread::spawn(move || {
        let form = acroform(&[FormField::new("x", "0").calculating(script)], &[0]);
        let handle =
            DocumentHandle::new(PdfDocument::open(form.into()).expect("the fixture opens"));
        let outcome =
            run_calculations(&handle, &ScriptEnvironment::default()).map(|_| ()).map_err(|why| {
                match why {
                    ScriptError::DidNotComplete(said) | ScriptError::HostUnavailable(said) => said,
                }
            });
        let _ = send.send(outcome);
    });
    receive.recv_timeout(Duration::from_secs(60)).ok()
}

fn assert_stopped(script: &'static str) {
    let outcome = run(script).unwrap_or_else(|| panic!("still running after a minute: {script}"));
    let why = outcome.expect_err("a script that cannot finish is reported as not completing");
    assert!(why.contains("limit"), "stopped, and says by what: {why}");
}

#[test]
fn a_loop_that_never_ends_is_stopped() {
    assert_stopped(r"while \(true\) {}");
}

#[test]
fn a_loop_calling_a_function_is_stopped() {
    assert_stopped(r"function f\(\) { return 1; } for \(;;\) { f\(\); }");
}

#[test]
fn a_recursion_that_branches_is_stopped() {
    assert_stopped(r"function f\(n\) { if \(n > 0\) { f\(n - 1\); f\(n - 1\); } } f\(64\);");
}

#[test]
fn an_ordinary_calculation_still_completes() {
    let outcome = run(r"var t = 0; for \(var i = 0; i < 10000; i++\) { t += i; } event.value = t;");
    assert_eq!(outcome, Some(Ok(())), "a bounded loop of ordinary size runs");
}
