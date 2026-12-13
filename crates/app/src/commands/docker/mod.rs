mod docker_error;
mod file;
mod prune;
mod scaffold;
mod setup;

pub use file::*;
pub use prune::*;
pub use scaffold::*;
pub use setup::*;

use clap::Subcommand;
use indexmap::IndexSet;
use moon_common::{Id, cacheable};
use moon_pdk_api::ScaffoldDockerPhase;

#[derive(Clone, Debug, Subcommand)]
pub enum DockerCommands {
    #[command(name = "file", about = "Generate a Dockerfile for a project.")]
    File(DockerFileArgs),

    #[command(
        name = "prune",
        about = "Remove extraneous dependencies within a Dockerfile."
    )]
    Prune,

    #[command(
        name = "scaffold",
        about = "Scaffold a repository skeleton for use within a Dockerfile."
    )]
    Scaffold(DockerScaffoldArgs),

    #[command(
        name = "setup",
        about = "Setup a Dockerfile by installing toolchains and dependencies for necessary projects."
    )]
    Setup,
}

cacheable!(
    #[derive(Debug, Default)]
    pub struct DockerManifest {
        pub phase: ScaffoldDockerPhase,
        pub focused_projects: IndexSet<Id>,
        pub unfocused_projects: IndexSet<Id>,
    }
);

pub const MANIFEST_NAME: &str = "dockerManifest.json";
