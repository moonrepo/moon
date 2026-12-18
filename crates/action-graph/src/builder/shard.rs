//! Assign the candidates of a partitioned run (`--job`, `--job-total`) to jobs.
//!
//! Each job runs its candidates and every task that they depend on (their
//! closure), so a task shared by candidates in different jobs runs in each of
//! them. Candidates are placed so that the busiest job finishes as early as
//! possible: a closure member that a job already runs costs nothing to add to
//! it, which pulls candidates that share dependencies into the same job, but a
//! shared dependency still runs in more than one job when that finishes sooner.
//!
//! Every job computes the same assignment from the same candidates, as the
//! placement only depends on their order, closures, and weights.

/// Return the job of each candidate, from the tasks that each one runs (itself
/// included, as indices into the weights). A job's cost is the sum of the
/// weights of the tasks that it runs, as tasks in a job run concurrently and
/// in dependency order, which this doesn't model.
pub fn assign_jobs(closures: &[Vec<usize>], weights: &[u64], job_total: usize) -> Vec<usize> {
    if job_total <= 1 {
        return vec![0; closures.len()];
    }

    let weigh = |tasks: &mut dyn Iterator<Item = &usize>| -> u64 {
        tasks.fold(0, |sum, task| sum.saturating_add(weights[*task]))
    };

    // Place the heaviest candidates first (longest processing time first)
    let mut order = closures
        .iter()
        .enumerate()
        .map(|(candidate, closure)| (weigh(&mut closure.iter()), candidate))
        .collect::<Vec<_>>();

    order.sort_by(|a, d| d.0.cmp(&a.0).then(a.1.cmp(&d.1)));

    let mut loads = vec![0u64; job_total];
    let mut runs = vec![vec![false; weights.len()]; job_total];
    let mut assignment = vec![0; closures.len()];

    for (_, candidate) in order {
        let closure = &closures[candidate];

        // The busiest and second busiest jobs, so that the finish time of
        // every other job is known when one of them grows
        let mut first = 0;
        let mut second = None::<usize>;

        for job in 1..job_total {
            if loads[job] > loads[first] {
                second = Some(first);
                first = job;
            } else if second.is_none_or(|second| loads[job] > loads[second]) {
                second = Some(job);
            }
        }

        // Choose the job that finishes the run earliest, then the one that
        // adds the least work, then the busiest one, so that idle jobs are
        // kept for the candidates that come later
        let mut best = None::<(u64, u64, usize)>;

        for job in 0..job_total {
            let added = weigh(&mut closure.iter().filter(|task| !runs[job][**task]));

            let others = if job == first {
                second.map(|second| loads[second]).unwrap_or_default()
            } else {
                loads[first]
            };

            let finish = loads[job].saturating_add(added).max(others);

            let is_better = best.is_none_or(|(best_finish, best_added, best_job)| {
                (finish, added)
                    .cmp(&(best_finish, best_added))
                    .then(loads[best_job].cmp(&loads[job]))
                    .is_lt()
            });

            if is_better {
                best = Some((finish, added, job));
            }
        }

        let (_, added, job) = best.unwrap();

        loads[job] = loads[job].saturating_add(added);

        for task in closure {
            runs[job][*task] = true;
        }

        assignment[candidate] = job;
    }

    assignment
}

#[cfg(test)]
mod tests {
    use super::*;

    fn single(count: usize) -> Vec<Vec<usize>> {
        (0..count).map(|task| vec![task]).collect()
    }

    #[test]
    fn places_everything_in_one_job() {
        assert_eq!(assign_jobs(&single(2), &[1, 1], 1), [0, 0]);
    }

    #[test]
    fn balances_by_weight() {
        // Slicing by count puts 6 + 1 + 1 + 1 in the first job
        let weights = [6, 1, 1, 1, 1, 1, 1];
        let jobs = assign_jobs(&single(7), &weights, 2);
        let mut loads = [0; 2];

        for (task, job) in jobs.iter().enumerate() {
            loads[*job] += weights[task];
        }

        assert_eq!(loads, [6, 6]);
    }

    #[test]
    fn places_candidates_with_a_shared_dependency_together() {
        // Both depend on the heavy task 2, so once the third candidate fills a
        // job, running them together finishes at 12, and splitting them at 23
        let closures = [vec![0, 2], vec![1, 2], vec![3]];

        assert_eq!(assign_jobs(&closures, &[1, 1, 10, 12], 2), [1, 1, 0]);
    }

    #[test]
    fn runs_a_shared_dependency_in_more_jobs_when_that_finishes_sooner() {
        // Every candidate depends on the cheap task 0, and placing them all
        // in one job would finish at 31 instead of 17
        let closures = [vec![0, 1], vec![0, 2], vec![0, 3]];

        assert_eq!(assign_jobs(&closures, &[1, 15, 10, 5], 2), [0, 1, 1]);
    }

    #[test]
    fn leaves_jobs_empty_when_there_are_fewer_candidates() {
        assert_eq!(assign_jobs(&single(2), &[1, 1], 4), [0, 1]);
    }

    #[test]
    fn is_deterministic_for_equal_weights() {
        let jobs = assign_jobs(&single(10), &[1; 10], 3);

        assert_eq!(jobs, [0, 1, 2, 0, 1, 2, 0, 1, 2, 0]);
        assert_eq!(jobs, assign_jobs(&single(10), &[1; 10], 3));
    }
}
