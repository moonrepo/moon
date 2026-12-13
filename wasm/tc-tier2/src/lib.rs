use extism_pdk::*;
use moon_pdk::{VirtualPathExt, get_plugin_id, locate_root};
use moon_pdk_api::*;
use std::fs;

pub use tc_tier1::*;

// Only called by `moon toolchain add`, which defaults a select prompt to the
// toolchain that this one is added for, when it's one of the options
#[plugin_fn]
pub fn initialize_toolchain(
    Json(_): Json<InitializeToolchainInput>,
) -> FnResult<Json<InitializeToolchainOutput>> {
    Ok(Json(InitializeToolchainOutput {
        prompts: vec![SettingPrompt::new(
            "testAddedFor",
            "Which toolchain is this added for?",
            PromptType::Select {
                default_index: 0,
                options: vec![
                    json::Value::String("none".into()),
                    json::Value::String("tc-tier3-tool".into()),
                ],
            },
        )],
        ..Default::default()
    }))
}

fn is_testing_deps_workspace(path: &VirtualPath) -> bool {
    let outer = path.to_real_path().unwrap().unwrap();

    // The guest resolves paths with Unix semantics, while real paths from
    // a Windows host contain backslashes, so `file_name` cannot split on
    // them. Extract the last component by handling both separators.
    outer
        .to_string_lossy()
        .rsplit(['/', '\\'])
        .find(|value| !value.is_empty())
        .is_some_and(|value| value == "in" || value == "in-root" || value == "out")
}

#[plugin_fn]
pub fn locate_dependencies_root(
    Json(input): Json<LocateDependenciesRootInput>,
) -> FnResult<Json<LocateDependenciesRootOutput>> {
    record_input(
        &input.context,
        &input.toolchain_config,
        "locate_dependencies_root",
        &input.starting_dir.to_string(),
        json::to_value(&input)?,
    )?;

    Ok(Json(locate_dependencies_root_from(
        &input.context,
        &input.starting_dir,
        &input.toolchain_config,
    )?))
}

/// Locate the root of a starting directory, which `tc-tier2-batch` also
/// calls for each of its starting directories.
pub fn locate_dependencies_root_from(
    context: &MoonContext,
    starting_dir: &VirtualPath,
    toolchain_config: &json::Value,
) -> FnResult<LocateDependenciesRootOutput> {
    // Like a real plugin, locate the root from the project, by traversing
    // upwards to the closest `tc.lock`. When the root has a `tc.root.cfg`,
    // it's a workspace, with a member glob on each line. Tests opt in via
    // toolchain config, as other tests rely on the working dir below.
    if toolchain_config
        .get("testLocateRoots")
        .and_then(|value| value.as_bool())
        .unwrap_or_default()
    {
        let Some(root) = locate_root(starting_dir, "tc.lock") else {
            return Ok(LocateDependenciesRootOutput::default());
        };

        let members_file = root.join("tc.root.cfg");
        let members = if members_file.exists() {
            Some(
                fs::read_to_string(&members_file)?
                    .lines()
                    .map(|line| line.trim())
                    .filter(|line| !line.is_empty())
                    .map(|line| line.to_owned())
                    .collect(),
            )
        } else {
            None
        };

        return Ok(LocateDependenciesRootOutput {
            members,
            root: Some(root),
        });
    }

    // Working dir is set to the project root.
    let cwd = context.working_dir.clone();

    // Testing the `dep-workspace` fixture. The "in" project
    // is in the workspace, while "out" is not.
    let is_deps_workspace = is_testing_deps_workspace(&cwd);

    Ok(LocateDependenciesRootOutput {
        members: if is_deps_workspace {
            Some(vec!["in".into()])
        } else {
            None
        },
        // We need a root for the `InstallDependencies`
        // action to work, otherwise it aborts early
        root: Some(if is_deps_workspace {
            context.workspace_root.clone()
        } else {
            cwd
        }),
    })
}

// Test lockfiles have a `name@version` per line, so that tests can hash
// locked dependencies. Other lines are ignored.
#[plugin_fn]
pub fn parse_lock(Json(input): Json<ParseLockInput>) -> FnResult<Json<ParseLockOutput>> {
    let mut output = ParseLockOutput::default();

    record_input(
        &input.context,
        &input.toolchain_config,
        "parse_lock",
        &input.path.to_string_lossy(),
        json::to_value(&input)?,
    )?;

    for line in fs::read_to_string(&input.path)?.lines() {
        if let Some((name, version)) = line.trim().split_once('@')
            && !name.is_empty()
        {
            output
                .dependencies
                .entry(name.into())
                .or_default()
                .push(LockDependency {
                    version: Some(VersionSpec::parse(version)?),
                    ..Default::default()
                });
        }
    }

    Ok(Json(output))
}

// Test manifests have a `<kind> <name> <version>` per line, so that tests can
// hash dependencies, where the kind is `dep`, `dev-dep`, `build-dep`, or
// `inheritable-dep`, and the version may be `inherited`, or a `path:<path>`
// or `url:<url>` without a version. A `name <name>` line is the package's
// name. Other lines (like the member globs of `tc.root.cfg`) are ignored.
#[plugin_fn]
pub fn parse_manifest(
    Json(input): Json<ParseManifestInput>,
) -> FnResult<Json<ParseManifestOutput>> {
    let mut output = ParseManifestOutput::default();

    record_input(
        &input.context,
        &input.toolchain_config,
        "parse_manifest",
        &input.path.to_string_lossy(),
        json::to_value(&input)?,
    )?;

    for line in fs::read_to_string(&input.path)?.lines() {
        if let ["name", name] = line.split_whitespace().collect::<Vec<_>>()[..] {
            output.name = Some(name.into());
            continue;
        }

        let [kind, name, version] = line.split_whitespace().collect::<Vec<_>>()[..] else {
            continue;
        };

        let deps = match kind {
            "dep" => &mut output.dependencies,
            "dev-dep" => &mut output.dev_dependencies,
            "build-dep" => &mut output.build_dependencies,
            "inheritable-dep" => &mut output.inheritable_dependencies,
            _ => continue,
        };

        deps.insert(
            name.into(),
            if version == "inherited" {
                ManifestDependency::inherited()
            } else if let Some(path) = version.strip_prefix("path:") {
                ManifestDependency::path(path.into())
            } else if let Some(url) = version.strip_prefix("url:") {
                ManifestDependency::url(url.into())
            } else {
                ManifestDependency::new(UnresolvedVersionSpec::parse(version)?)
            },
        );
    }

    Ok(Json(output))
}

#[plugin_fn]
pub fn install_dependencies(
    Json(input): Json<InstallDependenciesInput>,
) -> FnResult<Json<InstallDependenciesOutput>> {
    let mut output = InstallDependenciesOutput::default();

    record_input(
        &input.context,
        &input.toolchain_config,
        "install_dependencies",
        &input.root.to_string_lossy(),
        json::to_value(&input)?,
    )?;

    // Write a marker file so that tests can detect if/when this function
    // was called, primarily for pipeline abort/dispatch scenarios
    if input
        .toolchain_config
        .get("testInstallMarker")
        .and_then(|value| value.as_bool())
        .unwrap_or_default()
    {
        let marker = input
            .context
            .workspace_root
            .join(".moon/cache/tcInstallDependencies");

        if let Some(parent) = marker.parent() {
            fs::create_dir_all(&parent)?;
        }

        fs::write(&marker, "")?;
    }

    // Report the installed state when a test sets it, otherwise moon
    // falls back to checking for the vendor directory
    output.installed = input
        .toolchain_config
        .get("testInstalled")
        .and_then(|value| value.as_bool());

    // Only return commands when a test opts in via toolchain config,
    // otherwise unrelated tests would execute real processes
    if input
        .toolchain_config
        .get("testInstallCommands")
        .and_then(|value| value.as_bool())
        .unwrap_or_default()
    {
        output.install_command =
            Some(ExecCommand::new(ExecCommandInput::pipe("git", ["--version"])).label("install"));
        output.dedupe_command =
            Some(ExecCommand::new(ExecCommandInput::pipe("git", ["--version"])).label("dedupe"));
    }

    // Rewrite (or create) the lockfile like a package manager does, with a
    // command that exists on every OS. Running it again doesn't change it
    let writes_lockfile = |setting: &str, key: &str| {
        input
            .toolchain_config
            .get(setting)
            .and_then(|value| value.as_bool())
            .unwrap_or_default()
            .then(|| {
                ExecCommand::new(ExecCommandInput::pipe(
                    "git",
                    ["config", "--file", "tc.lock", key, "true"],
                ))
            })
    };

    if let Some(command) = writes_lockfile("testInstallWritesLockfile", "lock.installed") {
        output.install_command = Some(command.label("install"));
    }

    if let Some(command) = writes_lockfile("testDedupeWritesLockfile", "lock.deduped") {
        output.dedupe_command = Some(command.label("dedupe"));
    }

    Ok(Json(output))
}

#[plugin_fn]
pub fn extend_command(
    Json(input): Json<ExtendCommandInput>,
) -> FnResult<Json<ExtendCommandOutput>> {
    record_input(
        &input.context,
        &input.toolchain_config,
        "extend_command",
        &format!("{} {}", input.command, input.current_dir),
        json::to_value(&input)?,
    )?;

    Ok(Json(ExtendCommandOutput::default()))
}

#[plugin_fn]
pub fn extend_task_command(
    Json(input): Json<ExtendTaskCommandInput>,
) -> FnResult<Json<ExtendTaskCommandOutput>> {
    let mut output = ExtendTaskCommandOutput::default();

    record_input(
        &input.context,
        &input.toolchain_config,
        "extend_task_command",
        input.task.target.as_str(),
        json::to_value(&input)?,
    )?;

    match input.task.target.get_task_id().unwrap() {
        "command" => {
            output.command = Some("new-command".into());
        }
        "args-empty" => {
            output.args = Some(Extend::Empty);
        }
        "args-append" => {
            output.args = Some(Extend::Append(vec!["new".into(), "arg".into()]));
        }
        "args-prepend" => {
            output.args = Some(Extend::Prepend(vec!["new".into(), "arg".into()]));
        }
        "args-replace" => {
            output.args = Some(Extend::Replace(vec!["new".into(), "arg".into()]));
        }
        "env" => {
            output
                .env
                .insert("EXTENDED_VAR".into(), get_plugin_id()?.to_string());
        }
        "env-remove" => {
            output.env_remove.push("REMOVE_VAR".into());
        }
        "path" => {
            output.paths.push("/extended/path".into());
        }
        "test-ext-and-tc" => {
            output.args = Some(Extend::Append(vec!["from-tc".into()]));
            output.env.insert("FROM_TC".into(), "original".into());
        }
        _ => {}
    };

    Ok(Json(output))
}

#[plugin_fn]
pub fn extend_task_script(
    Json(input): Json<ExtendTaskScriptInput>,
) -> FnResult<Json<ExtendTaskScriptOutput>> {
    let mut output = ExtendTaskScriptOutput::default();

    record_input(
        &input.context,
        &input.toolchain_config,
        "extend_task_script",
        input.task.target.as_str(),
        json::to_value(&input)?,
    )?;

    match input.task.target.get_task_id().unwrap() {
        "env" => {
            output
                .env
                .insert("EXTENDED_VAR".into(), get_plugin_id()?.to_string());
        }
        "env-remove" => {
            output.env_remove.push("REMOVE_VAR".into());
        }
        "path" => {
            output.paths.push("/extended/path".into());
        }
        "script" => {
            output.script = Some(format!("wrapped=$({})", input.script));
        }
        _ => {}
    };

    Ok(Json(output))
}
