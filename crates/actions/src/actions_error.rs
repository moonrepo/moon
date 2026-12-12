#![allow(unused_assignments)]

use miette::Diagnostic;
use moon_common::{Style, Stylize};
use thiserror::Error;

#[derive(Error, Debug, Diagnostic)]
pub enum ActionsError {
    #[diagnostic(code(actions::plugin_operation_failed))]
    #[error(
        "Operation {} of plugin {} failed: {error}",
        .id.style(Style::Id),
        .plugin.style(Style::Id),
    )]
    PluginOperationFailed {
        error: String,
        id: String,
        plugin: String,
    },
}
