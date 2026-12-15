use crate::session::MoonSession;
use moon_common::format_error_chain;
use moon_daemon::AtomicDaemonState;
use tokio::task::JoinHandle;
use tracing::{debug, warn};

impl MoonSession {
    pub fn download_extensions(&self) {
        debug!("Downloading extensions");

        let session = self.clone();

        tokio::spawn(async move {
            if let Ok(registry) = session.get_extension_registry().await {
                let _ = registry.load_all().await;
            }
        });
    }

    pub fn download_toolchains(&self) {
        debug!("Downloading toolchains");

        let session = self.clone();

        tokio::spawn(async move {
            if let Ok(registry) = session.get_toolchain_registry().await {
                let _ = registry.load_all().await;
            }
        });
    }

    pub fn rebuild_context(&self, state: AtomicDaemonState) -> JoinHandle<()> {
        let session = self.clone();

        tokio::spawn(async move {
            if let Ok(app_context) = session.get_app_context().await {
                let mut state = state.write().await;
                state.app_context = app_context;
            }
        })
    }

    /// Load the graphs for the first time. This doesn't update the context, as a
    /// config may change while loading, which has updated the context already.
    pub fn load_graphs(&self, state: AtomicDaemonState) -> JoinHandle<()> {
        debug!("Loading project and task graphs");

        let session = self.clone();

        tokio::spawn(async move {
            match session.get_workspace_graph().await {
                Ok(graph) => {
                    state.write().await.workspace_graph = graph;
                }
                Err(error) => {
                    warn!(
                        error = format_error_chain(&error),
                        "Failed to load project and task graphs"
                    );
                }
            }
        })
    }

    pub fn rebuild_graphs(&self, state: AtomicDaemonState) -> JoinHandle<()> {
        debug!("Rebuilding project and task graphs");

        let session = self.clone();

        tokio::spawn(async move {
            if let Ok(graph) = session.get_workspace_graph().await
                && let Ok(app_context) = session.get_app_context().await
            {
                let mut state = state.write().await;
                state.app_context = app_context;
                state.workspace_graph = graph;
            }
        })
    }

    pub fn reset_components(&mut self) {
        debug!("Resetting registries and graphs cache");

        self.extension_registry.take();
        self.toolchain_registry.take();
        self.project_graph.take();
        self.task_graph.take();
        self.workspace_graph.take();
    }

    pub fn reset_vcs(&mut self) {
        debug!("Resetting VCS adapter");

        self.vcs_adapter.take();
    }
}
