use moon_config::DependencyScope;
use petgraph::algo::has_path_connecting;
use petgraph::graph::{DiGraph, NodeIndex};
use petgraph::visit::{EdgeFiltered, IntoNeighbors};
use rustc_hash::{FxHashMap, FxHashSet};
use std::collections::VecDeque;

/// Return true if adding an edge from source to target with the provided scope
/// would introduce a cycle within the partition that the scope belongs to.
/// Edges belonging to the other partition are ignored, so cycles that cross
/// the production/development boundary are allowed.
pub fn would_cycle_in_scope<N>(
    graph: &DiGraph<N, DependencyScope>,
    source: NodeIndex,
    target: NodeIndex,
    scope: &DependencyScope,
) -> bool {
    let partition = scope.is_production_group();
    let partitioned_graph = EdgeFiltered::from_fn(graph, |edge| {
        edge.weight().is_production_group() == partition
    });

    has_path_connecting(&partitioned_graph, target, source, None)
}

/// Return the cycle that adding an edge from source to target with the provided
/// scope would introduce within the partition that the scope belongs to, as the
/// nodes along it, starting and ending with source (`source → target → ... →
/// source`). Return `None` if the edge would introduce no cycle. This is slower
/// than [`would_cycle_in_scope`], so is meant for reporting a cycle.
pub fn find_cycle_in_scope<N>(
    graph: &DiGraph<N, DependencyScope>,
    source: NodeIndex,
    target: NodeIndex,
    scope: &DependencyScope,
) -> Option<Vec<NodeIndex>> {
    let partition = scope.is_production_group();
    let partitioned_graph = EdgeFiltered::from_fn(graph, |edge| {
        edge.weight().is_production_group() == partition
    });

    // Breadth first from the target, to find the shortest path back to the source
    let mut parents = FxHashMap::<NodeIndex, NodeIndex>::default();
    let mut visited = FxHashSet::from_iter([target]);
    let mut queue = VecDeque::from([target]);

    while let Some(index) = queue.pop_front() {
        if index == source {
            // Walk back from the source to the target, then reverse
            let mut cycle = vec![source];
            let mut current = source;

            while current != target {
                current = parents[&current];
                cycle.push(current);
            }

            cycle.push(source);
            cycle.reverse();

            return Some(cycle);
        }

        for next_index in partitioned_graph.neighbors(index) {
            if visited.insert(next_index) {
                parents.insert(next_index, index);
                queue.push_back(next_index);
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn would_cycle_for_self_loops_in_either_partition() {
        let mut graph = DiGraph::<(), DependencyScope>::new();
        let a = graph.add_node(());

        assert!(would_cycle_in_scope(
            &graph,
            a,
            a,
            &DependencyScope::Production
        ));
        assert!(would_cycle_in_scope(&graph, a, a, &DependencyScope::Build));
    }

    #[test]
    fn finds_the_cycle_from_the_source() {
        // a -> b -> c, so c -> a would close a -> b -> c -> a
        let mut graph = DiGraph::<(), DependencyScope>::new();
        let a = graph.add_node(());
        let b = graph.add_node(());
        let c = graph.add_node(());

        graph.add_edge(a, b, DependencyScope::Production);
        graph.add_edge(b, c, DependencyScope::Peer);

        assert_eq!(
            find_cycle_in_scope(&graph, c, a, &DependencyScope::Production),
            Some(vec![c, a, b, c])
        );
    }

    #[test]
    fn finds_a_self_loop() {
        let mut graph = DiGraph::<(), DependencyScope>::new();
        let a = graph.add_node(());

        assert_eq!(
            find_cycle_in_scope(&graph, a, a, &DependencyScope::Development),
            Some(vec![a, a])
        );
    }

    #[test]
    fn finds_no_cycle_across_partitions() {
        // a -> b (development), so b -> a (production) crosses partitions
        let mut graph = DiGraph::<(), DependencyScope>::new();
        let a = graph.add_node(());
        let b = graph.add_node(());

        graph.add_edge(a, b, DependencyScope::Development);

        assert_eq!(
            find_cycle_in_scope(&graph, b, a, &DependencyScope::Production),
            None
        );
        assert!(!would_cycle_in_scope(
            &graph,
            b,
            a,
            &DependencyScope::Production
        ));
    }
}
