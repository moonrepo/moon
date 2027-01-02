use moon_actions::operations::{sync_vcs_hooks, unsync_vcs_hooks};
use moon_test_utils::WorkspaceMocker;
use moon_vcs_hooks::STATE_KEY;
use starbase_sandbox::{Sandbox, create_empty_sandbox};
use starbase_utils::json::serde_json;
use std::fs;
use std::path::PathBuf;

const ONE: &[(&str, &str)] = &[("pre-commit", "echo ONE")];
const TWO: &[(&str, &str)] = &[("pre-commit", "echo TWO")];
const NONE: &[(&str, &str)] = &[];

struct HooksSandbox {
    sandbox: Sandbox,
}

impl HooksSandbox {
    fn new() -> Self {
        let sandbox = create_empty_sandbox();
        sandbox.enable_git();

        Self { sandbox }
    }

    fn create_workspace(&self, hooks: &[(&str, &str)]) -> WorkspaceMocker {
        WorkspaceMocker::new(self.sandbox.path()).update_workspace_config(|config| {
            config.vcs.sync = true;
            config.vcs.hooks = hooks
                .iter()
                .map(|(name, command)| (name.to_string(), vec![command.to_string()]))
                .collect();
        })
    }

    /// Sync like a new moon process would, and return whether hooks were generated.
    async fn sync(&self, hooks: &[(&str, &str)], force: bool) -> bool {
        let app_context = self.create_workspace(hooks).mock_app_context();

        sync_vcs_hooks(&app_context, force).await.unwrap()
    }

    fn hook_path(&self, name: &str) -> PathBuf {
        // The Bash file only calls the PowerShell file on Windows
        self.sandbox
            .path()
            .join(".moon/hooks")
            .join(if cfg!(windows) {
                format!("{name}.ps1")
            } else {
                name.to_owned()
            })
    }

    fn has_hook(&self, name: &str, command: &str) -> bool {
        fs::read_to_string(self.hook_path(name)).is_ok_and(|content| content.contains(command))
    }
}

mod sync_vcs_hooks {
    use super::*;

    // Like switching between branches with different hooks
    #[tokio::test(flavor = "multi_thread")]
    async fn generates_when_returning_to_previous_hooks() {
        let hooks = HooksSandbox::new();

        assert!(hooks.sync(ONE, false).await);
        assert!(hooks.has_hook("pre-commit", "echo ONE"));

        assert!(hooks.sync(TWO, false).await);
        assert!(hooks.has_hook("pre-commit", "echo TWO"));

        assert!(hooks.sync(ONE, false).await);
        assert!(hooks.has_hook("pre-commit", "echo ONE"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn removes_when_returning_to_no_hooks() {
        let hooks = HooksSandbox::new();

        for _ in 0..3 {
            hooks.sync(ONE, false).await;
            assert!(hooks.has_hook("pre-commit", "echo ONE"));

            hooks.sync(NONE, false).await;
            assert!(!hooks.hook_path("pre-commit").exists());
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn skips_when_unchanged() {
        let hooks = HooksSandbox::new();

        assert!(hooks.sync(ONE, false).await);

        // Would be overwritten if generated again
        fs::write(hooks.hook_path("pre-commit"), "modified").unwrap();

        assert!(!hooks.sync(ONE, false).await);
        assert!(hooks.has_hook("pre-commit", "modified"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn generates_when_deleted_from_disk() {
        let hooks = HooksSandbox::new();

        assert!(hooks.sync(ONE, false).await);

        fs::remove_file(hooks.hook_path("pre-commit")).unwrap();

        assert!(hooks.sync(ONE, false).await);
        assert!(hooks.has_hook("pre-commit", "echo ONE"));
        assert!(!hooks.sync(ONE, false).await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn tracks_forced_hooks() {
        let hooks = HooksSandbox::new();

        assert!(hooks.sync(ONE, false).await);
        assert!(hooks.sync(TWO, true).await);
        assert!(hooks.has_hook("pre-commit", "echo TWO"));
        assert!(!hooks.sync(TWO, false).await);

        assert!(hooks.sync(ONE, false).await);
        assert!(hooks.has_hook("pre-commit", "echo ONE"));

        // Force always generates
        assert!(hooks.sync(ONE, true).await);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn generates_after_cleaning() {
        let hooks = HooksSandbox::new();

        assert!(hooks.sync(ONE, false).await);

        unsync_vcs_hooks(&hooks.create_workspace(ONE).mock_app_context())
            .await
            .unwrap();

        assert!(!hooks.hook_path("pre-commit").exists());
        assert!(hooks.sync(ONE, false).await);
        assert!(hooks.has_hook("pre-commit", "echo ONE"));
    }

    // From a moon version that didn't store the last hash
    #[tokio::test(flavor = "multi_thread")]
    async fn generates_once_for_an_older_state() {
        let hooks = HooksSandbox::new();

        assert!(hooks.sync(ONE, false).await);

        hooks
            .create_workspace(ONE)
            .mock_app_context()
            .cache_engine
            .objects_storage
            .save_state(
                STATE_KEY,
                &serde_json::json!({
                    "hookNames": ["pre-commit"],
                    "relativeHooksDir": ".moon/hooks",
                }),
            )
            .await
            .unwrap();

        assert!(hooks.sync(ONE, false).await);
        assert!(!hooks.sync(ONE, false).await);
        assert!(hooks.has_hook("pre-commit", "echo ONE"));
    }
}
