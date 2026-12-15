/// Lifecycle phase of a tool call for generating friendly status subtitles.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ToolPhase {
    Pre,
    Post,
}

const REVIEW_EXACT_TOOLS: &[&str] = &[
    "read_file",
    "view_file",
    "view_file_outline",
    "view_code_item",
    "find_by_name",
    "grep_search",
    "list_dir",
    "search_web",
    "read_url_content",
    "search_marketplace",
    "list_plugin_accounts",
    "glob",
    "grep",
];

const REVIEW_TOOL_PREFIXES: &[&str] = &[
    "read_",
    "view_",
    "list_",
    "search_",
    "find_",
    "grep_",
    "get_",
    "inspect_",
];

/// Return `true` if `tool_name` is a read/search/review tool (row 8 `review`),
/// or `false` for execution/edit tools (row 7 `running`).
pub fn is_review_tool(tool_name: &str) -> bool {
    let normalized = tool_name.trim().to_ascii_lowercase();
    if normalized.is_empty() {
        return false;
    }

    if REVIEW_EXACT_TOOLS.contains(&normalized.as_str()) {
        return true;
    }

    REVIEW_TOOL_PREFIXES
        .iter()
        .any(|prefix| normalized.starts_with(prefix))
}

/// Extract the final non-empty path segment from a Unix or Windows path.
pub fn basename_of(raw_path: &str) -> Option<&str> {
    let trimmed = raw_path.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() {
        return None;
    }

    trimmed
        .rsplit(['/', '\\'])
        .find(|segment| !segment.is_empty())
}

/// Format a human-friendly status pill subtitle for an Antigravity tool call.
pub fn format_tool_subtitle(tool_name: &str, target: Option<&str>, phase: ToolPhase) -> String {
    let normalized = tool_name.trim().to_ascii_lowercase();
    let basename = target.and_then(basename_of);

    match normalized.as_str() {
        "run_command" => match phase {
            ToolPhase::Pre => "Running command".to_string(),
            ToolPhase::Post => "Ran command".to_string(),
        },
        "read_file" | "view_file" | "view_file_outline" | "view_code_item" => match basename {
            Some(base) => format!("Reading {base}"),
            None => "Reading file".to_string(),
        },
        "edit_file" | "write_file" | "replace_file_content" | "multi_replace_file_content" => {
            match basename {
                Some(base) => format!("Editing {base}"),
                None => "Editing file".to_string(),
            }
        }
        "search_web" | "read_url_content" => "Searching web".to_string(),
        "grep_search" | "find_by_name" | "list_dir" => match basename {
            Some(base) => format!("Searching {base}"),
            None => "Searching codebase".to_string(),
        },
        "invoke_subagent" | "swarm" | "run_workflow" => "Delegating to agent".to_string(),
        _ => title_case_tool_name(tool_name),
    }
}

/// Format a friendly subtitle when `PostToolUse` reports an error.
pub fn format_tool_error_subtitle(tool_name: Option<&str>) -> String {
    let is_command = tool_name
        .map(|name| name.trim().eq_ignore_ascii_case("run_command"))
        .unwrap_or(false);
    if is_command {
        "Command failed".to_string()
    } else {
        "Tool failed".to_string()
    }
}

fn title_case_tool_name(raw_name: &str) -> String {
    let words: Vec<String> = raw_name
        .split(['_', '-'])
        .flat_map(|part| part.split_whitespace())
        .filter(|part| !part.is_empty())
        .map(capitalize_word)
        .collect();

    if words.is_empty() {
        "Working".to_string()
    } else {
        words.join(" ")
    }
}

fn capitalize_word(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => {
            let mut out = String::new();
            out.extend(first.to_uppercase());
            out.push_str(&chars.as_str().to_ascii_lowercase());
            out
        }
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_review_vs_running_tools() {
        assert!(is_review_tool("read_file"));
        assert!(is_review_tool("view_file"));
        assert!(is_review_tool("search_web"));
        assert!(is_review_tool("grep_search"));
        assert!(is_review_tool("list_dir"));
        assert!(is_review_tool("inspect_schema"));

        assert!(!is_review_tool("run_command"));
        assert!(!is_review_tool("edit_file"));
        assert!(!is_review_tool("write_file"));
        assert!(!is_review_tool("invoke_subagent"));
        assert!(!is_review_tool(""));
    }

    #[test]
    fn extracts_basenames_cleanly() {
        assert_eq!(basename_of("/home/user/project/main.rs"), Some("main.rs"));
        assert_eq!(basename_of("/home/user/project/src/"), Some("src"));
        assert_eq!(basename_of(r"C:\repo\src\lib.rs"), Some("lib.rs"));
        assert_eq!(basename_of("///"), None);
        assert_eq!(basename_of("   "), None);
    }

    #[test]
    fn formats_expected_tool_subtitles() {
        assert_eq!(
            format_tool_subtitle("run_command", Some("cargo test"), ToolPhase::Pre),
            "Running command"
        );
        assert_eq!(
            format_tool_subtitle("run_command", Some("cargo test"), ToolPhase::Post),
            "Ran command"
        );
        assert_eq!(
            format_tool_subtitle("read_file", Some("/repo/src/main.rs"), ToolPhase::Pre),
            "Reading main.rs"
        );
        assert_eq!(
            format_tool_subtitle("view_file", None, ToolPhase::Pre),
            "Reading file"
        );
        assert_eq!(
            format_tool_subtitle("edit_file", Some("/repo/src/config.rs"), ToolPhase::Pre),
            "Editing config.rs"
        );
        assert_eq!(
            format_tool_subtitle("write_file", None, ToolPhase::Pre),
            "Editing file"
        );
        assert_eq!(
            format_tool_subtitle("search_web", Some("rust gtk3"), ToolPhase::Pre),
            "Searching web"
        );
        assert_eq!(
            format_tool_subtitle("grep_search", Some("/repo/src"), ToolPhase::Pre),
            "Searching src"
        );
        assert_eq!(
            format_tool_subtitle("find_by_name", None, ToolPhase::Pre),
            "Searching codebase"
        );
        assert_eq!(
            format_tool_subtitle("invoke_subagent", None, ToolPhase::Pre),
            "Delegating to agent"
        );
        assert_eq!(
            format_tool_subtitle("swarm", None, ToolPhase::Pre),
            "Delegating to agent"
        );
        assert_eq!(
            format_tool_subtitle("manage_task", None, ToolPhase::Pre),
            "Manage Task"
        );
        assert_eq!(
            format_tool_subtitle("custom-tool", None, ToolPhase::Pre),
            "Custom Tool"
        );
        assert_eq!(format_tool_subtitle("   ", None, ToolPhase::Pre), "Working");
    }

    #[test]
    fn formats_error_subtitles() {
        assert_eq!(
            format_tool_error_subtitle(Some("run_command")),
            "Command failed"
        );
        assert_eq!(format_tool_error_subtitle(Some("edit_file")), "Tool failed");
        assert_eq!(format_tool_error_subtitle(None), "Tool failed");
    }
}
