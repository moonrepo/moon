use moon_task::{Target, Task};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::BTreeMap;

/// Default weight assigned to a task when neither `options.ciWeight` nor an
/// external weight override is specified.
pub const DEFAULT_TASK_WEIGHT: u64 = 1;

/// Reachability summary for a single candidate task under the active graph
/// expansion requirements.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TaskReachability {
    /// Every task target that will execute as a `RunTask` action when this
    /// candidate runs (upstream dependencies, downstream dependents, per-job
    /// tasks, and cleanup dependencies).
    pub executed: FxHashSet<Target>,

    /// Non-trivial task targets that should stay within a single job so they
    /// are not duplicated across shards. Excludes cleanup-only dependencies
    /// and tasks explicitly marked cheap/per-job (`ciWeight: 0`).
    pub grouping: FxHashSet<Target>,
}

/// A single job shard produced by partitioning candidate targets.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Shard {
    /// Candidate targets assigned to this job in canonical sorted order.
    pub targets: Vec<Target>,

    /// All task targets executed when this job's assigned targets run.
    pub executed_targets: FxHashSet<Target>,

    /// Non-trivial task targets executed by this job (used for duplicate
    /// detection across shards).
    pub grouping_targets: FxHashSet<Target>,

    /// Total weight of unique executed tasks in this job.
    pub weight: u64,
}

/// Result of partitioning candidate targets across `job_total` jobs.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ShardPlan {
    /// Ordered list of job shards (`0..job_total`).
    pub shards: Vec<Shard>,

    /// Non-trivial task targets that will execute in more than one job,
    /// mapped to the sorted list of job indexes where they appear.
    pub duplicated_targets: BTreeMap<Target, Vec<usize>>,
}

/// Resolve the scheduling weight for a task.
///
/// Precedence:
/// 1. Explicit `options.ciWeight` from task config (including `0` for per-job)
/// 2. External weight override (e.g. historical duration from a run report)
/// 3. [`DEFAULT_TASK_WEIGHT`]
pub fn resolve_task_weight(task: &Task, weight_overrides: Option<&FxHashMap<Target, u64>>) -> u64 {
    if let Some(weight) = task.options.ci_weight {
        return weight;
    }

    if let Some(weight) = weight_overrides.and_then(|weights| weights.get(&task.target)) {
        return *weight;
    }

    DEFAULT_TASK_WEIGHT
}

/// Partition candidate targets into `job_total` shards using connected-component
/// grouping and longest-processing-time-first (LPT) weighted bin packing.
///
/// Guarantees:
/// - **Deterministic**: independent of input ordering or hash iteration order.
/// - **Complete & disjoint**: every unique candidate target is assigned to
///   exactly one shard `0..job_total`.
/// - **Dependency-aware**: candidate targets that share any non-trivial
///   reachable dependency or dependent (`grouping`) are placed in the same
///   connected component and therefore the same shard.
/// - **Weight-balanced**: components are sorted heaviest-first and placed onto
///   the least-loaded shard.
pub fn partition_tasks(
    candidates: &[Target],
    reachability: &FxHashMap<Target, TaskReachability>,
    task_weights: &FxHashMap<Target, u64>,
    job_total: usize,
) -> ShardPlan {
    if job_total == 0 {
        return ShardPlan::default();
    }

    // Deduplicate and sort candidates canonically for determinism across shards
    let mut canonical_candidates: Vec<Target> = candidates
        .iter()
        .cloned()
        .collect::<FxHashSet<_>>()
        .into_iter()
        .collect();
    canonical_candidates.sort_by(|a, b| a.as_str().cmp(b.as_str()));

    if canonical_candidates.is_empty() {
        return ShardPlan {
            shards: vec![Shard::default(); job_total],
            duplicated_targets: BTreeMap::new(),
        };
    }

    let weight_of = |target: &Target| -> u64 {
        task_weights
            .get(target)
            .copied()
            .unwrap_or(DEFAULT_TASK_WEIGHT)
    };

    if job_total == 1 {
        let mut shard = Shard {
            targets: canonical_candidates,
            ..Default::default()
        };

        for target in &shard.targets {
            if let Some(reach) = reachability.get(target) {
                for exec_target in &reach.executed {
                    if shard.executed_targets.insert(exec_target.clone()) {
                        shard.weight = shard.weight.saturating_add(weight_of(exec_target));
                    }
                }

                shard
                    .grouping_targets
                    .extend(reach.grouping.iter().cloned());
            } else if shard.executed_targets.insert(target.clone()) {
                shard.weight = shard.weight.saturating_add(weight_of(target));
                shard.grouping_targets.insert(target.clone());
            }
        }

        return ShardPlan {
            shards: vec![shard],
            duplicated_targets: BTreeMap::new(),
        };
    }

    // Group candidate tasks into connected components over shared non-trivial
    // reachable tasks (`grouping`) using a disjoint-set union.
    let mut dsu = DisjointSet::new(canonical_candidates.len());
    let mut owner_by_task: FxHashMap<&Target, usize> = FxHashMap::default();

    for (index, candidate) in canonical_candidates.iter().enumerate() {
        if let Some(reach) = reachability.get(candidate) {
            for shared_target in &reach.grouping {
                if let Some(&prev_index) = owner_by_task.get(shared_target) {
                    dsu.union(prev_index, index);
                } else {
                    owner_by_task.insert(shared_target, index);
                }
            }
        } else if let Some(&prev_index) = owner_by_task.get(candidate) {
            dsu.union(prev_index, index);
        } else {
            owner_by_task.insert(candidate, index);
        }
    }

    // Collect candidate indexes per component root (preserving canonical order)
    let mut grouped_indices: FxHashMap<usize, Vec<usize>> = FxHashMap::default();

    for index in 0..canonical_candidates.len() {
        let root = dsu.find(index);
        grouped_indices.entry(root).or_default().push(index);
    }

    struct Component {
        candidates: Vec<usize>,
        executed: FxHashSet<Target>,
        grouping: FxHashSet<Target>,
        weight: u64,
        sort_key: String,
    }

    let mut components: Vec<Component> = Vec::with_capacity(grouped_indices.len());

    for mut indices in grouped_indices.into_values() {
        indices.sort_unstable();

        let sort_key = canonical_candidates[indices[0]].as_str().to_owned();
        let mut executed = FxHashSet::default();
        let mut grouping = FxHashSet::default();
        let mut weight = 0u64;

        for &index in &indices {
            let candidate = &canonical_candidates[index];

            if let Some(reach) = reachability.get(candidate) {
                for exec_target in &reach.executed {
                    if executed.insert(exec_target.clone()) {
                        weight = weight.saturating_add(weight_of(exec_target));
                    }
                }

                grouping.extend(reach.grouping.iter().cloned());
            } else if executed.insert(candidate.clone()) {
                weight = weight.saturating_add(weight_of(candidate));
                grouping.insert(candidate.clone());
            }
        }

        components.push(Component {
            candidates: indices,
            executed,
            grouping,
            weight,
            sort_key,
        });
    }

    // LPT order: heaviest component first, then largest candidate count, then
    // lexicographically smallest target for deterministic tie-breaking.
    components.sort_by(|a, b| {
        b.weight
            .cmp(&a.weight)
            .then_with(|| b.candidates.len().cmp(&a.candidates.len()))
            .then_with(|| a.sort_key.cmp(&b.sort_key))
    });

    // Assign each component onto the least-loaded shard
    let mut shards = vec![Shard::default(); job_total];

    for component in components {
        let best_shard_index = shards
            .iter()
            .enumerate()
            .min_by_key(|(idx, shard)| (shard.weight, shard.targets.len(), *idx))
            .map(|(idx, _)| idx)
            .unwrap_or(0);

        let shard = &mut shards[best_shard_index];

        for index in component.candidates {
            shard.targets.push(canonical_candidates[index].clone());
        }

        for exec_target in component.executed {
            if shard.executed_targets.insert(exec_target.clone()) {
                shard.weight = shard.weight.saturating_add(weight_of(&exec_target));
            }
        }

        shard.grouping_targets.extend(component.grouping);
    }

    // Sort targets canonically within each shard for deterministic graph builds
    for shard in &mut shards {
        shard.targets.sort_by(|a, b| a.as_str().cmp(b.as_str()));
    }

    let duplicated_targets = detect_duplicated_targets(&shards);

    ShardPlan {
        shards,
        duplicated_targets,
    }
}

/// Detect non-trivial task targets that will execute in more than one job.
pub fn detect_duplicated_targets(shards: &[Shard]) -> BTreeMap<Target, Vec<usize>> {
    let mut jobs_by_target: BTreeMap<Target, Vec<usize>> = BTreeMap::new();

    for (job_index, shard) in shards.iter().enumerate() {
        for target in &shard.grouping_targets {
            jobs_by_target
                .entry(target.clone())
                .or_default()
                .push(job_index);
        }
    }

    jobs_by_target.retain(|_, jobs| jobs.len() > 1);

    jobs_by_target
}

struct DisjointSet {
    parent: Vec<usize>,
    rank: Vec<u8>,
}

impl DisjointSet {
    fn new(len: usize) -> Self {
        Self {
            parent: (0..len).collect(),
            rank: vec![0; len],
        }
    }

    fn find(&mut self, mut x: usize) -> usize {
        while self.parent[x] != x {
            let grand = self.parent[self.parent[x]];
            self.parent[x] = grand;
            x = grand;
        }
        x
    }

    fn union(&mut self, a: usize, b: usize) {
        let root_a = self.find(a);
        let root_b = self.find(b);

        if root_a == root_b {
            return;
        }

        match self.rank[root_a].cmp(&self.rank[root_b]) {
            std::cmp::Ordering::Less => {
                self.parent[root_a] = root_b;
            }
            std::cmp::Ordering::Greater => {
                self.parent[root_b] = root_a;
            }
            std::cmp::Ordering::Equal => {
                self.parent[root_b] = root_a;
                self.rank[root_a] = self.rank[root_a].saturating_add(1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: &str) -> Target {
        Target::parse(id).unwrap()
    }

    fn reach(executed: &[&str], grouping: &[&str]) -> TaskReachability {
        TaskReachability {
            executed: executed.iter().map(|id| t(id)).collect(),
            grouping: grouping.iter().map(|id| t(id)).collect(),
        }
    }

    #[test]
    fn partitions_independent_tasks_completely_and_disjointly() {
        let candidates: Vec<Target> = (1..=10).map(|i| t(&format!("app:task-{i}"))).collect();
        let mut reachability = FxHashMap::default();
        let weights = FxHashMap::default();

        for target in &candidates {
            reachability.insert(
                target.clone(),
                TaskReachability {
                    executed: FxHashSet::from_iter([target.clone()]),
                    grouping: FxHashSet::from_iter([target.clone()]),
                },
            );
        }

        let plan = partition_tasks(&candidates, &reachability, &weights, 3);

        assert_eq!(plan.shards.len(), 3);
        assert!(plan.duplicated_targets.is_empty());

        let counts: Vec<usize> = plan.shards.iter().map(|s| s.targets.len()).collect();
        assert_eq!(counts, vec![4, 3, 3]);

        // Completeness and disjointness
        let mut seen = FxHashSet::default();
        for shard in &plan.shards {
            for target in &shard.targets {
                assert!(seen.insert(target.clone()), "duplicate target {target}");
            }
        }
        assert_eq!(seen.len(), candidates.len());
    }

    #[test]
    fn groups_diamond_shared_dependency_into_single_shard() {
        let candidates = vec![
            t("app:test-a"),
            t("app:test-b"),
            t("lib:lint"),
            t("web:lint"),
        ];
        let mut reachability = FxHashMap::default();
        reachability.insert(
            t("app:test-a"),
            reach(&["app:test-a", "app:setup"], &["app:test-a", "app:setup"]),
        );
        reachability.insert(
            t("app:test-b"),
            reach(&["app:test-b", "app:setup"], &["app:test-b", "app:setup"]),
        );
        reachability.insert(t("lib:lint"), reach(&["lib:lint"], &["lib:lint"]));
        reachability.insert(t("web:lint"), reach(&["web:lint"], &["web:lint"]));

        let weights = FxHashMap::from_iter([
            (t("app:setup"), 5),
            (t("app:test-a"), 10),
            (t("app:test-b"), 10),
            (t("lib:lint"), 15),
            (t("web:lint"), 10),
        ]);

        let plan = partition_tasks(&candidates, &reachability, &weights, 2);

        assert!(plan.duplicated_targets.is_empty());
        assert_eq!(
            plan.shards[0].targets,
            vec![t("app:test-a"), t("app:test-b")]
        );
        assert_eq!(plan.shards[0].weight, 25);
        assert_eq!(plan.shards[1].targets, vec![t("lib:lint"), t("web:lint")]);
        assert_eq!(plan.shards[1].weight, 25);
    }

    #[test]
    fn groups_shared_dependent_aggregate_task() {
        let candidates = vec![t("app:test-a"), t("app:test-b"), t("other:test")];
        let mut reachability = FxHashMap::default();
        reachability.insert(
            t("app:test-a"),
            reach(&["app:test-a", "app:test"], &["app:test-a", "app:test"]),
        );
        reachability.insert(
            t("app:test-b"),
            reach(&["app:test-b", "app:test"], &["app:test-b", "app:test"]),
        );
        reachability.insert(t("other:test"), reach(&["other:test"], &["other:test"]));

        let plan = partition_tasks(&candidates, &reachability, &FxHashMap::default(), 2);

        assert!(plan.duplicated_targets.is_empty());
        assert_eq!(
            plan.shards[0].targets,
            vec![t("app:test-a"), t("app:test-b")]
        );
        assert_eq!(plan.shards[1].targets, vec![t("other:test")]);
    }

    #[test]
    fn allows_splitting_across_per_job_and_cleanup_tasks() {
        let candidates = vec![t("app:test-a"), t("app:test-b")];
        let mut reachability = FxHashMap::default();
        // Both execute `app:cheap-setup` (ciWeight: 0) and `app:cleanup`,
        // neither of which is in `grouping`.
        reachability.insert(
            t("app:test-a"),
            reach(
                &["app:test-a", "app:cheap-setup", "app:cleanup"],
                &["app:test-a"],
            ),
        );
        reachability.insert(
            t("app:test-b"),
            reach(
                &["app:test-b", "app:cheap-setup", "app:cleanup"],
                &["app:test-b"],
            ),
        );

        let weights = FxHashMap::from_iter([
            (t("app:test-a"), 10),
            (t("app:test-b"), 10),
            (t("app:cheap-setup"), 0),
            (t("app:cleanup"), 1),
        ]);

        let plan = partition_tasks(&candidates, &reachability, &weights, 2);

        assert!(plan.duplicated_targets.is_empty());
        assert_eq!(plan.shards[0].targets, vec![t("app:test-a")]);
        assert_eq!(plan.shards[1].targets, vec![t("app:test-b")]);
    }

    #[test]
    fn balances_heavy_task_against_many_light_tasks() {
        let mut candidates = vec![t("app:e2e")];
        let mut reachability = FxHashMap::default();
        let mut weights = FxHashMap::from_iter([(t("app:e2e"), 25)]);

        reachability.insert(t("app:e2e"), reach(&["app:e2e"], &["app:e2e"]));

        for i in 1..=10 {
            let name = format!("pkg-{i:02}:lint");
            let target = t(&name);
            candidates.push(target.clone());
            reachability.insert(
                target.clone(),
                TaskReachability {
                    executed: FxHashSet::from_iter([target.clone()]),
                    grouping: FxHashSet::from_iter([target.clone()]),
                },
            );
            weights.insert(target, 1);
        }

        let plan = partition_tasks(&candidates, &reachability, &weights, 3);

        assert!(plan.duplicated_targets.is_empty());
        assert_eq!(plan.shards[0].targets, vec![t("app:e2e")]);
        assert_eq!(plan.shards[0].weight, 25);
        assert_eq!(plan.shards[1].weight, 5);
        assert_eq!(plan.shards[2].weight, 5);
    }

    #[test]
    fn handles_edge_cases_single_job_and_more_jobs_than_tasks() {
        let candidates = vec![t("a:test"), t("b:test")];
        let reachability = FxHashMap::from_iter([
            (t("a:test"), reach(&["a:test"], &["a:test"])),
            (t("b:test"), reach(&["b:test"], &["b:test"])),
        ]);
        let weights = FxHashMap::default();

        // Single job
        let single = partition_tasks(&candidates, &reachability, &weights, 1);
        assert_eq!(single.shards.len(), 1);
        assert_eq!(single.shards[0].targets, vec![t("a:test"), t("b:test")]);
        assert_eq!(single.shards[0].weight, 2);

        // More jobs than tasks
        let sparse = partition_tasks(&candidates, &reachability, &weights, 4);
        assert_eq!(sparse.shards.len(), 4);
        assert_eq!(sparse.shards[0].targets, vec![t("a:test")]);
        assert_eq!(sparse.shards[1].targets, vec![t("b:test")]);
        assert!(sparse.shards[2].targets.is_empty());
        assert!(sparse.shards[3].targets.is_empty());
        assert_eq!(sparse.shards[2].weight, 0);
        assert_eq!(sparse.shards[3].weight, 0);

        // Empty candidates
        let empty = partition_tasks(&[], &FxHashMap::default(), &weights, 3);
        assert_eq!(empty.shards.len(), 3);
        assert!(empty.shards.iter().all(|s| s.targets.is_empty()));
    }

    #[test]
    fn is_deterministic_regardless_of_input_order() {
        let reachability = FxHashMap::from_iter([
            (
                t("a:test"),
                reach(&["a:test", "core:build"], &["a:test", "core:build"]),
            ),
            (
                t("b:test"),
                reach(&["b:test", "core:build"], &["b:test", "core:build"]),
            ),
            (t("c:test"), reach(&["c:test"], &["c:test"])),
            (t("d:test"), reach(&["d:test"], &["d:test"])),
        ]);
        let weights = FxHashMap::from_iter([
            (t("a:test"), 5),
            (t("b:test"), 5),
            (t("core:build"), 10),
            (t("c:test"), 12),
            (t("d:test"), 8),
        ]);

        let order_a = vec![t("a:test"), t("b:test"), t("c:test"), t("d:test")];
        let order_b = vec![t("d:test"), t("c:test"), t("b:test"), t("a:test")];
        let order_c = vec![
            t("b:test"),
            t("d:test"),
            t("a:test"),
            t("c:test"),
            t("a:test"),
        ];

        let plan_a = partition_tasks(&order_a, &reachability, &weights, 2);
        let plan_b = partition_tasks(&order_b, &reachability, &weights, 2);
        let plan_c = partition_tasks(&order_c, &reachability, &weights, 2);

        assert_eq!(plan_a, plan_b);
        assert_eq!(plan_a, plan_c);
    }

    #[test]
    fn detects_duplicates_across_manual_shards() {
        let shards = vec![
            Shard {
                targets: vec![t("app:test-a")],
                executed_targets: FxHashSet::from_iter([t("app:test-a"), t("app:setup")]),
                grouping_targets: FxHashSet::from_iter([t("app:test-a"), t("app:setup")]),
                weight: 2,
            },
            Shard {
                targets: vec![t("app:test-b")],
                executed_targets: FxHashSet::from_iter([t("app:test-b"), t("app:setup")]),
                grouping_targets: FxHashSet::from_iter([t("app:test-b"), t("app:setup")]),
                weight: 2,
            },
        ];

        let duplicates = detect_duplicated_targets(&shards);

        assert_eq!(
            duplicates,
            BTreeMap::from_iter([(t("app:setup"), vec![0, 1])])
        );
    }

    #[test]
    fn saturates_huge_weights_without_overflow() {
        let candidates = vec![t("a:test"), t("b:test")];
        let reachability = FxHashMap::from_iter([
            (
                t("a:test"),
                reach(&["a:test", "shared:build"], &["a:test", "shared:build"]),
            ),
            (
                t("b:test"),
                reach(&["b:test", "shared:build"], &["b:test", "shared:build"]),
            ),
        ]);
        let weights = FxHashMap::from_iter([
            (t("a:test"), u64::MAX),
            (t("b:test"), u64::MAX),
            (t("shared:build"), u64::MAX),
        ]);

        let plan = partition_tasks(&candidates, &reachability, &weights, 2);
        assert_eq!(plan.shards[0].weight, u64::MAX);
        assert_eq!(plan.shards[0].targets, vec![t("a:test"), t("b:test")]);
        assert!(plan.shards[1].targets.is_empty());
    }
}
