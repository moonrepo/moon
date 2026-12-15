use moon_pdk_api::{ToolchainDependenciesWorkspace, ToolchainDependenciesWorkspaceRole};
use std::path::PathBuf;

pub type DependenciesWorkspaceRole = ToolchainDependenciesWorkspaceRole;

pub type DependenciesWorkspace = ToolchainDependenciesWorkspace<PathBuf>;
