use crate::app_options::AffectedOption;
// use crate::app_error::AppError;
use crate::helpers::run_action_pipeline;
use crate::prompts::select_targets;
use crate::queries::changed_files::{QueryChangedFilesOptions, query_changed_files};
use crate::session::{MoonSession, SessionResult};
use ci_env::CiOutput;
use clap::{Args, ValueEnum};
use iocraft::prelude::element;
use moon_action::Action;
use moon_action_context::ActionContext;
use moon_action_graph::{ActionGraph, ActionGraphBuilderOptions, BuildOutput, RunRequirements};
use moon_affected::Depth;
use moon_app_macros::{with_affected_args, with_shared_exec_args};
use moon_cache::CacheMode;
use moon_common::{apply_style_tags, is_ci, is_test_env, path::WorkspaceRelativePathBuf};
use moon_console::ui::{Container, Notice, SelectOption, SelectProps, StyledText, Variant};
use moon_console::{Console, Level};
use moon_exec_plan::{ExecutionPlan, TargetsBlock};
use moon_task::{Target, TargetLocator};
use moon_vcs::ChangedStatus;
use petgraph::graph::NodeIndex;
use rustc_hash::{FxHashMap, FxHashSet};
use starbase_utils::json;
use std::fmt;
use tracing::{debug, instrument, warn};

#[derive(Clone, Debug, Default, PartialEq, ValueEnum)]
pub enum OnFailure {
    #[default]
    Bail,
    Continue,
}

impl fmt::Display for OnFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> Result<(), fmt::Error> {
        write!(
            f,
            "{}",
            match self {
                Self::Bail => "bail",
                Self::Continue => "continue",
            }
        )
    }
}

#[with_affected_args]
#[with_shared_exec_args(passthrough)]
#[derive(Args, Clone, Debug, Default)]
pub struct ExecArgs {
    #[arg(help = "List of task targets to execute in the action pipeline")]
    pub targets: Vec<TargetLocator>,

    #[arg(
        long,
        help = "Execute the pipeline as if it's a CI environment",
        default_missing_value = "true",
        num_args=0..=1
    )]
    pub ci: Option<bool>,

    #[arg(
        long,
        help = "Ignore \"run in CI\" task checks",
        help_heading = super::HEADING_WORKFLOW,
    )]
    pub ignore_ci_checks: bool,

    #[arg(
        long,
        env = "MOON_ON_FAILURE",
        help = "When a task fails, either bail the pipeline, or continue executing",
        help_heading = super::HEADING_WORKFLOW,
        default_value_t,
    )]
    pub on_failure: OnFailure,

    #[arg(
        long,
        help = "Filter tasks based on the result of a query",
        help_heading = super::HEADING_WORKFLOW,
    )]
    pub query: Option<String>,

    // Select all tasks when neither the command line nor the execution plan
    // define targets, instead of prompting for them (like `moon ci`)
    #[arg(skip)]
    pub all_tasks: bool,

    // Skip persistent tasks when the targets were not explicitly requested,
    // and were determined by the command instead (like `moon ci` and `moon check`)
    #[arg(skip)]
    pub skip_persistent: bool,
}

#[instrument(skip(session))]
pub async fn exec(session: MoonSession, mut args: ExecArgs) -> SessionResult {
    let mut plan = ExecutionPlan::default();

    // Load the execution plan if provided
    if let Some(rel_plan_path) = &args.plan {
        let plan_path = if rel_plan_path.is_absolute() {
            rel_plan_path.to_path_buf()
        } else {
            session.working_dir.join(rel_plan_path)
        };

        debug!(plan = ?plan_path, "Received an execution plan, attempting to load");

        plan = json::read_file(plan_path)?;
    };

    // Inherit CLI targets if the plan does not provide them
    if !args.targets.is_empty() {
        if plan.targets.is_empty() {
            plan.targets = TargetsBlock::Included(args.targets.clone());
        } else {
            warn!(
                "Targets were passed on the command line, but the provided execution plan already defines a list of targets!"
            );
        }
    }

    if plan.targets.is_empty() && args.all_tasks {
        let workspace_graph = session.get_workspace_graph().await?;

        plan.targets = TargetsBlock::Included(
            workspace_graph
                .get_tasks_unexpanded()?
                .into_iter()
                .map(|task| TargetLocator::Qualified(task.target.clone()))
                .collect(),
        );

        // Persistent tasks never complete, so only run them when another
        // task depends on them, as none of these have been requested
        args.skip_persistent = true;
    }

    // Otherwise prompt for a list of targets
    if plan.targets.is_empty() {
        let workspace_graph = session.get_workspace_graph().await?;

        let targets = select_targets(&session.console, &[], || {
            Ok(SelectProps {
                label: "Which task(s) to run?".into(),
                error: "No tasks available. Have they been configured?".into(),
                options: workspace_graph
                    .get_tasks_unexpanded()?
                    .into_iter()
                    .map(|task| {
                        SelectOption::new(&task.target).description_opt(task.description.clone())
                    })
                    .collect(),
                multiple: true,
                ..Default::default()
            })
        })
        .await?;

        plan.targets =
            TargetsBlock::Included(targets.into_iter().map(TargetLocator::Qualified).collect());
    }

    let executor = ExecWorkflow::new(session, args, plan)?;
    let exit_code = executor.execute().await?;

    Ok(exit_code)
}

pub struct ExecWorkflow {
    args: ExecArgs,
    console: Console,
    plan: ExecutionPlan,
    session: MoonSession,

    last_title: String,
    summary: Option<Level>,
    ui: CiOutput,

    /// Whether we should run affected logic or not
    affected: bool,

    /// Whether another job has a target that will run
    assigned_elsewhere: bool,

    /// Whether we should apply `runInCI` checks
    ci_check: bool,

    /// Tasks that were skipped by `runInCI` checks
    ci_skipped_targets: Vec<Target>,

    /// Are we in a CI environment?
    ci_env: bool,

    /// The current step in the process
    step: u8,

    /// Task targets inserted into the graph
    targets: FxHashMap<NodeIndex, Target>,

    /// Are we in a test environment?
    test_env: bool,
}

impl ExecWorkflow {
    pub fn new(session: MoonSession, args: ExecArgs, plan: ExecutionPlan) -> miette::Result<Self> {
        Ok(Self {
            affected: args
                .affected
                .as_ref()
                .is_some_and(|affected| match affected {
                    Some(inner) => inner.is_enabled(),
                    None => true, // No arg value
                })
                || plan.affected.is_some(),
            assigned_elsewhere: false,
            summary: args
                .summary
                .clone()
                .map(|sum| sum.unwrap_or_default().to_level()),
            ci_check: !plan
                .pipeline
                .ignore_ci_checks
                .unwrap_or(args.ignore_ci_checks),
            ci_skipped_targets: vec![],
            ci_env: plan.pipeline.ci.or(args.ci).unwrap_or_else(is_ci),
            console: session.get_console()?,
            session,
            step: 0,
            targets: FxHashMap::default(),
            test_env: is_test_env(),
            args,
            ui: ci_env::get_output().unwrap_or(CiOutput {
                close_log_group: "",
                open_log_group: "▮▮▮▮ {name}",
            }),
            last_title: String::new(),
            plan,
        })
    }

    pub async fn execute(mut self) -> miette::Result<Option<u8>> {
        // Force cache to update using write-only mode. We don't disable
        // affected tracking here, otherwise `affectedFiles` would receive no
        // files when combined with `--affected --force`. Instead, forcing only
        // bypasses the affected *selection* filter (see `skip_affected` below),
        // so unaffected tasks still run while affected files are still passed.
        if self.args.force {
            self.session
                .get_cache_engine()?
                .force_mode(CacheMode::Write);
        }

        // Step 1
        let changed_files = self.load_changed_files().await?;

        // Step 2
        let (action_context, action_graph) = self.build_action_graph(changed_files).await?;

        if self.targets.is_empty() && self.assigned_elsewhere {
            let message = "No tasks to run in this job, as other jobs run all of them.";

            if self.console.out.is_quiet() {
                debug!("{message}");
            } else {
                self.console.render_err(element! {
                    Container {
                        Notice(variant: Variant::Info) {
                            StyledText(content: message)
                        }
                    }
                })?;
            }

            return Ok(None);
        }

        if self.targets.is_empty() {
            if self.affected && self.console.out.is_quiet() {
                debug!("No tasks affected by changed files, skipping action pipeline");

                return Ok(None);
            }

            let status = self.get_status();
            let targets = self.get_targets();

            let message = if self.affected {
                if status.is_empty() {
                    "No tasks affected by changed files.".to_string()
                } else {
                    format!(
                        "No tasks affected by changed files with status {}.",
                        status
                            .iter()
                            .map(|item| format!("<symbol>{item}</symbol>"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                }
            } else {
                "No tasks found.".to_string()
            };

            self.console.render_err(element! {
                Container {
                    Notice(variant: Variant::Caution) {
                        StyledText(content: format!("{message} Unable to execute action pipeline."))

                        #(self.args.query.as_ref().map(|query| {
                            element! {
                                StyledText(content: format!("Using query <shell>{query}</shell>."))
                            }
                        }))

                        #((targets.len() < 15).then(|| {
                            element! {
                                StyledText(
                                    content: format!(
                                        "For targets {}.",
                                        targets
                                            .iter()
                                            .map(|target| format!("<id>{}</id>", target.as_str()))
                                            .collect::<Vec<_>>()
                                            .join(", ")
                                    )
                                )
                            }
                        }))

                        #(self.get_ci_skipped_message().map(|content| {
                            element! {
                                StyledText(content: content)
                            }
                        }))
                    }
                }
            })?;

            return Ok(if self.affected { None } else { Some(1) });
        }

        // Step 3
        self.display_affected(&action_context)?;

        // Step 4
        let results = self
            .execute_action_pipeline(action_context, action_graph)
            .await?;

        let targets = self.get_targets();
        let is_single_target = targets.len() == 1
            && targets
                .first()
                .is_some_and(|target| target.is_fully_qualified());

        let mut any_failed = false;
        // Set when the pipeline was stopped by a signal (130 / 143).
        let mut exit_code = self.session.exit_code.get();

        for result in &results {
            if !result.has_failed() || result.allow_failure {
                continue;
            }

            any_failed = true;

            if is_single_target
                && exit_code.is_none()
                && let Some(code) = result.get_exit_code()
                && code != 0
            {
                exit_code = u8::try_from(code).ok();
            }
        }

        if let Some(code) = exit_code {
            self.session.exit_code.set(code);

            return Ok(Some(code));
        }

        if any_failed {
            return Ok(Some(1));
        }

        Ok(None)
    }

    // Step 1
    async fn load_changed_files(&mut self) -> miette::Result<FxHashSet<WorkspaceRelativePathBuf>> {
        self.print_step("Loading changed files")?;

        let vcs = self.session.get_vcs_adapter()?;

        if !vcs.is_enabled() {
            self.affected = false;

            debug!("VCS not enabled, skipping changed and affected checks");

            return Ok(FxHashSet::default());
        }

        let mut base = self.get_base();
        let mut head = self.get_head();

        // If we're in CI, extract PR information for base and head
        if self.ci_env
            && !self.test_env
            && (base.is_none() || head.is_none())
            && let Some(env) = ci_env::get_environment()
        {
            let is_pr = env.request_id.is_some_and(|id| !id.is_empty());

            if base.is_none() {
                if env.base_revision.is_some() {
                    base = env.base_revision;
                } else if is_pr && env.base_branch.is_some() {
                    base = env.base_branch;
                }
            }

            if head.is_none() && env.head_revision.is_some() {
                head = env.head_revision;
            }
        }

        self.print(format!(
            "Base revision: <symbol>{}</symbol>",
            base.as_deref().unwrap_or("N/A")
        ))?;

        self.print(format!(
            "Head revision: <symbol>{}</symbol>",
            head.as_deref().unwrap_or("HEAD")
        ))?;

        let status = self.get_status();
        let stdin = self.get_stdin();

        if self.affected {
            self.print(format!(
                "Affected by changes: {}",
                if status.is_empty() {
                    "<symbol>all</symbol>".to_owned()
                } else {
                    status
                        .iter()
                        .map(|item| format!("<symbol>{item}</symbol>"))
                        .collect::<Vec<_>>()
                        .join(", ")
                }
            ))?;
        }

        let mut options = QueryChangedFilesOptions {
            default_branch: !self.test_env,
            base,
            head,
            local: !self.ci_env,
            status: status.to_owned(),
            stdin,
        };

        if let Some(source) = self
            .plan
            .affected
            .as_ref()
            .and_then(|aff| aff.source.as_ref())
        {
            options.apply_affected(&AffectedOption::String(source.into()));
        } else if let Some(Some(by)) = &self.args.affected {
            options.apply_affected(by);
        }

        let result = query_changed_files(&vcs, options).await?;

        // Without this check, the newlines in the file list
        // will cause the message to break out of the tracing debug!
        if self.should_print() {
            let mut files = result
                .files
                .iter()
                .map(|file| format!("\t<file>{}</file>", file.as_str()))
                .collect::<Vec<_>>();
            files.sort();

            self.print("Changed files:")?;
            self.print(files.join("\n"))?;
        }

        if result.shallow {
            // if self.ci_env {
            //     return Err(AppError::CiNoShallowHistory.into());
            // } else {
            self.affected = false;
            // }
        }

        Ok(result.files)
    }

    // Step 2
    async fn build_action_graph(
        &mut self,
        changed_files: FxHashSet<WorkspaceRelativePathBuf>,
    ) -> miette::Result<(ActionContext, ActionGraph)> {
        self.print_step("Building action graph")?;

        let mut action_graph_builder = if self.get_no_actions() {
            self.session
                .build_action_graph_with_options(ActionGraphBuilderOptions::new(false))
                .await?
        } else {
            self.session.build_action_graph().await?
        };

        if let Some(query_input) = &self.args.query {
            action_graph_builder.set_query(query_input)?;
        }

        // Always pass changed files, even if not checking affected,
        // as it's required for plugins, contexts, and more
        action_graph_builder.set_changed_files(changed_files);

        // Only track affected if enabled
        let affected_depth = self.get_affected_depth();
        let dependents = self.get_dependents();
        let no_dependencies = self.get_no_dependencies();

        if self.affected {
            action_graph_builder.track_affected(affected_depth, self.ci_env && self.ci_check);
        }

        // Always sync workspace in CI
        if self.ci_env {
            action_graph_builder.sync_workspace();
        }

        // Insert targets into the graph
        let job = self.get_job();
        let job_total = self.get_job_total();

        action_graph_builder.set_requirements(RunRequirements {
            ci: self.ci_env,
            ci_check: self.ci_check,
            no_dependencies,
            dependents,
            interactive: self.args.interactive,
            job,
            job_total,
            job_weights: self.plan.pipeline.job_weights.clone(),
            // Forcing runs tasks even when not affected, but still
            // tracks affected files for the `affectedFiles` option.
            skip_affected: !self.affected || self.args.force,
            skip_persistent: self.args.skip_persistent,
        });

        let request = action_graph_builder.run_tasks_with_plan(&self.plan);

        // Build the graph
        let BuildOutput {
            context: action_context,
            graph: action_graph,
            mut report,
        } = action_graph_builder.build().await?;
        let partition = report.take_partition(request).unwrap_or_default();
        let targets = self.get_targets();

        if let Some(index) = &job
            && let Some(total) = &job_total
        {
            self.print(format!("Job index: <property>{index}</property>"))?;
            self.print(format!("Job total: <property>{total}</property>"))?;
            self.print(format!(
                "Partition size: <property>{}</property>",
                partition.size.unwrap_or_default()
            ))?;
        }

        if self.affected {
            self.print(format!(
                "Affected depth: <property>{affected_depth}</property>"
            ))?;
        }

        self.print(format!("Dependents: <property>{dependents}</property>"))?;

        if no_dependencies {
            self.print("Skipping dependencies: <property>yes</property>")?;
        }

        self.print(format!(
            "Action count: <property>{}</property>",
            action_graph.get_node_count()
        ))?;

        self.print(format!(
            "Requested targets: <mutedlight>{}</mutedlight>",
            targets.len()
        ))?;

        for target in targets {
            self.print(format!("\t<label>{}</label>", target.as_str()))?;
        }

        self.print(format!(
            "Resolved targets: <mutedlight>{}</mutedlight>",
            partition.targets.len()
        ))?;

        for (_, target) in &partition.targets {
            self.print(format!("\t<id>{}</id>", target.as_str()))?;
        }

        self.targets.extend(partition.targets);
        self.assigned_elsewhere = partition.assigned_elsewhere;

        self.ci_skipped_targets = report.take_ci_skipped_targets().into_iter().collect();
        self.ci_skipped_targets
            .sort_by(|a, d| a.as_str().cmp(d.as_str()));

        Ok((action_context, action_graph))
    }

    // Step 3
    fn display_affected(&mut self, context: &ActionContext) -> miette::Result<()> {
        let Some(affected) = &context.affected else {
            return Ok(());
        };

        self.print_step("Tracking affected tasks")?;

        for (target, state) in &affected.tasks {
            if !state.env.is_empty() {
                self.print(format!(
                    "\t<id>{target}</id> affected by environment variable <property>{}</property>",
                    state.env.iter().next().unwrap()
                ))?;
            } else if !state.files.is_empty() {
                self.print(format!(
                    "\t<id>{target}</id> affected by file <file>{}</file>",
                    state.files.iter().next().unwrap()
                ))?;
            } else if !state.dependencies.is_empty() {
                let dependency = state.dependencies.iter().next().unwrap();

                self.print(if state.distance > 1 {
                    format!(
                        "\t<id>{target}</id> affected by dependency task <label>{dependency}</label> (<property>{}</property> hops away)",
                        state.distance
                    )
                } else {
                    format!(
                        "\t<id>{target}</id> affected by dependency task <label>{dependency}</label>"
                    )
                })?;
            } else {
                self.print(format!("\t<id>{target}</id> affected"))?;
            }
        }

        Ok(())
    }

    // Step 4
    async fn execute_action_pipeline(
        &mut self,
        mut action_context: ActionContext,
        action_graph: ActionGraph,
    ) -> miette::Result<Vec<Action>> {
        self.print_step("Executing action pipeline")?;

        action_context.initial_targets.extend(
            self.get_targets()
                .into_iter()
                .map(|target| target.to_owned())
                .collect::<Vec<_>>(),
        );

        action_context.output_style = self.args.output_style.map(|style| style.to_output_style());
        action_context.passthrough_args = self.args.passthrough.clone();

        let results =
            run_action_pipeline(&self.session, action_context, action_graph, self.summary).await?;

        Ok(results)
    }

    fn should_print(&self) -> bool {
        !self.test_env
            && !self.console.out.is_quiet()
            && self.summary.is_some_and(|level| level.is(Level::Three))
    }

    fn print_header(&mut self, title: &str) -> miette::Result<()> {
        self.last_title = title.to_owned();

        if self.should_print() {
            self.console
                .out
                .write_line(self.ui.open_log_group.replace("{name}", title))?;
        } else {
            debug!("Step {}: {title}", self.step);
        }

        Ok(())
    }

    fn print_footer(&mut self) -> miette::Result<()> {
        if self.should_print() && !self.ui.close_log_group.is_empty() {
            self.console
                .out
                .write_line(self.ui.close_log_group.replace("{name}", &self.last_title))?;
        }

        self.last_title = String::new();

        Ok(())
    }

    fn print_step(&mut self, message: &str) -> miette::Result<()> {
        if self.step > 0 {
            self.print_footer()?;
        }

        self.step += 1;
        self.print_header(message)?;

        Ok(())
    }

    fn print(&self, message: impl AsRef<str>) -> miette::Result<()> {
        let message = apply_style_tags(message.as_ref());

        if self.should_print() {
            self.console.out.write_line(message)?;
        } else {
            debug!("{message}");
        }

        Ok(())
    }

    fn get_base(&self) -> Option<String> {
        self.plan
            .affected
            .as_ref()
            .and_then(|aff| aff.base.clone())
            .or(self.args.base.clone())
    }

    fn get_affected_depth(&self) -> Depth {
        self.plan
            .affected
            .as_ref()
            .and_then(|aff| aff.depth)
            .or(self.args.affected_depth)
            .unwrap_or(Depth::Deep)
    }

    fn get_dependents(&self) -> Depth {
        self.plan
            .graph
            .dependents
            .or(self.args.dependents)
            .unwrap_or(Depth::NONE)
    }

    fn get_head(&self) -> Option<String> {
        self.plan
            .affected
            .as_ref()
            .and_then(|aff| aff.head.clone())
            .or(self.args.head.clone())
    }

    fn get_job(&self) -> Option<usize> {
        self.plan.pipeline.job.or(self.args.job)
    }

    fn get_job_total(&self) -> Option<usize> {
        self.plan.pipeline.job_total.or(self.args.job_total)
    }

    fn get_no_dependencies(&self) -> bool {
        self.plan
            .graph
            .no_dependencies
            .unwrap_or(self.args.no_dependencies)
    }

    fn get_no_actions(&self) -> bool {
        self.plan
            .pipeline
            .no_actions
            .unwrap_or(self.args.no_actions)
    }

    fn get_stdin(&self) -> bool {
        self.plan
            .affected
            .as_ref()
            .and_then(|aff| aff.stdin)
            .unwrap_or(self.args.stdin)
    }

    /// Explain why requested tasks were skipped by their `runInCI` option,
    /// as the pipeline otherwise only reports that no tasks were found.
    fn get_ci_skipped_message(&self) -> Option<String> {
        if self.ci_skipped_targets.is_empty() {
            return None;
        }

        let skipped = if self.ci_skipped_targets.len() < 15 {
            self.ci_skipped_targets
                .iter()
                .map(|target| format!("<id>{}</id>", target.as_str()))
                .collect::<Vec<_>>()
                .join(", ")
        } else {
            format!(
                "<mutedlight>{}</mutedlight> tasks",
                self.ci_skipped_targets.len()
            )
        };

        Some(if self.ci_env {
            format!(
                "Skipped {skipped}, as configured with <property>runInCI</property> to not run in CI."
            )
        } else {
            format!(
                "Skipped {skipped}, as configured with <property>runInCI</property> to only run in CI."
            )
        })
    }

    fn get_status(&self) -> &[ChangedStatus] {
        self.plan
            .affected
            .as_ref()
            .map(|aff| &aff.status)
            .unwrap_or(&self.args.status)
    }

    fn get_targets(&self) -> Vec<&TargetLocator> {
        match &self.plan.targets {
            TargetsBlock::Partitioned { jobs } => jobs.iter().flatten().collect(),
            TargetsBlock::Filtered { include } => Vec::from_iter(include),
            TargetsBlock::Included(targets) => Vec::from_iter(targets),
        }
    }
}
