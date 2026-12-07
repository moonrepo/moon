use moon_affected::{DownstreamScope, UpstreamScope};
use moon_common::{cacheable, cacheable_enum};
use moon_target::TargetLocator;

cacheable!(
    #[derive(Default)]
    #[serde(default, deny_unknown_fields)]
    pub struct AffectedBlock {
        pub base: Option<String>,
        pub head: Option<String>,
        pub include_relations: Option<bool>,
        pub source: Option<String>,
        pub status: Vec<moon_vcs::ChangedStatus>,
        pub stdin: Option<bool>,
    }
);

cacheable!(
    #[derive(Default)]
    #[serde(default, deny_unknown_fields)]
    pub struct GraphBlock {
        pub downstream: Option<DownstreamScope>,
        pub upstream: Option<UpstreamScope>,
    }
);

cacheable_enum!(
    pub enum OnFailure {
        Bail,
        Continue,
    }
);

cacheable!(
    #[derive(Default)]
    #[serde(default, deny_unknown_fields)]
    pub struct PipelineBlock {
        pub ci: Option<bool>,
        pub concurrency: Option<u8>,
        pub fail_on_duplicate: Option<bool>,
        pub ignore_ci_checks: Option<bool>,
        pub no_actions: Option<bool>,
        pub on_failure: Option<OnFailure>,
        pub job: Option<usize>,
        pub job_total: Option<usize>,
    }
);

cacheable_enum!(
    #[serde(untagged)]
    pub enum TargetsBlock {
        Partitioned { jobs: Vec<Vec<TargetLocator>> },

        Filtered { include: Vec<TargetLocator> },

        Included(Vec<TargetLocator>),
    }
);

impl Default for TargetsBlock {
    fn default() -> Self {
        Self::Included(vec![])
    }
}

impl TargetsBlock {
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Partitioned { jobs } => jobs.is_empty(),
            Self::Filtered { include } => include.is_empty(),
            Self::Included(targets) => targets.is_empty(),
        }
    }
}

cacheable!(
    #[derive(Default)]
    #[serde(default, deny_unknown_fields)]
    pub struct ExecutionPlan {
        pub affected: Option<AffectedBlock>,
        pub graph: GraphBlock,
        pub pipeline: PipelineBlock,
        pub targets: TargetsBlock,
    }
);
