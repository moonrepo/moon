#![allow(unused_assignments)]

use crate::plugin::PluginType;
use miette::Diagnostic;
use starbase_styles::{Style, Stylize};
use thiserror::Error;

#[derive(Error, Debug, Diagnostic)]
pub enum PluginError {
    #[diagnostic(code(plugin::existing_id), help = "Try another identifier?")]
    #[error(
        "The {} plugin {} already exists. Overriding the plugin is not supported.",
        .ty.get_label(),
        .id.style(Style::Id),
    )]
    ExistingId { id: String, ty: PluginType },

    #[diagnostic(
        code(plugin::unknown_id),
        help = "Has it been configured or registered?"
    )]
    #[error("The {} plugin {} does not exist.", .ty.get_label(), .id.style(Style::Id))]
    UnknownId { id: String, ty: PluginType },

    #[diagnostic(code(plugin::missing_func))]
    #[error(
        "The {} plugin {} does not implement {}.",
        .ty.get_label(),
        .id.style(Style::Id),
        .func.style(Style::Property),
    )]
    MissingFunc {
        id: String,
        ty: PluginType,
        func: String,
    },

    #[diagnostic(code(plugin::mismatched_outputs))]
    #[error(
        "The {} plugin {} returned {actual} results from {}, but {expected} were expected, one for each input.",
        .ty.get_label(),
        .id.style(Style::Id),
        .func.style(Style::Property),
    )]
    MismatchedOutputs {
        id: String,
        ty: PluginType,
        func: String,
        expected: usize,
        actual: usize,
    },
}
