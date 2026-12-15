mod tier1;
mod tier2;
mod tier3;

pub use tier1::*;
pub use tier2::*;
pub use tier3::*;

use moon_common::Id;
use warpgate_api::{VirtualPath, api_struct, api_unit_enum};

api_unit_enum!(
    /// Represents the role of a project (package) within a toolchain workspace.
    pub enum ToolchainDependenciesWorkspaceRole {
        // Workspace
        WorkspaceRoot,
        WorkspaceMember,
        // Non-workspace
        #[default]
        PackageRoot,
    }
);

api_struct!(
    /// Represents a toolchain workspace (the dependencies root), including its root path,
    /// lockfiles, manifests, and more.
    pub struct ToolchainDependenciesWorkspace<T = VirtualPath> {
        /// The unique identifier for the toolchain.
        pub id: Id,

        /// Metadata about the toolchain, as defined during registration.
        pub metadata: RegisterToolchainOutput,

        /// List of member globs, if representing a multi-package layout.
        /// Is `None` when representing a single-package layout.
        pub members: Option<Vec<String>>,

        /// When describing the toolchain of a project, indicates the
        /// role of the project within the workspace.
        pub project_role: Option<ToolchainDependenciesWorkspaceRole>,

        /// Virtual path to the root of the toolchain workspace.
        pub root: T,
    }
);
