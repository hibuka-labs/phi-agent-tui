//! Tool display classification (display class) — the transcript's presentation axis.
//!
//! This is a **display concept only**: which of a tool's rows the default
//! interaction view draws. It never names read/write behavior and nothing in
//! tool execution, approval, or the wire may consult it — the codebase keeps
//! no read/write domain concept (design §3.1).
//!
//! Shape: two independent switches per tool — the call row and the result
//! row — with everything showing by default (prefer showing over silently dropping: hiding is the
//! explicit exception, both switches are opt-in). The product fills the
//! exception lists; the framework knows no tool names.

/// The product's display configuration: which call rows and which result
/// rows the default view skips. Empty lists = show everything.
#[derive(Debug, Clone, Copy, Default)]
pub struct ToolDisplay {
    /// Tools whose invocation rows the default view skips (their result
    /// rows still stand — a conclusion).
    pub hide_calls: &'static [&'static str],
    /// Tools whose result rows the default view skips too (process
    /// summaries and trivial queries leave no trace; `/audit` and the exit
    /// dump still draw them).
    pub hide_results: &'static [&'static str],
}

impl ToolDisplay {
    /// Should the default view skip this tool's call row?
    pub fn hides_call(&self, tool: &str) -> bool {
        self.hide_calls.contains(&tool)
    }

    /// Should the default view skip this tool's result row?
    pub fn hides_result(&self, tool: &str) -> bool {
        self.hide_results.contains(&tool)
    }
}
