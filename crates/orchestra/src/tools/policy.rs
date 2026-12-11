//! The approval policy for API tools (Go: `internal/tools/policy.go`).

use super::ToolError;

/// The tools that only read.
const READ_TOOLS: [&str; 4] = ["read_file", "list_dir", "glob", "grep"];
/// The tools that write files.
const WRITE_TOOLS: [&str; 2] = ["edit_file", "write_file"];

/// Whether `tool` needs the user's approval in permission `mode` (Go: `NeedsPermission`):
/// read-only asks before writes and commands, edit asks before commands, full asks for
/// nothing. Commands are not an OS sandbox.
///
/// # Errors
///
/// `Unknown permission mode: <mode>` or `Unknown tool: <tool>`, checked in that order.
pub fn needs_permission(mode: &str, tool: &str) -> Result<bool, ToolError> {
    if !matches!(mode, "read-only" | "edit" | "full") {
        return Err(ToolError::new(format!("Unknown permission mode: {mode}")));
    }
    let write = WRITE_TOOLS.contains(&tool);
    if !READ_TOOLS.contains(&tool) && !write && tool != "run_command" {
        return Err(ToolError::new(format!("Unknown tool: {tool}")));
    }
    Ok(mode != "full" && (tool == "run_command" || (mode == "read-only" && write)))
}
