//! The presets: each a function from a tab's panes to a tree of those same
//! panes.
//!
//! A preset never adds or drops a pane. It only rearranges the panes the tab
//! has, by id, so applying one keeps every pane's buffer, cursor, scroll and
//! history: re-tiling is a change of shape, never of content. The active pane
//! stays the focused one.
//!
//! Pure, with its own small tree type, so every shape is tested without a
//! host; `lib.rs` flattens a [`Node`] into the nodes `apply-layout` takes.

/// A pane's share of its split.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Size {
    /// A fraction of the split, in `(0, 1)`.
    Fraction(f32),
    /// A fixed number of cells.
    Cells(u16),
}

/// A tree of panes, each holding a `P`: an existing pane's id for a preset,
/// what a pane shows for a layout file.
#[derive(Debug, Clone, PartialEq)]
pub enum Node<P = u32> {
    /// A pane; `focus` on the one that ends up focused.
    Pane { pane: P, focus: bool },
    /// Children side by side (`across`) or stacked; a child with no size
    /// shares what the sized ones leave.
    Split {
        across: bool,
        children: Vec<(Option<Size>, Node<P>)>,
    },
}

/// The presets, in the order `layout.cycle` lists them by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    /// All side by side.
    EvenHorizontal,
    /// All stacked.
    EvenVertical,
    /// The active pane on the left, the rest stacked on the right.
    MainLeft,
    /// The active pane on top, the rest side by side below.
    MainTop,
    /// Rows and columns, as square as the count allows.
    Grid,
}

impl Preset {
    /// Every preset, in their default cycle order.
    pub const ALL: [Preset; 5] = [
        Preset::EvenHorizontal,
        Preset::EvenVertical,
        Preset::MainLeft,
        Preset::MainTop,
        Preset::Grid,
    ];

    /// The name `:layout` takes.
    pub fn name(self) -> &'static str {
        match self {
            Preset::EvenHorizontal => "even-horizontal",
            Preset::EvenVertical => "even-vertical",
            Preset::MainLeft => "main-left",
            Preset::MainTop => "main-top",
            Preset::Grid => "grid",
        }
    }

    /// The preset called `name`.
    pub fn named(name: &str) -> Option<Preset> {
        Preset::ALL.into_iter().find(|p| p.name() == name)
    }

    /// Arrange `panes` (in pane-tree order, never empty) with `active`'s pane
    /// focused. `main` is the main pane's share in the `main-*` presets.
    pub fn arrange(self, panes: &[u32], active: usize, main: Size) -> Node {
        let active = active.min(panes.len().saturating_sub(1));
        let leaf = |i: usize| Node::Pane {
            pane: panes[i],
            focus: i == active,
        };
        if panes.len() <= 1 {
            return leaf(0);
        }
        let row = |across: bool, of: &[usize]| -> Node {
            if of.len() == 1 {
                return leaf(of[0]);
            }
            Node::Split {
                across,
                children: of.iter().map(|&i| (None, leaf(i))).collect(),
            }
        };
        let all: Vec<usize> = (0..panes.len()).collect();
        match self {
            Preset::EvenHorizontal => row(true, &all),
            Preset::EvenVertical => row(false, &all),
            Preset::MainLeft | Preset::MainTop => {
                let across = self == Preset::MainLeft;
                let rest: Vec<usize> = all.iter().copied().filter(|&i| i != active).collect();
                Node::Split {
                    across,
                    children: vec![(Some(main), leaf(active)), (None, row(!across, &rest))],
                }
            }
            Preset::Grid => {
                let (cols, rows) = grid_shape(panes.len());
                let mut lines: Vec<Node> = (0..rows)
                    .map(|r| {
                        let end = ((r + 1) * cols).min(panes.len());
                        row(true, &all[r * cols..end])
                    })
                    .collect();
                if lines.len() == 1 {
                    return lines.remove(0);
                }
                Node::Split {
                    across: false,
                    children: lines.into_iter().map(|line| (None, line)).collect(),
                }
            }
        }
    }
}

/// Columns and rows for `n` panes: as many columns as the square root rounds
/// up to, and as many rows as that needs. Columns come first, so two panes
/// sit side by side, the better use of a screen wider than it is tall. The
/// last row holds what is left, its panes sharing the full width.
fn grid_shape(n: usize) -> (usize, usize) {
    let mut cols = 1;
    while cols * cols < n {
        cols += 1;
    }
    (cols, n.div_ceil(cols))
}

/// Read `layout.main-size`: `60%` is a share of the tab, `80` that many
/// cells. `None` for anything else, which the caller reports.
pub fn parse_main_size(text: &str) -> Option<Size> {
    let text = text.trim();
    if let Some(percent) = text.strip_suffix('%') {
        let p: f32 = percent.trim().parse().ok()?;
        return (p > 0.0 && p < 100.0).then_some(Size::Fraction(p / 100.0));
    }
    let cells: u16 = text.parse().ok()?;
    (cells > 0).then_some(Size::Cells(cells))
}

/// The name after `current` in `cycle` (`forward`) or before it, wrapping.
/// With no `current`, or one the cycle does not hold, the first name forward
/// and the last back.
pub fn step<'a>(cycle: &'a [String], current: Option<&str>, forward: bool) -> Option<&'a str> {
    if cycle.is_empty() {
        return None;
    }
    let len = cycle.len();
    let at = current.and_then(|c| cycle.iter().position(|n| n == c));
    let next = match (at, forward) {
        (Some(i), true) => (i + 1) % len,
        (Some(i), false) => (i + len - 1) % len,
        (None, true) => 0,
        (None, false) => len - 1,
    };
    Some(cycle[next].as_str())
}

/// The layout a tab was last given, and enough to tell whether it took.
#[derive(Debug, Clone, PartialEq)]
pub struct Given {
    /// The layout.
    pub name: String,
    /// The tab's shape stamp the layout was asked to apply over. Applying
    /// moves the stamp; a refused apply leaves it, so a tab still at this
    /// stamp never got `name`.
    pub over: u64,
    /// The tab's layout before this one, which still holds if it did not.
    pub before: Option<String>,
}

/// The layout a tab at `shape` has, from what it was last `given`: that
/// layout if it took, else the one before it.
pub fn known_layout(given: Option<&Given>, shape: u64) -> Option<String> {
    let given = given?;
    if given.over == shape {
        given.before.clone()
    } else {
        Some(given.name.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN: Size = Size::Fraction(0.6);

    fn ids(n: usize) -> Vec<u32> {
        (1..=n as u32).map(|i| i * 10).collect()
    }

    /// Every pane id in the tree, in order, and the focused ones; and no
    /// split of fewer than two children anywhere.
    fn leaves(node: &Node, out: &mut Vec<u32>, focused: &mut Vec<u32>) {
        match node {
            Node::Pane { pane: id, focus } => {
                out.push(*id);
                if *focus {
                    focused.push(*id);
                }
            }
            Node::Split { children, .. } => {
                assert!(children.len() >= 2, "a split of one: {node:?}");
                for (_, child) in children {
                    leaves(child, out, focused);
                }
            }
        }
    }

    fn widths(node: &Node) -> Vec<usize> {
        match node {
            Node::Split { children, .. } => children
                .iter()
                .map(|(_, row)| match row {
                    Node::Split { children, .. } => children.len(),
                    Node::Pane { .. } => 1,
                })
                .collect(),
            Node::Pane { .. } => vec![1],
        }
    }

    /// Every preset, for one to seven panes, keeps exactly the panes it was
    /// given and focuses the active one.
    #[test]
    fn every_preset_keeps_every_pane_and_focuses_the_active_one() {
        for preset in Preset::ALL {
            for n in 1..=7 {
                for active in 0..n {
                    let panes = ids(n);
                    let tree = preset.arrange(&panes, active, MAIN);
                    let (mut got, mut focused) = (Vec::new(), Vec::new());
                    leaves(&tree, &mut got, &mut focused);
                    got.sort_unstable();
                    assert_eq!(got, panes, "{preset:?} with {n}: {tree:?}");
                    assert_eq!(focused, vec![panes[active]], "{preset:?} with {n}");
                }
            }
        }
    }

    #[test]
    fn one_pane_is_that_pane_whatever_the_preset() {
        for preset in Preset::ALL {
            assert_eq!(
                preset.arrange(&[7], 0, MAIN),
                Node::Pane {
                    pane: 7,
                    focus: true
                }
            );
        }
    }

    #[test]
    fn the_even_presets_are_one_split_in_pane_order() {
        let leaf = |id, focus| (None, Node::Pane { pane: id, focus });
        assert_eq!(
            Preset::EvenHorizontal.arrange(&ids(3), 1, MAIN),
            Node::Split {
                across: true,
                children: vec![leaf(10, false), leaf(20, true), leaf(30, false)],
            }
        );
        assert_eq!(
            Preset::EvenVertical.arrange(&ids(2), 0, MAIN),
            Node::Split {
                across: false,
                children: vec![leaf(10, true), leaf(20, false)],
            }
        );
    }

    /// The main pane is the active one, at `main`'s share; the rest keep
    /// their order on the other side.
    #[test]
    fn the_main_presets_put_the_active_pane_first_at_its_size() {
        let leaf = |id| {
            (
                None,
                Node::Pane {
                    pane: id,
                    focus: false,
                },
            )
        };
        assert_eq!(
            Preset::MainLeft.arrange(&ids(4), 2, MAIN),
            Node::Split {
                across: true,
                children: vec![
                    (
                        Some(MAIN),
                        Node::Pane {
                            pane: 30,
                            focus: true
                        }
                    ),
                    (
                        None,
                        Node::Split {
                            across: false,
                            children: vec![leaf(10), leaf(20), leaf(40)],
                        }
                    ),
                ],
            }
        );
        assert_eq!(
            Preset::MainTop.arrange(&ids(2), 0, Size::Cells(30)),
            Node::Split {
                across: false,
                children: vec![
                    (
                        Some(Size::Cells(30)),
                        Node::Pane {
                            pane: 10,
                            focus: true
                        }
                    ),
                    leaf(20),
                ],
            }
        );
    }

    #[test]
    fn a_grid_is_as_square_as_the_count_allows() {
        assert_eq!(grid_shape(2), (2, 1));
        assert_eq!(grid_shape(3), (2, 2));
        assert_eq!(grid_shape(4), (2, 2));
        assert_eq!(grid_shape(5), (3, 2));
        assert_eq!(grid_shape(7), (3, 3));
        // Two panes are one row, not a split holding one row.
        assert_eq!(widths(&Preset::Grid.arrange(&ids(2), 0, MAIN)), vec![1, 1]);
        assert!(matches!(
            Preset::Grid.arrange(&ids(2), 0, MAIN),
            Node::Split { across: true, .. }
        ));
        // Five: a row of three over a row of two.
        let five = Preset::Grid.arrange(&ids(5), 0, MAIN);
        assert!(matches!(five, Node::Split { across: false, .. }));
        assert_eq!(widths(&five), vec![3, 2]);
        // Seven: the last row is one pane, taking the full width.
        assert_eq!(
            widths(&Preset::Grid.arrange(&ids(7), 0, MAIN)),
            vec![3, 3, 1]
        );
    }

    #[test]
    fn main_size_is_a_percentage_or_cells() {
        assert_eq!(parse_main_size("60%"), Some(Size::Fraction(0.6)));
        assert_eq!(parse_main_size(" 25 % "), Some(Size::Fraction(0.25)));
        assert_eq!(parse_main_size("80"), Some(Size::Cells(80)));
        for bad in ["", "0%", "100%", "150%", "0", "-3", "wide", "60%%"] {
            assert_eq!(parse_main_size(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_cycle_wraps_both_ways() {
        let cycle: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
        assert_eq!(step(&cycle, Some("a"), true), Some("b"));
        assert_eq!(step(&cycle, Some("c"), true), Some("a"));
        assert_eq!(step(&cycle, Some("a"), false), Some("c"));
        assert_eq!(step(&cycle, None, true), Some("a"));
        assert_eq!(step(&cycle, None, false), Some("c"));
        assert_eq!(step(&cycle, Some("gone"), true), Some("a"));
        assert_eq!(step(&[], Some("a"), true), None);
    }

    /// A layout the host refused leaves the tab where it was, so the next
    /// step goes from the layout it still has, not the one it never got.
    #[test]
    fn a_refused_layout_does_not_move_the_cycle() {
        let given = Given {
            name: "grid".into(),
            over: 7,
            before: Some("main-left".into()),
        };
        assert_eq!(
            known_layout(Some(&given), 8).as_deref(),
            Some("grid"),
            "it took"
        );
        assert_eq!(
            known_layout(Some(&given), 7).as_deref(),
            Some("main-left"),
            "refused: the tab never changed"
        );
        assert_eq!(known_layout(None, 7), None);
    }

    #[test]
    fn every_preset_is_found_by_its_name() {
        for preset in Preset::ALL {
            assert_eq!(Preset::named(preset.name()), Some(preset));
        }
        assert_eq!(Preset::named("tiled"), None);
    }
}
