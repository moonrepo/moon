use super::exec::*;
use crate::app_options::SummaryOption;
use crate::session::{MoonSession, SessionResult};
use clap::Args;
use moon_app_macros::{with_affected_args, with_shared_exec_args};
use moon_task::TargetLocator;
use tracing::instrument;

#[with_affected_args(always_affected)]
#[with_shared_exec_args]
#[derive(Args, Clone, Debug)]
pub struct CiArgs {
    #[arg(help = "List of explicit task targets to run")]
    targets: Vec<TargetLocator>,
}

#[instrument(skip(session))]
pub async fn ci(session: MoonSession, args: CiArgs) -> SessionResult {
    exec(session, {
        let mut exec = args.to_exec_args();
        args.apply_affected_to_exec_args(&mut exec);

        exec.targets = args.targets.clone();
        exec.all_tasks = true;
        exec.on_failure = OnFailure::Continue;
        exec.ignore_ci_checks = false;
        exec.ci = Some(true);

        // Show full output in CI
        if exec.summary.is_none() {
            exec.summary = Some(Some(SummaryOption::Detailed));
        }

        exec
    })
    .await
}
