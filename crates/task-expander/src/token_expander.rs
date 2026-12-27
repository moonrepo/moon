use crate::token_expander_error::TokenExpanderError;
use moon_common::path::{self, RelativeFrom, WorkspaceRelativeGlob, WorkspaceRelativePathBuf};
use moon_config::{EnvMap, Input, Output, ProjectMetadataConfig, patterns};
use moon_env_var::{EnvScanner, EnvSubstitutor, GlobalEnvBag};
use moon_graph_utils::GraphExpanderContext;
use moon_project::{FileGroup, Project};
use moon_project_graph::ProjectGraph;
use moon_task::{Task, TaskFileInput, TaskFileOutput, TaskGlobInput, TaskGlobOutput};
use moon_time::{now_millis, now_timestamp};
use pathdiff::diff_paths;
use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use starbase_utils::glob::has_parent_traversal;
use std::borrow::Cow;
use std::env;
use std::mem;
use std::path::Path;
use std::sync::Arc;
use tracing::{instrument, warn};

#[derive(Debug, Default, PartialEq)]
pub struct ExpandedResult {
    pub env: Vec<String>,
    pub files: Vec<WorkspaceRelativePathBuf>,
    pub files_for_input: FxHashMap<WorkspaceRelativePathBuf, TaskFileInput>,
    pub files_for_output: FxHashMap<WorkspaceRelativePathBuf, TaskFileOutput>,
    pub globs: Vec<WorkspaceRelativeGlob>,
    pub globs_for_input: FxHashMap<WorkspaceRelativePathBuf, TaskGlobInput>,
    pub globs_for_output: FxHashMap<WorkspaceRelativePathBuf, TaskGlobOutput>,
    pub token: Option<String>,
    pub value: Option<String>,
}

impl ExpandedResult {
    /// Add a file input, while an existing input for the same file that's
    /// hashed takes precedence over one that's only used for affected status.
    pub fn add_file_input(&mut self, file: WorkspaceRelativePathBuf, params: TaskFileInput) {
        merge_file_input(&mut self.files_for_input, file, params);
    }

    /// Add a glob input, while an existing input for the same glob that's
    /// hashed takes precedence over one that's only used for affected status.
    pub fn add_glob_input(&mut self, glob: WorkspaceRelativeGlob, mut params: TaskGlobInput) {
        params.escaped = glob.escaped;

        merge_glob_input(&mut self.globs_for_input, glob.path, params);
    }

    /// Add the files and globs of another result as inputs that are only
    /// used to determine affected status.
    fn extend_affected_only(&mut self, other: ExpandedResult) {
        self.env.extend(other.env);

        for file in other.files {
            self.add_file_input(
                file,
                TaskFileInput {
                    affected_only: true,
                    ..Default::default()
                },
            );
        }

        for glob in other.globs {
            self.add_glob_input(
                glob,
                TaskGlobInput {
                    affected_only: true,
                    ..Default::default()
                },
            );
        }
    }
}

pub(crate) fn merge_file_input(
    files: &mut FxHashMap<WorkspaceRelativePathBuf, TaskFileInput>,
    file: WorkspaceRelativePathBuf,
    mut params: TaskFileInput,
) {
    if let Some(existing) = files.get(&file) {
        params.affected_only &= existing.affected_only;
    }

    files.insert(file, params);
}

pub(crate) fn merge_glob_input(
    globs: &mut FxHashMap<WorkspaceRelativePathBuf, TaskGlobInput>,
    glob: WorkspaceRelativePathBuf,
    mut params: TaskGlobInput,
) {
    if let Some(existing) = globs.get(&glob) {
        params.affected_only &= existing.affected_only;
    }

    globs.insert(glob, params);
}

fn relative_from<'a>(
    is_workspace_relative: bool,
    source: &'a WorkspaceRelativePathBuf,
) -> RelativeFrom<'a> {
    if is_workspace_relative {
        RelativeFrom::Workspace
    } else {
        RelativeFrom::Project(source.as_str())
    }
}

#[derive(PartialEq)]
pub enum TokenScope {
    Command,
    Script,
    Args,
    Env,
    Inputs,
    Outputs,
}

impl TokenScope {
    pub fn label(&self) -> String {
        match self {
            TokenScope::Command => "commands",
            TokenScope::Script => "scripts",
            TokenScope::Args => "args",
            TokenScope::Env => "env",
            TokenScope::Inputs => "inputs",
            TokenScope::Outputs => "outputs",
        }
        .into()
    }
}

pub struct TokenExpander<'graph> {
    pub scope: TokenScope,
    pub context: &'graph GraphExpanderContext,
    pub project: &'graph Project,
    pub project_graph: &'graph Arc<ProjectGraph>,
}

impl<'graph> TokenExpander<'graph> {
    pub fn new(
        project_graph: &'graph Arc<ProjectGraph>,
        project: &'graph Project,
        context: &'graph GraphExpanderContext,
    ) -> Self {
        Self {
            scope: TokenScope::Args,
            context,
            project,
            project_graph,
        }
    }

    pub fn has_token_function(&self, value: &str) -> bool {
        if value.contains('@') {
            if patterns::TOKEN_FUNC_DISTINCT.is_match(value) {
                return true;
            } else if patterns::TOKEN_FUNC.is_match(value) {
                if self.scope == TokenScope::Script {
                    return true;
                }

                warn!(
                    "Found a token function in `{}` with other content. Token functions *must* be used literally as the only value.",
                    value
                );
            }
        }

        false
    }

    pub fn has_token_variable(&self, value: &str) -> bool {
        value.contains('$') && patterns::TOKEN_VAR.is_match(value)
    }

    #[instrument(skip_all)]
    pub fn expand_command(&mut self, task: &mut Task) -> miette::Result<String> {
        self.scope = TokenScope::Command;

        // Expand on quoted value if available
        let mut command = Cow::Owned(task.command.get_value().to_owned());

        if self.has_token_function(&command) {
            let result = self.replace_function(task, &command)?;

            if let (Some(token), Some(value)) = (result.token, result.value) {
                command = Cow::Owned(command.replace(&token, &value));
            }
        }

        self.replace_variables_and_scan(task, command)
    }

    #[instrument(skip_all)]
    pub fn expand_script(&mut self, task: &mut Task) -> miette::Result<String> {
        self.scope = TokenScope::Script;

        let mut script = Cow::Owned(task.script.clone().expect("Script not defined!"));

        while self.has_token_function(&script) {
            let result = self.replace_function(task, &script)?;

            self.infer_inputs_from_result(task, &result);

            if let Some(token) = result.token {
                let mut items = vec![];

                for file in result.files {
                    items.push(self.resolve_path_for_task(task, file)?);
                }

                for glob in result.globs {
                    items.push(self.resolve_path_for_task(task, glob.path)?);
                }

                if let Some(value) = result.value {
                    items.push(value);
                }

                script = Cow::Owned(script.replace(&token, &items.join(" ")));
            }
        }

        self.replace_variables_and_scan(task, script)
    }

    #[instrument(skip_all)]
    pub fn expand_args(&mut self, task: &mut Task) -> miette::Result<Vec<String>> {
        self.expand_args_with_task(task, None)
    }

    pub fn expand_args_with_task(
        &mut self,
        task: &mut Task,
        base_args: Option<Vec<String>>,
    ) -> miette::Result<Vec<String>> {
        self.scope = TokenScope::Args;

        let mut args = vec![];
        let base_args = base_args.unwrap_or_else(|| {
            // Expand on quoted value if available
            task.args
                .iter()
                .map(|arg| arg.get_value().to_owned())
                .collect()
        });

        for arg in base_args {
            // Token functions
            if self.has_token_function(&arg) {
                let result = self.replace_function(task, &arg)?;

                self.infer_inputs_from_result(task, &result);

                for file in result.files {
                    args.push(self.resolve_path_for_task(task, file)?);
                }

                for glob in result.globs {
                    args.push(self.resolve_path_for_task(task, glob.path)?);
                }

                if let Some(value) = result.value {
                    args.push(value);
                }

                // Everything else
            } else {
                args.push(self.replace_variables_and_scan(task, arg)?);
            }
        }

        Ok(args)
    }

    #[instrument(skip_all)]
    pub fn expand_env(&mut self, task: &mut Task) -> miette::Result<EnvMap> {
        self.expand_env_with_task(task, None)
    }

    pub fn expand_env_with_task(
        &mut self,
        task: &mut Task,
        base_env: Option<EnvMap>,
    ) -> miette::Result<EnvMap> {
        self.scope = TokenScope::Env;

        let mut env = EnvMap::default();
        let base_env = base_env.unwrap_or_else(|| mem::take(&mut task.env));

        for (key, value) in base_env {
            let Some(value) = value else {
                env.insert(key, None);
                continue;
            };

            if self.has_token_function(&value) {
                let result = self.replace_function(task, &value)?;
                let mut items = vec![];

                self.infer_inputs_from_result(task, &result);

                for file in result.files {
                    items.push(self.resolve_path_for_task(task, file)?);
                }

                for glob in result.globs {
                    items.push(self.resolve_path_for_task(task, glob.path)?);
                }

                if let Some(value) = result.value {
                    items.push(value);
                }

                env.insert(
                    key.to_owned(),
                    Some(items.into_iter().collect::<Vec<_>>().join(",")),
                );
            } else {
                env.insert(
                    key.to_owned(),
                    Some(self.replace_variables_and_substitute(task, &env, value)?),
                );
            }
        }

        Ok(env)
    }

    #[instrument(skip_all)]
    pub fn expand_inputs(&mut self, task: &Task) -> miette::Result<ExpandedResult> {
        self.scope = TokenScope::Inputs;

        let mut result = ExpandedResult::default();
        let bag = GlobalEnvBag::instance();

        for input in &task.inputs {
            match &input {
                Input::EnvVar(var) => {
                    result.env.push(var.to_owned());
                }
                Input::EnvVarGlob(var_glob) => {
                    expand_env_var_glob(bag, var_glob, &mut result.env);
                }
                Input::TokenFunc(func) => {
                    let inner_result = self.replace_function(task, func)?;

                    result.env.extend(inner_result.env);
                    result.files.extend(inner_result.files);
                    result.globs.extend(inner_result.globs);
                    result.value = inner_result.value;
                }
                Input::TokenVar(var) => {
                    result.files.push(
                        self.project.source.join::<&str>(
                            self.replace_variable(task, Cow::Borrowed(var))?.as_ref(),
                        ),
                    );
                }
                Input::File(inner) => {
                    result.add_file_input(
                        self.create_path_for_task(
                            task,
                            relative_from(inner.is_workspace_relative(), &self.project.source),
                            &inner.get_path(),
                        )?,
                        TaskFileInput {
                            content: inner.content.clone(),
                            optional: inner.optional,
                            affected_only: inner.affected_only,
                        },
                    );
                }
                Input::FileGroup(inner) => {
                    let group = self.project.get_file_group(&inner.group)?;
                    let format = inner.format.to_string();

                    if inner.affected_only {
                        let mut group_result = ExpandedResult::default();

                        self.update_result_for_file_group(group, &format, &mut group_result)?;

                        result.extend_affected_only(group_result);
                    } else {
                        self.update_result_for_file_group(group, &format, &mut result)?;
                    }
                }
                Input::Glob(inner) => {
                    result.add_glob_input(
                        self.create_glob_for_task(
                            task,
                            relative_from(inner.is_workspace_relative(), &self.project.source),
                            &inner.get_path(),
                        )?,
                        TaskGlobInput {
                            cache: inner.cache,
                            affected_only: inner.affected_only,
                            ..Default::default()
                        },
                    );
                }
                Input::Project(inner) => {
                    let project = self.project_graph.get_unexpanded(&inner.project)?;
                    let params = TaskGlobInput {
                        affected_only: inner.affected_only,
                        ..Default::default()
                    };

                    if let Some(group_id) = &inner.group {
                        let group = project.get_file_group(group_id)?;

                        if inner.affected_only {
                            let mut group_result = ExpandedResult::default();

                            self.update_result_for_file_group(group, "static", &mut group_result)?;

                            result.extend_affected_only(group_result);
                        } else {
                            self.update_result_for_file_group(group, "static", &mut result)?;
                        }
                    } else if !inner.filter.is_empty() {
                        for glob in &inner.filter {
                            result.add_glob_input(
                                self.create_glob_for_task(
                                    task,
                                    RelativeFrom::Project(project.source.as_str()),
                                    glob,
                                )?,
                                params.clone(),
                            );
                        }
                    } else {
                        result.add_glob_input(
                            path::expand_to_workspace_relative_glob(
                                RelativeFrom::Project(project.source.as_str()),
                                "**/*",
                            ),
                            params,
                        );
                    }
                }
            };
        }

        Ok(result)
    }

    #[instrument(skip_all)]
    pub fn expand_outputs(&mut self, task: &Task) -> miette::Result<ExpandedResult> {
        self.scope = TokenScope::Outputs;

        let mut result = ExpandedResult::default();

        for output in &task.outputs {
            match output {
                Output::TokenFunc(func) => {
                    let inner_result = self.replace_function(task, func)?;

                    result.files.extend(inner_result.files);
                    result.globs.extend(inner_result.globs);
                    result.value = inner_result.value;
                }
                Output::TokenVar(var) => {
                    result.files.push(
                        self.project.source.join::<&str>(
                            self.replace_variable(task, Cow::Borrowed(var))?.as_ref(),
                        ),
                    );
                }
                Output::File(inner) => {
                    result.files_for_output.insert(
                        self.create_path_for_task(
                            task,
                            relative_from(inner.is_workspace_relative(), &self.project.source),
                            &inner.get_path(),
                        )?,
                        TaskFileOutput {
                            optional: inner.optional.unwrap_or_default(),
                        },
                    );
                }
                Output::Glob(inner) => {
                    let glob = self.create_glob_for_task(
                        task,
                        relative_from(inner.is_workspace_relative(), &self.project.source),
                        &inner.get_path(),
                    )?;

                    let (glob, params) = TaskGlobOutput::from_glob(glob);

                    result.globs_for_output.insert(glob, params);
                }
            };
        }

        Ok(result)
    }

    #[instrument(skip(self, task))]
    pub fn replace_function(&self, task: &Task, value: &str) -> miette::Result<ExpandedResult> {
        let matches = patterns::TOKEN_FUNC.captures(value).unwrap();
        let token = matches.get(0).unwrap().as_str(); // @name(arg)
        let func = matches.get(1).unwrap().as_str(); // name
        let arg = matches.get(2).unwrap().as_str(); // arg

        let mut result = ExpandedResult {
            token: Some(token.to_owned()),
            ..ExpandedResult::default()
        };

        match func {
            // File groups
            "root" | "dirs" | "files" | "globs" | "group" => {
                self.check_scope(
                    task,
                    token,
                    &[
                        TokenScope::Script,
                        TokenScope::Args,
                        TokenScope::Env,
                        TokenScope::Inputs,
                        TokenScope::Outputs,
                    ],
                )?;

                self.update_result_for_file_group(
                    self.project.get_file_group(arg)?,
                    func,
                    &mut result,
                )?;
            }
            // Inputs, outputs
            "in" => {
                self.check_scope(task, token, &[TokenScope::Script, TokenScope::Args])?;

                let index = self.parse_index(task, token, arg)?;
                let input =
                    task.inputs
                        .get(index)
                        .ok_or_else(|| TokenExpanderError::MissingInIndex {
                            index,
                            target: task.target.to_string(),
                            token: token.to_owned(),
                        })?;

                match input {
                    Input::File(inner) => {
                        result.files.push(self.create_path_for_task(
                            task,
                            relative_from(inner.is_workspace_relative(), &self.project.source),
                            &inner.get_path(),
                        )?);
                    }
                    Input::FileGroup(inner) => {
                        self.update_result_for_file_group(
                            self.project.get_file_group(&inner.group)?,
                            inner.format.to_string().as_str(),
                            &mut result,
                        )?;
                    }
                    Input::Glob(inner) => {
                        result.globs.push(self.create_glob_for_task(
                            task,
                            relative_from(inner.is_workspace_relative(), &self.project.source),
                            &inner.get_path(),
                        )?);
                    }
                    Input::TokenFunc(func) => {
                        let inner_result = self.replace_function(task, func)?;
                        result.files.extend(inner_result.files);
                        result.globs.extend(inner_result.globs);
                    }
                    _ => {
                        return Err(TokenExpanderError::InvalidTokenIndexReference {
                            target: task.target.to_string(),
                            token: token.to_owned(),
                        }
                        .into());
                    }
                };
            }
            "out" => {
                self.check_scope(task, token, &[TokenScope::Script, TokenScope::Args])?;

                let index = self.parse_index(task, token, arg)?;
                let output =
                    task.outputs
                        .get(index)
                        .ok_or_else(|| TokenExpanderError::MissingOutIndex {
                            index,
                            target: task.target.to_string(),
                            token: token.to_owned(),
                        })?;

                match output {
                    Output::File(inner) => {
                        result.files.push(self.create_path_for_task(
                            task,
                            relative_from(inner.is_workspace_relative(), &self.project.source),
                            &inner.get_path(),
                        )?);
                    }
                    Output::Glob(inner) => {
                        result.globs.push(self.create_glob_for_task(
                            task,
                            relative_from(inner.is_workspace_relative(), &self.project.source),
                            &inner.get_path(),
                        )?);
                    }
                    Output::TokenFunc(func) => {
                        let inner_result = self.replace_function(task, func)?;
                        result.files.extend(inner_result.files);
                        result.globs.extend(inner_result.globs);
                    }
                    _ => {
                        return Err(TokenExpanderError::InvalidTokenIndexReference {
                            target: task.target.to_string(),
                            token: token.to_owned(),
                        }
                        .into());
                    }
                };
            }
            // Misc
            "envs" => {
                self.check_scope(task, token, &[TokenScope::Inputs])?;

                self.update_result_for_file_group(
                    self.project.get_file_group(arg)?,
                    func,
                    &mut result,
                )?;
            }
            "meta" => {
                self.check_scope(
                    task,
                    token,
                    &[
                        TokenScope::Command,
                        TokenScope::Script,
                        TokenScope::Args,
                        TokenScope::Env,
                    ],
                )?;

                let project = self.project;
                let metadata = project.config.project.as_ref();

                result.value = match arg {
                    "channel" => metadata.and_then(|md| md.channel.clone()),
                    "description" => metadata.and_then(|md| md.description.clone()),
                    "maintainers" => metadata.and_then(|md| {
                        if md.maintainers.is_empty() {
                            None
                        } else {
                            Some(md.maintainers.join(","))
                        }
                    }),
                    "name" | "title" => metadata.and_then(|md| md.title.clone()),
                    "owner" => metadata.and_then(|md| md.owner.clone()),
                    custom_field => metadata.and_then(|md| {
                        md.metadata.get(custom_field).map(|value| value.to_string())
                    }),
                };
            }
            _ => {
                return Err(TokenExpanderError::UnknownToken {
                    token: token.to_owned(),
                }
                .into());
            }
        };

        // Parent traversal globs are expanded when moon globs, so they
        // can't be passed through to commands, env vars, or outputs
        if self.scope != TokenScope::Inputs
            && let Some(glob) = result
                .globs
                .iter()
                .find(|glob| has_parent_traversal(glob.path.as_str()))
        {
            return Err(TokenExpanderError::ParentTraversalGlob {
                glob: glob.path.to_string(),
                target: task.target.to_string(),
                token: token.to_owned(),
            }
            .into());
        }

        Ok(result)
    }

    pub fn replace_variables(&self, task: &Task, value: &str) -> miette::Result<String> {
        let mut value = Cow::Borrowed(value);

        while self.has_token_variable(&value) {
            value = self.replace_variable(task, value)?;
        }

        Ok(value.to_string())
    }

    #[instrument(skip(self, task))]
    pub fn replace_variable<'l>(
        &self,
        task: &Task,
        value: Cow<'l, str>,
    ) -> miette::Result<Cow<'l, str>> {
        let Some(matches) = patterns::TOKEN_VAR.captures(&value) else {
            return Ok(value);
        };

        let token_match = matches.get(0).unwrap(); // $var
        let variable = matches.get(1).unwrap().as_str(); // var
        let project = self.project;

        let get_metadata =
            |op: fn(md: &ProjectMetadataConfig) -> Option<&'_ str>| match &project.config.project {
                Some(metadata) => Cow::Borrowed(op(metadata).unwrap_or_default()),
                None => Cow::Owned(String::new()),
            };

        let replaced_value = match variable {
            // Env
            "arch" => Cow::Borrowed(env::consts::ARCH),
            "os" => Cow::Borrowed(env::consts::OS),
            "osFamily" => Cow::Borrowed(env::consts::FAMILY),
            "workingDir" => Cow::Owned(self.stringify_path(&self.context.working_dir, Some(task))?),
            "workspaceRoot" => {
                Cow::Owned(self.stringify_path(&self.context.workspace_root, Some(task))?)
            }
            // Project
            "language" => Cow::Owned(project.language.to_string()),
            "project" | "projectId" => Cow::Borrowed(project.id.as_str()),
            "projectAlias" => match project.aliases.first() {
                Some(alias) => Cow::Borrowed(alias.alias.as_str()),
                None => Cow::Owned(String::new()),
            },
            "projectAliases" => Cow::Owned(
                project
                    .aliases
                    .iter()
                    .map(|alias| alias.alias.clone())
                    .collect::<Vec<_>>()
                    .join(","),
            ),
            "projectChannel" => get_metadata(|md| md.channel.as_deref()),
            "projectLayer" => Cow::Owned(project.layer.to_string()),
            "projectName" | "projectTitle" => get_metadata(|md| md.title.as_deref()),
            "projectOwner" => get_metadata(|md| md.owner.as_deref()),
            "projectRoot" => Cow::Owned(self.stringify_path(&project.root, Some(task))?),
            "projectSource" => Cow::Borrowed(project.source.as_str()),
            "projectStack" => Cow::Owned(project.stack.to_string()),
            // Task
            "target" => Cow::Borrowed(task.target.as_str()),
            "task" | "taskId" => Cow::Borrowed(task.id.as_str()),
            "taskToolchain" => match task.toolchains.first() {
                Some(tc) => Cow::Borrowed(tc.as_str()),
                None => Cow::Owned("unknown".into()),
            },
            "taskToolchains" => Cow::Owned(task.toolchains.join(",")),
            "taskType" => Cow::Owned(task.type_of.to_string()),
            // Datetime
            "date" => Cow::Owned(now_timestamp().format("%F").to_string()),
            "datetime" => Cow::Owned(now_timestamp().format("%F_%T").to_string()),
            "time" => Cow::Owned(now_timestamp().format("%T").to_string()),
            "timestamp" => Cow::Owned((now_millis() / 1000).to_string()),
            // VCS
            "vcsBranch" => Cow::Borrowed(self.context.vcs_branch.as_ref().as_str()),
            "vcsRepository" => Cow::Borrowed(self.context.vcs_repository.as_ref().as_str()),
            "vcsRevision" => Cow::Borrowed(self.context.vcs_revision.as_ref().as_str()),
            _ => {
                return Ok(value);
            }
        };

        let mut inner = value.to_string();
        inner.replace_range(token_match.range(), &replaced_value);

        Ok(inner.into())
    }

    fn check_scope(&self, task: &Task, token: &str, allowed: &[TokenScope]) -> miette::Result<()> {
        if !allowed.contains(&self.scope) {
            return Err(TokenExpanderError::InvalidTokenScope {
                target: task.target.to_string(),
                token: token.to_owned(),
                scope: self.scope.label(),
            }
            .into());
        }

        Ok(())
    }

    fn parse_index(&self, task: &Task, token: &str, value: &str) -> miette::Result<usize> {
        Ok(value
            .parse::<usize>()
            .map_err(|_| TokenExpanderError::InvalidTokenIndex {
                target: task.target.to_string(),
                token: token.to_owned(),
                index: value.to_owned(),
            })?)
    }

    fn update_result_for_file_group(
        &self,
        group: &FileGroup,
        format: &str,
        result: &mut ExpandedResult,
    ) -> miette::Result<()> {
        let loose_check = matches!(self.scope, TokenScope::Outputs);

        match format {
            "root" => {
                result
                    .files
                    .push(group.root(&self.context.workspace_root, &self.project.source)?);
            }
            "dirs" => {
                result
                    .files
                    .extend(group.dirs(&self.context.workspace_root, loose_check)?);
            }
            "envs" if self.scope == TokenScope::Inputs => {
                extend_env_inputs(GlobalEnvBag::instance(), &group.env, &mut result.env);
            }
            "files" => {
                result
                    .files
                    .extend(group.files(&self.context.workspace_root, loose_check)?);
            }
            "globs" => {
                result.globs.extend(group.globs()?);
            }
            "group" | "static" => {
                result.files.extend(group.files.clone());
                result.globs.extend(group.get_globs());

                if self.scope == TokenScope::Inputs {
                    extend_env_inputs(GlobalEnvBag::instance(), &group.env, &mut result.env);
                }
            }
            _ => {}
        };

        Ok(())
    }

    fn create_path_for_task(
        &self,
        task: &Task,
        from: RelativeFrom<'_>,
        raw_path: &str,
    ) -> miette::Result<WorkspaceRelativePathBuf> {
        let expanded = self.replace_variables_and_substitute(task, &task.env, raw_path)?;

        Ok(path::expand_to_workspace_relative(from, expanded))
    }

    fn create_glob_for_task(
        &self,
        task: &Task,
        from: RelativeFrom<'_>,
        raw_glob: &str,
    ) -> miette::Result<WorkspaceRelativeGlob> {
        let expanded = self.replace_variables_and_substitute(task, &task.env, raw_glob)?;

        Ok(path::expand_to_workspace_relative_glob(from, expanded))
    }

    pub(crate) fn replace_variables_and_substitute<T: AsRef<str>>(
        &self,
        task: &Task,
        env: &EnvMap,
        value: T,
    ) -> miette::Result<String> {
        Ok(EnvSubstitutor::default()
            .with_global_vars(GlobalEnvBag::instance())
            .with_local_vars(&task.env)
            .with_local_vars(env)
            .substitute(self.replace_variables(task, value.as_ref())?))
    }

    fn replace_variables_and_scan<T: AsRef<str>>(
        &self,
        task: &mut Task,
        value: T,
    ) -> miette::Result<String> {
        let mut scanner = EnvScanner::default();
        let result = scanner.scan(self.replace_variables(task, value.as_ref())?);

        if task.options.infer_inputs && !scanner.found.is_empty() {
            self.infer_inputs_from_set(task, scanner.found);
        }

        Ok(result)
    }

    fn resolve_path_for_task(
        &self,
        task: &Task,
        path: WorkspaceRelativePathBuf,
    ) -> miette::Result<String> {
        // Handle negated globs
        let (path, negated) = match path.as_str().strip_prefix("!") {
            Some(inner) => (WorkspaceRelativePathBuf::from(inner), "!"),
            None => (path, ""),
        };

        // From workspace root to any file
        if task.options.run_from_workspace_root {
            Ok(format!("{negated}{path}"))

            // From project root to project file
        } else if let Ok(proj_path) = path.strip_prefix(&self.project.source) {
            Ok(format!("{negated}{proj_path}"))

            // From project root to non-project file
        } else {
            let abs_path = path.to_logical_path(&self.context.workspace_root);

            Ok(format!(
                "{negated}{}",
                self.stringify_path(
                    &diff_paths(&abs_path, &self.project.root).unwrap_or(abs_path),
                    None
                )?
            ))
        }
    }

    #[cfg(unix)]
    fn stringify_path(&self, orig_value: &Path, _task: Option<&Task>) -> miette::Result<String> {
        path::to_string(orig_value)
    }

    #[cfg(windows)]
    fn stringify_path(&self, orig_value: &Path, task: Option<&Task>) -> miette::Result<String> {
        let value = path::to_string(orig_value)?;

        // https://cygwin.com/cygwin-ug-net/cygpath.html
        let should_use_cyg_path = match task {
            // When a task is provided, we should format the string as if it was scoped
            // to the shell it will be executed in
            Some(task) => matches!(
                task.options.windows_shell,
                moon_task::TaskWindowsShell::Bash
            ),

            // Otherwise, we can just check if the current shell is bash,
            // since this path will most likely be used as a CLI argument
            None => GlobalEnvBag::instance()
                .get("MSYSTEM")
                .is_some_and(|value| value == "MINGW32" || value == "MINGW64"),
        };

        if should_use_cyg_path {
            let mut value = moon_common::path::standardize_separators(value);

            if orig_value.is_absolute() {
                for drive in 'A'..='Z' {
                    if let Some(suffix) = value.strip_prefix(&format!("{drive}:/")) {
                        value = format!("/{}/{suffix}", drive.to_ascii_lowercase());
                        break;
                    }
                }
            }

            return Ok(value);
        }

        Ok(value)
    }

    fn infer_inputs_from_result(&self, task: &mut Task, result: &ExpandedResult) {
        if task.options.infer_inputs {
            task.input_files.extend(result.files_for_input.clone());
            task.input_files.extend(
                result
                    .files
                    .iter()
                    .map(|file| (file.to_owned(), TaskFileInput::default())),
            );

            task.input_globs.extend(result.globs_for_input.clone());
            task.input_globs.extend(
                result
                    .globs
                    .iter()
                    .map(|glob| TaskGlobInput::from_glob(glob.to_owned())),
            );
        }
    }

    fn infer_inputs_from_set(&self, task: &mut Task, mut set: FxHashSet<String>) {
        let mut blacklist = vec![
            "HOME",
            "USER",
            "PWD",
            "CI_",
            "GIT_",
            "BUILD_",
            "PR_",
            "PULL_",
            "COMMIT_HASH",
            "COMMIT_REF",
            "COMMIT_SHA",
            "HEAD",
            "BASE",
            "BRANCH",
            "_SHA",
        ];
        let ci = ci_env::get_environment();
        let cd = cd_env::get_environment();

        if let Some(ci_prefix) = ci.as_ref().and_then(|ci| ci.env_prefix.as_ref()) {
            blacklist.push(ci_prefix);
        }

        if let Some(cd_prefix) = cd.as_ref().and_then(|cd| cd.env_prefix.as_ref()) {
            blacklist.push(cd_prefix);
        }

        set.retain(|key| {
            blacklist
                .iter()
                .all(|item| key != item && !key.starts_with(item) && !key.ends_with(item))
        });

        task.input_env.extend(set);
    }
}

fn expand_env_var_glob(bag: &GlobalEnvBag, var_glob: &str, out: &mut Vec<String>) {
    let pattern = Regex::new(&format!(
        "^{}$",
        regex::escape(var_glob).replace(r"\*", "[A-Z0-9_]+")
    ))
    .unwrap();

    bag.list(|var_name, _| {
        if let Some(var_name) = var_name.to_str()
            && pattern.is_match(var_name)
        {
            out.push(var_name.to_owned());
        }
    });
}

fn extend_env_inputs(bag: &GlobalEnvBag, vars: &[String], out: &mut Vec<String>) {
    for var in vars {
        if var.contains('*') {
            expand_env_var_glob(bag, var, out);
        } else {
            out.push(var.to_owned());
        }
    }
}
