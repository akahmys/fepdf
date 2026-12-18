//! A form's values as FDF (12.7.8.3.2) and XFDF (ISO 19444-1 6.3) carry them: what both
//! files' syntax reads into and writes from (ROADMAP AA-3b, [ADR-0125]).
//!
//! **Only the values are here.** Taking them out of a document and putting them into one
//! is an operation, `fepdf_ops`' `form_data`; the syntax of each file is in [`crate::fdf`]
//! and [`crate::xfdf`].
//!
//! [ADR-0125]: ../../../docs/adr/0125-form-values-come-in-by-name-and-make-no-field.md

/// A value as a file gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Given {
    /// A text string: a text or choice field's value.
    Text(String),
    /// A name: a button's state.
    Name(String),
    /// Several: a choice field with more than one chosen.
    Several(Vec<String>),
}

/// Flags an FDF field changes (Table 249): `/Ff` replaced, or bits set and cleared; the
/// same for its widgets' `/F`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Flags {
    /// `/Ff`: the field's flags, replaced whole.
    pub ff: Option<i64>,
    /// `/SetFf`: bits set in the field's flags.
    pub set_ff: Option<i64>,
    /// `/ClrFf`: bits cleared in the field's flags.
    pub clr_ff: Option<i64>,
    /// `/F`: its widgets' flags, replaced whole.
    pub f: Option<i64>,
    /// `/SetF`: bits set in its widgets' flags.
    pub set_f: Option<i64>,
    /// `/ClrF`: bits cleared in its widgets' flags.
    pub clr_f: Option<i64>,
}

/// One field of a file, by its fully qualified name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Incoming {
    /// Its fully qualified name.
    pub name: String,
    /// Its value, where it gives one.
    pub value: Option<Given>,
    /// The flags it changes.
    pub flags: Flags,
    /// Entries of the file's field this does not import: its appearances, options,
    /// actions and rich text.
    pub unread: Vec<String>,
}

/// One terminal field of a document, for a file: its name's parts, and its value.
pub struct Outgoing {
    /// Its fully qualified name, split at each full stop.
    pub parts: Vec<String>,
    /// Its value, where it has one.
    pub value: Option<Given>,
}

/// A field of a file being written: its partial name, its value, and its kids.
pub struct FieldNode {
    /// Its partial name, `/T`.
    pub name: String,
    /// Its value, where it has one.
    pub value: Option<Given>,
    /// The fields under it.
    pub kids: Vec<Self>,
}

/// `values` as a field tree: each under the fields its name's earlier parts name.
pub fn tree(values: Vec<Outgoing>) -> Vec<FieldNode> {
    let mut roots = Vec::new();
    for field in values {
        insert(&mut roots, &field.parts, field.value);
    }
    roots
}

fn insert(nodes: &mut Vec<FieldNode>, parts: &[String], value: Option<Given>) {
    let Some((first, rest)) = parts.split_first() else { return };
    let at = match nodes.iter().position(|n| n.name == *first) {
        Some(at) => at,
        None => {
            nodes.push(FieldNode { name: first.clone(), value: None, kids: Vec::new() });
            nodes.len() - 1
        }
    };
    if let Some(node) = nodes.get_mut(at) {
        if rest.is_empty() {
            node.value = value;
        } else {
            insert(&mut node.kids, rest, value);
        }
    }
}
