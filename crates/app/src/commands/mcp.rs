use crate::session::{MoonSession, SessionResult};
use clap::Args;
use miette::IntoDiagnostic;
use moon_mcp::{SdkResult, run_mcp};
use moon_process::SignalListener;
use tokio::task::JoinHandle;
use tracing::instrument;

#[derive(Args, Clone, Debug)]
pub struct McpArgs {}

#[instrument(skip(session))]
pub async fn mcp(session: MoonSession, _args: McpArgs) -> SessionResult {
    let app_context = session.get_app_context().await?;
    let workspace_graph = session.get_workspace_graph().await?;
    let mut listener = ProcessRegistry::instance().receive_signal();

    tokio::select! {
        // The server stops once stdin is closed, which is how a client
        // shuts down a stdio MCP server, even one that was killed
        result = run_mcp(app_context, workspace_graph) => {
            result.map_err(|error| miette::miette!("{error}"))?;

    let handle: JoinHandle<miette::Result<()>> = tokio::spawn(async move {
        let mut listener = SignalListener::subscribe();

        if listener.recv().await.is_ok() {
            handle_server.abort();

            // Need to await it so the abort registers!
            let _ = handle_server.await;
        }

        // stdin is read on a blocking thread that can't be cancelled, and the
        // runtime waits for that thread when shutting down, so exit immediately
        _ = listener.recv() => {
            std::process::exit(0);
        }
    }

    Ok(None)
}
