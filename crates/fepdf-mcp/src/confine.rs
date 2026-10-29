//! Where a tool call may read and write (ROADMAP AE-8a).
//!
//! **A tool's arguments come from a model, and a model reads documents.** Text in a PDF
//! addressed to the client can ask it to save over a file, or to embed a private one into
//! a document it then hands back. So every path a call names is checked here, at the one
//! place a call enters the server, before any tool runs: it must lie under one of the
//! roots the server was started with, and an output that already exists is refused unless
//! the server was started with `--overwrite`.
//!
//! **Paths are found by name**, not by tool: an argument whose key ends in `path` or
//! `paths`, begins `path_`, or is `files`, at any depth. Checking at the entry point rather
//! than in each of seventy tools means a tool added later is held without anyone
//! remembering to; `tool_surface_test.rs` holds every tool's path arguments to these
//! names, and `stdio_test.rs` drives the check through the binary a client starts.

use crate::McpError;
use serde_json::{Map, Value};
use std::path::{Component, Path, PathBuf};

/// The directories a call may reach, and whether an existing output may be replaced.
#[derive(Debug, Clone)]
pub struct Roots {
    roots: Vec<PathBuf>,
    overwrite: bool,
}

impl Roots {
    /// The roots named by `--root DIR` (repeatable) among `args`, or the working directory
    /// when none is; `--overwrite` lets an output replace an existing file.
    ///
    /// # Errors
    /// When a root does not exist, or the working directory cannot be read.
    pub fn from_args(args: &[String]) -> Result<Self, String> {
        let mut named = Vec::new();
        let mut overwrite = false;
        let mut rest = args.iter();
        while let Some(arg) = rest.next() {
            match arg.as_str() {
                "--root" => {
                    let dir = rest.next().ok_or("--root needs a directory")?;
                    named.push(PathBuf::from(dir));
                }
                "--overwrite" => overwrite = true,
                other => {
                    return Err(format!("unknown argument {other:?}: --root DIR, --overwrite"));
                }
            }
        }
        if named.is_empty() {
            named.push(std::env::current_dir().map_err(|e| format!("the working directory: {e}"))?);
        }
        let roots = named
            .into_iter()
            .map(|dir| dir.canonicalize().map_err(|e| format!("root {}: {e}", dir.display())))
            .collect::<Result<_, _>>()?;
        Ok(Self { roots, overwrite })
    }

    /// The working directory alone, without replacing existing outputs.
    ///
    /// # Errors
    /// When the working directory cannot be read.
    pub fn working_directory() -> Result<Self, String> {
        Self::from_args(&[])
    }

    /// Checks every path among a call's `arguments`.
    ///
    /// # Errors
    /// The first path outside every root, or an existing output this server may not replace.
    pub fn check(&self, arguments: &Map<String, Value>) -> Result<(), McpError> {
        let mut pending: Vec<(&str, &Value)> =
            arguments.iter().map(|(k, v)| (k.as_str(), v)).collect();
        while let Some((key, value)) = pending.pop() {
            match value {
                Value::Object(inner) => pending.extend(inner.iter().map(|(k, v)| (k.as_str(), v))),
                Value::Array(items) if is_path_key(key) => {
                    for item in items {
                        if let Value::String(path) = item {
                            self.check_path(key, path)?;
                        }
                    }
                }
                Value::Array(items) => pending.extend(items.iter().map(|v| (key, v))),
                Value::String(path) if is_path_key(key) => self.check_path(key, path)?,
                Value::String(_) | Value::Null | Value::Bool(_) | Value::Number(_) => {}
            }
        }
        Ok(())
    }

    /// Checks one `path`, given as the argument `key`.
    ///
    /// # Errors
    /// When `path` lies outside every root, or is an existing output this server may not
    /// replace.
    pub fn check_path(&self, key: &str, path: &str) -> Result<(), McpError> {
        let resolved = resolve(Path::new(path))
            .ok_or_else(|| McpError::Other(format!("{key} {path:?} cannot be resolved")))?;
        if !self.roots.iter().any(|root| resolved.starts_with(root)) {
            return Err(McpError::Other(format!(
                "{key} {path:?} is outside the directories this server may reach: {self}"
            )));
        }
        if key == "output_path" && !self.overwrite && resolved.exists() {
            return Err(McpError::Other(format!(
                "{key} {path:?} exists, and this server was not started with --overwrite"
            )));
        }
        Ok(())
    }
}

impl std::fmt::Display for Roots {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let names: Vec<String> = self.roots.iter().map(|r| r.display().to_string()).collect();
        write!(f, "{}", names.join(", "))?;
        if self.overwrite {
            write!(f, " (replacing existing outputs)")?;
        }
        Ok(())
    }
}

/// Whether an argument named `key` holds a path.
#[must_use]
pub fn is_path_key(key: &str) -> bool {
    key.ends_with("path") || key.ends_with("paths") || key.starts_with("path_") || key == "files"
}

/// `path` made absolute with every symbolic link resolved, as far as the file system
/// holds it; the part that does not exist yet is appended as written, with `..` refused.
fn resolve(path: &Path) -> Option<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().ok()?.join(path)
    };
    let mut existing = absolute.as_path();
    let mut missing: Vec<&std::ffi::OsStr> = Vec::new();
    loop {
        if let Ok(real) = existing.canonicalize() {
            let mut out = real;
            for part in missing.iter().rev() {
                out.push(part);
            }
            return Some(out);
        }
        let name = existing.file_name()?;
        if Path::new(name).components().any(|c| matches!(c, Component::ParentDir)) {
            return None;
        }
        missing.push(name);
        existing = existing.parent()?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A root of its own, and a sibling outside it, under the target's scratch space.
    fn scratch(name: &str) -> (PathBuf, PathBuf) {
        let base =
            std::env::temp_dir().join(format!("fepdf_confine_{}_{name}", std::process::id()));
        let (root, outside) = (base.join("root"), base.join("outside"));
        for dir in [&root, &outside] {
            std::fs::create_dir_all(dir).expect("a scratch directory");
        }
        (root, outside)
    }

    fn roots(root: &Path, overwrite: bool) -> Roots {
        let mut args = vec!["--root".to_owned(), root.display().to_string()];
        if overwrite {
            args.push("--overwrite".to_owned());
        }
        Roots::from_args(&args).expect("the root exists")
    }

    fn call(value: Value) -> Map<String, Value> {
        let Value::Object(map) = value else { return Map::new() };
        map
    }

    #[test]
    fn a_path_under_the_root_passes_and_one_outside_is_refused() {
        let (root, outside) = scratch("inside_outside");
        let r = roots(&root, false);
        let inside = root.join("in.pdf").display().to_string();
        let away = outside.join("in.pdf").display().to_string();
        assert!(r.check(&call(json!({"input_path": inside}))).is_ok());
        assert!(r.check(&call(json!({"input_path": away}))).is_err());
    }

    #[test]
    fn a_path_is_found_by_its_name_at_any_depth_and_in_a_list() {
        let (root, outside) = scratch("depth");
        let r = roots(&root, false);
        let away = outside.join("key.pem").display().to_string();
        for args in [
            json!({"certificate_paths": [away]}),
            json!({"files": [away]}),
            json!({"spec": {"nested": [{"image_path": away}]}}),
            json!({"payload_file_path": away}),
            json!({"path_b": away}),
        ] {
            assert!(r.check(&call(args.clone())).is_err(), "{args}");
        }
        assert!(r.check(&call(json!({"text": away}))).is_ok(), "text is not a path");
    }

    #[test]
    fn climbing_out_through_dot_dot_or_a_link_is_refused() {
        let (root, outside) = scratch("climb");
        let r = roots(&root, false);
        let up = root.join("..").join("outside").join("x.pdf").display().to_string();
        assert!(r.check(&call(json!({"input_path": up}))).is_err());
        let unborn = root.join("new").join("..").join("..").join("y.pdf").display().to_string();
        assert!(r.check(&call(json!({"output_path": unborn}))).is_err());
        #[cfg(unix)]
        {
            let link = root.join("link");
            if !link.exists() {
                std::os::unix::fs::symlink(&outside, &link).expect("a link");
            }
            let through = link.join("z.pdf").display().to_string();
            assert!(r.check(&call(json!({"input_path": through}))).is_err());
        }
    }

    #[test]
    fn an_existing_output_is_refused_unless_overwriting_was_allowed() {
        let (root, _) = scratch("overwrite");
        let existing = root.join("out.pdf");
        std::fs::write(&existing, b"%PDF").expect("written");
        let args = call(json!({"output_path": existing.display().to_string()}));
        assert!(roots(&root, false).check(&args).is_err());
        assert!(roots(&root, true).check(&args).is_ok());
        let fresh = call(json!({"output_path": root.join("fresh.pdf").display().to_string()}));
        assert!(roots(&root, false).check(&fresh).is_ok());
    }
}
