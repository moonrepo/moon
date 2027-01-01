use moon_common::Id;
use moon_common::path::WorkspaceRelativePathBuf;
use moon_config::Output;
use moon_hash::fingerprint;
use moon_process::OutputInfo;
use moon_project::Project;
use moon_task::{Target, Task};
use std::collections::BTreeMap;

fingerprint!(
    pub struct TaskFingerprint<'task> {
        // Task option `cacheKey`
        #[serde(skip_serializing_if = "Option::is_none")]
        pub cache_key: Option<&'task str>,

        // Task `command`
        pub command: &'task str,

        // Task `args`
        pub args: Vec<&'task str>,

        // Task `deps` mapped to their hash
        pub deps: BTreeMap<&'task Target, String>,

        // Environment variables
        pub env: BTreeMap<&'task str, Option<&'task str>>,

        // Environment variables that override system variables (task option `envOverride`)
        #[serde(skip_serializing_if = "Vec::is_empty")]
        pub env_override: Vec<&'task str>,

        // Environment variables substituted inside `envFile` entries, mapped to
        // a hash of their value (`None` when unset). Values are hashed as they
        // may be secrets and the fingerprint is persisted and uploaded.
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        pub env_file_vars: BTreeMap<String, Option<String>>,

        // Environment variables of the task that a dependent overrides, only when
        // using `envFile`, as the files reference the task's values
        #[serde(skip_serializing_if = "BTreeMap::is_empty")]
        pub env_file_override: BTreeMap<&'task str, Option<&'task str>>,

        // Input files and globs mapped to a unique hash
        pub inputs: BTreeMap<WorkspaceRelativePathBuf, String>,

        // Input environment variables mapped to a hash of their value
        // (`None` when not set, which is different than set to an
        // empty string). Values are hashed as they may be secrets and
        // the fingerprint is persisted and uploaded to remote caches.
        pub input_env: BTreeMap<&'task str, Option<String>>,

        // Relative output paths
        pub outputs: Vec<&'task Output>,

        // Project `dependsOn`
        pub project_deps: Vec<&'task Id>,

        // Task `script`
        #[serde(skip_serializing_if = "Option::is_none")]
        pub script: Option<&'task str>,

        // Task `target`
        pub target: &'task Target,

        // Task `toolchains`
        pub toolchains: Vec<&'task Id>,

        // Bump this to invalidate all caches
        pub version: String,
    }
);

impl<'task> TaskFingerprint<'task> {
    pub fn new(project: &'task Project, task: &'task Task) -> Self {
        Self {
            cache_key: task.options.cache_key.as_deref(),
            command: &task.command,
            args: task.args.iter().map(|a| a.get_value()).collect(),
            deps: BTreeMap::new(),
            env: task
                .env
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_deref()))
                .collect(),
            env_override: vec![],
            env_file_override: BTreeMap::new(),
            inputs: BTreeMap::new(),
            input_env: BTreeMap::new(),
            env_file_vars: BTreeMap::new(),
            outputs: task.outputs.iter().collect(),
            project_deps: project.get_dependency_ids(),
            script: task.script.as_deref(),
            target: &task.target,
            toolchains: task.toolchains.iter().collect(),
            // 1 - Original implementation
            // 2 - New task runner crate, tarball structure changed
            // 3 - New action pipeline
            version: "3".into(),
        }
    }
}

fingerprint!(
    #[derive(Default)]
    pub struct TaskChecksFingerprint {
        // Check script to their executed output
        pub checks: BTreeMap<String, OutputInfo>,
    }
);
