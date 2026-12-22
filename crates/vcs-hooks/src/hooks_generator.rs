use moon_app_context::AppContext;
use moon_cache_item::cache_item;
use moon_common::{
    color, is_docker,
    path::{PathExt, WorkspaceRelativePathBuf},
};
use moon_config::{VcsConfig, VcsHookFormat};
use moon_vcs::VcsHookEnvironment;
use regex::Regex;
use starbase_utils::fs;
use std::path::Path;
use std::sync::LazyLock;
use tracing::{debug, instrument, warn};

static ARG_VAR_PATTERN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\$(ARG\d+)").unwrap());

pub const STATE_KEY: &str = "VcsHooks";

pub enum ShellType {
    Bash,
    Pwsh,
    PowerShell,
}

impl ShellType {
    // Determine whether we should use Bash or PowerShell as the hook file format.
    // On Unix machines, always use Bash. On Windows, scan PATH for applicable PowerShell.
    pub fn detect() -> Self {
        #[cfg(not(windows))]
        {
            ShellType::Bash
        }

        #[cfg(windows)]
        if system_env::is_command_on_path("pwsh") {
            ShellType::Pwsh
        } else {
            ShellType::PowerShell
        }
    }
}

cache_item!(
    pub struct HooksState {
        pub hook_names: Vec<String>,
        pub relative_hooks_dir: Option<WorkspaceRelativePathBuf>,
    }
);

pub struct HooksGenerator<'app> {
    app_context: &'app AppContext,
    config: &'app VcsConfig,
    shell: ShellType,
}

impl<'app> HooksGenerator<'app> {
    pub fn new(app_context: &'app AppContext, config: &'app VcsConfig) -> Self {
        Self {
            app_context,
            config,
            shell: ShellType::detect(),
        }
    }

    #[instrument(skip_all)]
    pub async fn cleanup(self) -> miette::Result<()> {
        debug!("Cleaning up {} hooks", self.config.client);

        let mut state = self.load_state().await?;
        let has_previous_state = state.relative_hooks_dir.is_some() || !state.hook_names.is_empty();

        if !has_previous_state {
            return Ok(());
        }

        if self.app_context.vcs.is_enabled() {
            self.app_context.vcs.teardown_hooks().await?;
        }

        if let Some(dir) = &state.relative_hooks_dir {
            let hooks_dir = dir.to_logical_path(&self.app_context.workspace_root);

            self.remove_hook_files(&hooks_dir, &state.hook_names)?;

            // Only remove the directory itself when moon owns it. State from
            // older moon versions may reference a directory managed by another
            // tool (husky, lefthook, etc), which we should not delete!
            if (dir == ".moon/hooks" || dir == ".config/moon/hooks") && hooks_dir.exists() {
                fs::remove_dir_all(hooks_dir)?;
            }
        }

        state.hook_names.clear();
        state.relative_hooks_dir = None;

        self.save_state(&state).await?;

        Ok(())
    }

    async fn cleanup_previous_state(&self) -> miette::Result<HooksState> {
        let state = self.load_state().await?;

        if let Some(dir) = &state.relative_hooks_dir {
            self.remove_hook_files(
                &dir.to_logical_path(&self.app_context.workspace_root),
                &state.hook_names,
            )?;
        }

        Ok(state)
    }

    #[instrument(skip_all)]
    pub async fn generate(self) -> miette::Result<bool> {
        let vcs = &self.app_context.vcs;

        if !self.has_hooks_to_generate() {
            self.cleanup().await?;

            return Ok(false);
        }

        // Do not generate if there is no `.git` folder, otherwise this
        // will create an invalid `.git` folder, which in turn enables moon caching
        // and causes downstream issues!
        if !vcs.is_enabled() {
            if is_docker() {
                warn!(
                    "In a Docker container/image and .git does not exist, not generating {} hooks",
                    self.config.client
                );
            } else {
                debug!(
                    "Not generating {} hooks as .git does not exist",
                    self.config.client
                );
            }

            return Ok(false);
        }

        let Some(env) = vcs.setup_hooks().await? else {
            return Ok(false);
        };

        let mut state = self.cleanup_previous_state().await?;

        debug!("Generating {} hooks", self.config.client);

        self.create_hook_files(&env)?;

        state.hook_names = self.config.hooks.keys().cloned().collect();
        state.relative_hooks_dir = env
            .hooks_dir
            .relative_to(&self.app_context.workspace_root)
            .ok();

        self.save_state(&state).await?;

        Ok(true)
    }

    async fn load_state(&self) -> miette::Result<HooksState> {
        self.app_context
            .cache_engine
            .objects_storage
            .load_state(STATE_KEY)
            .await
    }

    async fn save_state(&self, state: &HooksState) -> miette::Result<()> {
        self.app_context
            .cache_engine
            .objects_storage
            .save_state(STATE_KEY, state)
            .await
    }

    pub async fn verify_hooks_exist(&self) -> miette::Result<bool> {
        let Some(dir) = self.load_state().await?.relative_hooks_dir else {
            return Ok(false);
        };

        let hooks_dir = dir.to_logical_path(&self.app_context.workspace_root);
        let verify_powershell = !self.is_bash_format();

        for (hook_name, commands) in &self.config.hooks {
            if commands.is_empty() {
                continue;
            }

            if !hooks_dir.join(hook_name).exists() {
                return Ok(false);
            }

            if verify_powershell && !hooks_dir.join(format!("{hook_name}.ps1")).exists() {
                return Ok(false);
            }
        }

        Ok(true)
    }

    fn create_hook_files(&self, env: &VcsHookEnvironment) -> miette::Result<()> {
        for (hook_name, commands) in &self.config.hooks {
            if !commands.is_empty() {
                self.create_hook_file(env, hook_name, commands)?;
            }
        }

        Ok(())
    }

    fn create_hook_file(
        &self,
        env: &VcsHookEnvironment,
        hook_name: &str,
        commands: &[String],
    ) -> miette::Result<()> {
        let hook = self.format_hook_file(commands)?;

        // Bash only
        if self.is_bash_format() {
            let hook_path = env.hooks_dir.join(hook_name);

            debug!(file = ?hook_path, "Creating Bash {} hook", color::file(hook_name));

            self.write_file(&hook_path, hook)?;
        }
        // Bash + PowerShell
        else {
            let hook_path = env.hooks_dir.join(format!("{hook_name}.ps1"));

            debug!(file = ?hook_path, "Creating PowerShell {} hook", color::file(hook_name));

            self.write_file(&hook_path, hook)?;

            // Create a bash hook to call the PowerShell script
            let bash_hook_path = env.hooks_dir.join(hook_name);

            // Prefer a path relative from the working directory, which is
            // where hooks are executed from, but fall back to the absolute
            // path when the hooks directory is outside of it
            let script_path = match hook_path.relative_to(&env.working_dir) {
                Ok(rel_path) => rel_path.to_string(),
                Err(_) => hook_path.to_string_lossy().to_string(),
            };

            self.write_file(
                &bash_hook_path,
                format!(
                    "#!/bin/sh\n{} -NoLogo -NoProfile -ExecutionPolicy Bypass -File \"{script_path}\" \"$@\"",
                    if matches!(self.shell, ShellType::Pwsh) {
                        "pwsh.exe"
                    } else {
                        "powershell.exe"
                    },
                ),
            )?;
        }

        Ok(())
    }

    fn format_hook_file(&self, commands: &[String]) -> miette::Result<String> {
        let mut contents = vec![];

        if self.is_bash_format() {
            contents.extend([
                "#!/usr/bin/env bash",
                "set -eo pipefail",
                "",
                "for (( i=0; i <= $#; i++ )); do",
                "  declare -x \"ARG$i\"=\"${!i}\"",
                "done",
                "",
            ]);
        } else {
            contents.extend([
                if matches!(self.shell, ShellType::Pwsh) {
                    "#!/usr/bin/env pwsh"
                } else {
                    "#!/usr/bin/env powershell"
                },
                "$ErrorActionPreference = 'Stop'",
                // https://learn.microsoft.com/en-us/powershell/scripting/learn/experimental-features?view=powershell-7.4#psnativecommanderroractionpreference
                "$PSNativeCommandErrorActionPreference = $true",
                "",
                "Set-Item -Path \"Env:ARG0\" -Value \"$PSCommandPath\"",
                "for ($i = 0; $i -lt $args.Count; $i++) {",
                "  Set-Item -Path \"Env:ARG$($i + 1)\" -Value \"$($args[$i])\"",
                "}",
                "",
            ]);
        }

        contents.extend([
            "# Automatically generated by moon. DO NOT MODIFY!",
            "# https://titon.dev/moon/docs/guides/vcs-hooks",
            "",
        ]);

        for command in commands {
            contents.push(command);

            // https://github.com/moonrepo/moon/issues/1761
            if !self.is_bash_format() {
                contents.extend([
                    "",
                    "if ($LASTEXITCODE -ne 0) {",
                    "  exit $LASTEXITCODE",
                    "}",
                    "",
                ]);
            }
        }

        contents.push("\n");

        let mut content = contents.join("\n");

        if !self.is_bash_format() {
            // Only rewrite the variables that we inject (ARG0, ARG1, etc),
            // otherwise user variables like $ARGS would also be mangled
            content = ARG_VAR_PATTERN
                .replace_all(&content, "$$env:$1")
                .to_string();
        }

        Ok(content)
    }

    fn remove_hook_files(&self, hooks_dir: &Path, hook_names: &[String]) -> miette::Result<()> {
        for hook_name in hook_names {
            let hook_path = hooks_dir.join(hook_name);
            let powershell_hook_path = hooks_dir.join(format!("{hook_name}.ps1"));

            if hook_path.exists() {
                debug!(file = ?hook_path, "Removing {} hook", color::file(hook_name));

                fs::remove_file(&hook_path)?;
            }

            if powershell_hook_path.exists() {
                debug!(
                    file = ?powershell_hook_path,
                    "Removing {} hook",
                    color::file(format!("{hook_name}.ps1"))
                );

                fs::remove_file(powershell_hook_path)?;
            }
        }

        Ok(())
    }

    fn has_hooks_to_generate(&self) -> bool {
        self.config
            .hooks
            .values()
            .any(|commands| !commands.is_empty())
    }

    fn is_bash_format(&self) -> bool {
        self.config.hook_format == VcsHookFormat::Bash || matches!(self.shell, ShellType::Bash)
    }

    fn write_file(&self, path: impl AsRef<Path>, contents: String) -> miette::Result<()> {
        let path = path.as_ref();

        fs::write_file(path, contents)?;
        fs::update_perms(path, Some(0o0775))?;

        Ok(())
    }
}
