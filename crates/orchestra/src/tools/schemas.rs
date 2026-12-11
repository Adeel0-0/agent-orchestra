//! The JSON schemas of the tools, sent to tool-capable models (Go:
//! `internal/tools/schemas.go`).

use std::collections::BTreeMap;

use crate::gojson::Value;

/// The public JSON schemas of the seven tools, in Go's order (Go: `Schemas`). Objects
/// are sorted by key, as Go's encoder writes its maps. Each call returns a fresh copy.
pub fn schemas() -> Vec<Value> {
    let mut read_file = tool(
        "read_file",
        "Read a UTF-8 file (up to 1 MiB; output capped).",
        &[("path", "Project-relative path")],
        &["path"],
    );
    // Numeric tool inputs must stay numeric through the API schema and approval card.
    add_property(
        &mut read_file,
        "offset",
        object([
            ("type", text("integer")),
            ("minimum", Value::Number(0.0)),
            (
                "description",
                text("Zero-based starting line index (default 0)"),
            ),
        ]),
    );
    add_property(
        &mut read_file,
        "limit",
        object([
            ("type", text("integer")),
            ("minimum", Value::Number(1.0)),
            ("maximum", Value::Number(2000.0)),
            (
                "description",
                text(
                    "Maximum lines to read (default 200); output reports next offset and \
                     remaining lines",
                ),
            ),
        ]),
    );
    let mut run = tool(
        "run_command",
        "Run an approved shell command in the project; timeout up to 600 seconds, capped \
         output. Secret-suffix environment variables are removed. Normal OS access; no \
         sandbox.",
        &[("command", "PowerShell on Windows, /bin/sh elsewhere")],
        &["command"],
    );
    add_property(
        &mut run,
        "timeout",
        object([
            ("type", text("number")),
            ("exclusiveMinimum", Value::Number(0.0)),
            ("maximum", Value::Number(600.0)),
            (
                "description",
                text("Command deadline in seconds, default 30, maximum 600"),
            ),
        ]),
    );
    vec![
        read_file,
        tool(
            "list_dir",
            "List one directory, at most 1000 entries.",
            &[("path", "Directory, default project root")],
            &[],
        ),
        tool(
            "glob",
            "Find files using a relative glob; ignores common generated directories.",
            &[
                ("pattern", "Glob, e.g. **/*.py"),
                ("path", "Starting directory, default project root"),
            ],
            &["pattern"],
        ),
        tool(
            "grep",
            "Search UTF-8 files for literal text (not regex), output path:line:text.",
            &[
                ("pattern", "Literal text"),
                ("path", "File or directory, default project root"),
            ],
            &["pattern"],
        ),
        tool(
            "write_file",
            "Create or overwrite a UTF-8 file; creates parent directories.",
            &[
                ("path", "Project-relative path"),
                ("content", "Full file content"),
            ],
            &["path", "content"],
        ),
        tool(
            "edit_file",
            "Replace exactly one non-empty matching string; fails without changing \
             ambiguous matches.",
            &[
                ("path", "Project-relative path"),
                ("old", "Exact unique text"),
                ("new", "Replacement text"),
            ],
            &["path", "old", "new"],
        ),
        run,
    ]
}

fn text(s: &str) -> Value {
    Value::String(s.to_owned())
}

fn object<const N: usize>(members: [(&str, Value); N]) -> Value {
    Value::Object(
        members
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect(),
    )
}

/// Go's `tool`: string properties, the required names, and no other properties.
fn tool(name: &str, description: &str, properties: &[(&str, &str)], required: &[&str]) -> Value {
    let props: BTreeMap<String, Value> = properties
        .iter()
        .map(|(k, d)| {
            (
                (*k).to_owned(),
                object([("type", text("string")), ("description", text(d))]),
            )
        })
        .collect();
    let parameters = object([
        ("type", text("object")),
        ("properties", Value::Object(props)),
        (
            "required",
            Value::Array(required.iter().map(|r| text(r)).collect()),
        ),
        ("additionalProperties", Value::Bool(false)),
    ]);
    object([
        ("type", text("function")),
        (
            "function",
            object([
                ("name", text(name)),
                ("description", text(description)),
                ("parameters", parameters),
            ]),
        ),
    ])
}

/// Adds a property to a schema built by [`tool`].
fn add_property(schema: &mut Value, name: &str, property: Value) {
    if let Value::Object(top) = schema
        && let Some(Value::Object(function)) = top.get_mut("function")
        && let Some(Value::Object(parameters)) = function.get_mut("parameters")
        && let Some(Value::Object(props)) = parameters.get_mut("properties")
    {
        props.insert(name.to_owned(), property);
    }
}
