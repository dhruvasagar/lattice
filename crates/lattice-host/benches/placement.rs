#![allow(clippy::unwrap_used, clippy::panic)]
//! What finding a placement rule costs on an open: fifty rules mixing every
//! match field, with only the last one matching, so each open walks them all.
//!
//! The walk runs on every host-chosen open (a help buffer, an LLM answer, a
//! file a producer shows), never per keystroke, and globs are compiled when a
//! set is published, not when it is matched. It is benched so that matching
//! which started compiling globs per open, or went beyond linear in rules,
//! shows here. See `docs/dev/architecture/layout.md` §8.3.
//!
//! Run: `cargo bench -p lattice-host --bench placement`.

use std::path::Path;

use criterion::{Criterion, black_box, criterion_group, criterion_main};

use lattice_core::ui::display::{Placement, PlacementRule, RuleMatch, RuleTier};
use lattice_core::ui::pane::SplitOrientation;
use lattice_host::placement::{PlacementRules, RuleQuery};

/// Rule `i` of the fifty: a source, a major, a name glob or a path glob, in
/// turn, none of which the benched query matches.
fn missing(i: usize) -> RuleMatch {
    match i % 4 {
        0 => RuleMatch {
            source: Some(format!("source.{i}")),
            ..RuleMatch::default()
        },
        1 => RuleMatch {
            major: Some(format!("mode-{i}-mode")),
            ..RuleMatch::default()
        },
        2 => RuleMatch {
            name: Some(format!("*output-{i}*")),
            ..RuleMatch::default()
        },
        _ => RuleMatch {
            path: Some(format!("**/gen{i}/*.rs")),
            ..RuleMatch::default()
        },
    }
}

fn find_among_fifty_rules(c: &mut Criterion) {
    let place = Placement::Split {
        orientation: SplitOrientation::Vertical,
    };
    let mut rules = (0..49)
        .map(|i| PlacementRule {
            matches: missing(i),
            place,
            focus: None,
            reuse: false,
        })
        .collect::<Vec<_>>();
    rules.push(PlacementRule {
        matches: RuleMatch {
            path: Some("**/*_test.rs".to_string()),
            ..RuleMatch::default()
        },
        place: Placement::Tab,
        focus: None,
        reuse: false,
    });
    let mut table = PlacementRules::default();
    table.publish(RuleTier::User, "user", rules).unwrap();
    let query = RuleQuery {
        source: "picker.result",
        major: Some("rust-mode"),
        name: Some("plan_test.rs"),
        path: Some(Path::new(
            "/home/user/src/project/crates/core/src/plan_test.rs",
        )),
        project: Some(Path::new("/home/user/src/project")),
    };
    assert_eq!(table.find(&query).unwrap().place, Placement::Tab);
    c.bench_function("placement::find/50-rules-last-matches", |b| {
        b.iter(|| table.find(black_box(&query)).map(|rule| rule.place))
    });

    // Ten other projects' rules ahead of the user's, each set skipped by
    // its root without trying a rule: what having many repositories open
    // costs an open in one of them.
    for n in 0..10 {
        let others = (0..5)
            .map(|i| PlacementRule {
                matches: missing(i),
                place,
                focus: None,
                reuse: false,
            })
            .collect();
        table
            .publish(
                RuleTier::Project(format!("/home/user/src/other-{n}").into()),
                "layout",
                others,
            )
            .unwrap();
    }
    assert_eq!(table.find(&query).unwrap().place, Placement::Tab);
    c.bench_function("placement::find/10-other-projects-then-50-rules", |b| {
        b.iter(|| table.find(black_box(&query)).map(|rule| rule.place))
    });
}

criterion_group!(benches, find_among_fifty_rules);
criterion_main!(benches);
