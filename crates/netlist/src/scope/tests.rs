use std::time::Instant;

use super::*;

/// The oracle for one node: whatever it uses stands earlier, unless both are on a cycle.
#[test]
fn an_order_puts_every_node_after_what_it_uses() {
    let uses = [vec![2, 1], vec![3], vec![1, 3, 3], vec![], vec![0]];
    let order = dependencies_first(&uses, |cycle| panic!("{cycle:?} is not a cycle"));
    let position = |node: usize| order.iter().position(|found| *found == node).unwrap();
    assert_eq!(order.len(), uses.len());
    for (node, used) in uses.iter().enumerate() {
        assert!(used.iter().all(|used| position(*used) < position(node)), "{order:?}");
    }

    let mut cycles = Vec::new();
    let order = dependencies_first(&[vec![1], vec![2, 1], vec![1], vec![0]], |cycle| cycles.push(cycle.to_vec()));
    assert_eq!((order.len(), cycles), (4, vec![vec![1, 2], vec![1]]));
}

#[test]
fn text_that_may_be_an_expression_is_told_from_a_word() {
    for text in ["2*wn", "a-b", "-a", ".5x", "10A", "{a}", "'a'", "a/b", "f(x)", "a?b", "a**b"] {
        assert!(is_like_an_expression(text), "{text}");
    }
    for text in ["nch", "nch.1", "a:b", "a[1]", "vdd!", "#1", "_a", "a$b", ""] {
        assert!(!is_like_an_expression(text), "{text}");
    }
    for (name, expected) in [("a1", true), ("_", true), ("W_n", true), ("1a", false), ("a.b", false), ("a-b", false), ("", false), ("é", false)] {
        assert_eq!(is_identifier(name), expected, "{name}");
    }
}

/// `outer` contains `inner`, and `beside` contains neither.
#[test]
fn a_captured_name_is_found_in_lists_of_any_length() {
    let [inner, outer, beside] = [0, 1, 2];
    let uses = [vec![], vec![inner], vec![]];
    let users_first = [beside, outer, inner];
    // One word of the search holds 64 names.
    let count = 200;
    let all = || (0..count).rev().chain(0..count).collect::<Vec<_>>();
    for name in 0..count {
        assert_eq!(first_captured(vec![all(), vec![], vec![]], vec![vec![], vec![name], all()], &uses, &users_first), Some((inner, name)));
        assert_eq!(first_captured(vec![vec![name], vec![], vec![]], vec![vec![], all(), vec![]], &uses, &users_first), Some((inner, name)));
    }
    assert_eq!(first_captured(vec![all(), all(), all()], vec![all(), vec![], all()], &uses, &users_first), None);

    // Ten times the names take ten times as long, and not a hundred. Something else on the computer can slow one attempt down.
    let take = |count: usize| {
        let (reads, defines) = (vec![(0..count).collect(), vec![], vec![]], vec![vec![], vec![], (0..count).collect()]);
        let start = Instant::now();
        assert_eq!(first_captured(reads, defines, &uses, &users_first), None);
        start.elapsed()
    };
    assert!((0..5).any(|_| take(100_000) < 35 * take(10_000)));
}
