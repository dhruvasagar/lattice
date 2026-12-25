//! Layout history: per tab, the arrangements it has had, so
//! `:layout-undo` and `:layout-redo` can walk back and forth through them.
//! Design: `docs/dev/architecture/layout.md` §9.
//!
//! Pure, so the walk and the restore are tested without a host. The ring
//! is fed every arrangement a tab takes (each `layout-changed`), so the one
//! before an apply is always the last one heard; undo applies it back with
//! its panes as they are now, never their content.

use std::collections::{BTreeSet, VecDeque};

use crate::presets::{Node, Size};

/// One arrangement of a tab.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The tab's shape stamp when it had this arrangement.
    pub shape: u64,
    /// The panes, by id, with their sizes and which was focused.
    pub tree: Node<u32>,
    /// Each pane's buffer then, for a pane closed since.
    pub buffers: Vec<(u32, u32)>,
}

/// One tab's history.
#[derive(Debug, Default)]
pub struct Ring {
    /// The arrangement the tab has now, as last heard.
    current: Option<Entry>,
    /// Earlier arrangements, oldest first.
    past: VecDeque<Entry>,
    /// Arrangements undone, the next redo last.
    future: Vec<Entry>,
    /// A walk applied and not yet heard: the change it makes is neither an
    /// arrangement to undo to nor a reason to forget the redos.
    walk: Option<Walk>,
}

/// A walk on its way: where it went, and the tree it applied, to tell its
/// change from the user's.
#[derive(Debug)]
struct Walk {
    to: Entry,
    back: bool,
    tree: Node<Leaf>,
    /// The tab's shape when the walk was made: still that shape later, and
    /// the walk never landed.
    from: u64,
}

impl Ring {
    /// The tab took arrangement `now`. The one before joins the past, at
    /// most `depth` of them kept, and the redos are forgotten: a new change
    /// starts a new future. The same shape again is the same arrangement
    /// showing other buffers: it is kept as the current one, so a pane
    /// closed later comes back with what it showed last.
    ///
    /// A walk on its way is its own change when `now` is the tree it
    /// applied: the same splits, the panes it kept where it put them, and a
    /// pane wherever it brought one back. Those come back under new ids, and
    /// every arrangement the ring holds is told them, so the next walk keeps
    /// them rather than closing them and making them again. Anything else
    /// means the walk was refused and this is the user's change: the walk is
    /// put back and the change taken as any other.
    pub fn heard(&mut self, now: Entry, depth: usize) {
        if let Some(current) = self.current.as_mut() {
            if current.shape == now.shape {
                *current = now;
                return;
            }
        }
        if let Some(walk) = self.walk.take() {
            let mut renamed = Vec::new();
            if same_tree(&walk.tree, &now.tree, &mut renamed) {
                for entry in self.past.iter_mut().chain(self.future.iter_mut()) {
                    rename(entry, &renamed);
                }
                self.current = Some(now);
                return;
            }
            self.put_back(walk);
        }
        if let Some(before) = self.current.replace(now) {
            self.past.push_back(before);
            while self.past.len() > depth.max(1) {
                self.past.pop_front();
            }
            self.future.clear();
        }
    }

    /// Whether a walk is on its way, not yet heard.
    pub fn walking(&self) -> bool {
        self.walk.is_some()
    }

    /// A walk made from `shape` that the tab still has never landed (the
    /// host refused it, or its tab was not the one in front): forget it, its
    /// stacks put back, so the next one can be made.
    pub fn forget_walk_from(&mut self, shape: u64) {
        if self.walk.as_ref().is_some_and(|walk| walk.from == shape) {
            if let Some(walk) = self.walk.take() {
                self.put_back(walk);
            }
        }
    }

    fn put_back(&mut self, walk: Walk) {
        if walk.back {
            self.future.pop();
            self.past.push_back(walk.to);
        } else {
            self.past.pop_back();
            self.future.push(walk.to);
        }
    }

    /// The arrangement to undo to, from `live`, which the tab has now and
    /// which a redo then returns to. `None` with nothing to undo.
    pub fn back(&mut self, live: Entry) -> Option<Entry> {
        let to = self.past.pop_back()?;
        self.future.push(live);
        Some(to)
    }

    /// The arrangement to redo to, from `live`. `None` with nothing undone.
    pub fn forward(&mut self, live: Entry) -> Option<Entry> {
        let to = self.future.pop()?;
        self.past.push_back(live);
        Some(to)
    }

    /// The walk to `to` is applied as `tree`, from a tab of shape `from`:
    /// listen for its change.
    pub fn applied(&mut self, to: Entry, back: bool, tree: Node<Leaf>, from: u64) {
        self.walk = Some(Walk {
            to,
            back,
            tree,
            from,
        });
    }

    /// A walk to an arrangement it cannot or need not make (nothing is left
    /// of it, or it is the tab as it is): forget it, as if the walk had not
    /// been made, so the next undo goes on past it.
    pub fn discard(&mut self, back: bool) {
        if back {
            self.future.pop();
        } else {
            self.past.pop_back();
        }
    }

    #[cfg(test)]
    fn depths(&self) -> (usize, usize) {
        (self.past.len(), self.future.len())
    }
}

/// Whether `now` is the tree a walk applied, ignoring sizes, which the host
/// shares out again. Each pane brought back is recorded as (its id then,
/// its id now) in `renamed`.
fn same_tree(applied: &Node<Leaf>, now: &Node<u32>, renamed: &mut Vec<(u32, u32)>) -> bool {
    match (applied, now) {
        (Node::Pane { pane, .. }, Node::Pane { pane: id, .. }) => match pane {
            Leaf::Existing(kept) => kept == id,
            Leaf::Buffer { pane, .. } => {
                renamed.push((*pane, *id));
                true
            }
        },
        (
            Node::Split { across, children },
            Node::Split {
                across: now_across,
                children: now_children,
            },
        ) => {
            across == now_across
                && children.len() == now_children.len()
                && children
                    .iter()
                    .zip(now_children)
                    .all(|((_, a), (_, b))| same_tree(a, b, renamed))
        }
        _ => false,
    }
}

fn rename(entry: &mut Entry, renamed: &[(u32, u32)]) {
    let new = |pane: u32| {
        renamed
            .iter()
            .find(|(old, _)| *old == pane)
            .map_or(pane, |(_, new)| *new)
    };
    rename_tree(&mut entry.tree, &new);
    for (pane, _) in &mut entry.buffers {
        *pane = new(*pane);
    }
}

fn rename_tree(node: &mut Node<u32>, new: &dyn Fn(u32) -> u32) {
    match node {
        Node::Pane { pane, .. } => *pane = new(*pane),
        Node::Split { children, .. } => {
            for (_, child) in children {
                rename_tree(child, new);
            }
        }
    }
}

/// Whether restoring would change nothing: every pane kept, in the same
/// splits, at the same sizes, with focus where it is.
pub fn is_unchanged(restored: &Node<Leaf>, live: &Node<u32>) -> bool {
    match (restored, live) {
        (
            Node::Pane {
                pane: Leaf::Existing(kept),
                focus,
            },
            Node::Pane {
                pane,
                focus: live_focus,
            },
        ) => kept == pane && focus == live_focus,
        (
            Node::Split { across, children },
            Node::Split {
                across: live_across,
                children: live_children,
            },
        ) => {
            across == live_across
                && children.len() == live_children.len()
                && children
                    .iter()
                    .zip(live_children)
                    .all(|((size, a), (live_size, b))| size == live_size && is_unchanged(a, b))
        }
        _ => false,
    }
}

/// What a restored pane shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leaf {
    /// A pane the tab still has, kept as it is.
    Existing(u32),
    /// A pane closed since (`pane` was its id), brought back with the
    /// buffer it showed.
    Buffer { pane: u32, buffer: u32 },
}

/// `entry` as the tab can have it again: a pane still in it (`live`) as
/// it is, a pane closed since with its buffer if that is still `open`, and
/// otherwise left out, its split closing up around it. A split left with
/// one child is that child; one that lost a child shares out the room
/// the lost one had (shares dropped, cells kept). `None` when no pane is
/// left. Focus stays where it was, or goes to the first pane when that one
/// is gone.
pub fn restore(
    entry: &Entry,
    live: &BTreeSet<u32>,
    open: impl Fn(u32) -> bool,
) -> Option<Node<Leaf>> {
    let leaf = |pane: u32| -> Option<Leaf> {
        if live.contains(&pane) {
            return Some(Leaf::Existing(pane));
        }
        let buffer = entry.buffers.iter().find(|(p, _)| *p == pane)?.1;
        open(buffer).then_some(Leaf::Buffer { pane, buffer })
    };
    let mut tree = prune(&entry.tree, &leaf)?;
    if !has_focus(&tree) {
        focus_first(&mut tree);
    }
    Some(tree)
}

fn prune(node: &Node<u32>, leaf: &dyn Fn(u32) -> Option<Leaf>) -> Option<Node<Leaf>> {
    match node {
        Node::Pane { pane, focus } => leaf(*pane).map(|pane| Node::Pane {
            pane,
            focus: *focus,
        }),
        Node::Split { across, children } => {
            let kept: Vec<(Option<Size>, Node<Leaf>)> = children
                .iter()
                .filter_map(|(size, child)| prune(child, leaf).map(|child| (*size, child)))
                .collect();
            let lost = kept.len() < children.len();
            match kept.len() {
                0 => None,
                1 => kept.into_iter().next().map(|(_, child)| child),
                _ => Some(Node::Split {
                    across: *across,
                    children: if lost {
                        kept.into_iter()
                            .map(|(size, child)| {
                                (size.filter(|s| matches!(s, Size::Cells(_))), child)
                            })
                            .collect()
                    } else {
                        kept
                    },
                }),
            }
        }
    }
}

fn has_focus<P>(node: &Node<P>) -> bool {
    match node {
        Node::Pane { focus, .. } => *focus,
        Node::Split { children, .. } => children.iter().any(|(_, c)| has_focus(c)),
    }
}

fn focus_first<P>(node: &mut Node<P>) {
    match node {
        Node::Pane { focus, .. } => *focus = true,
        Node::Split { children, .. } => {
            if let Some((_, first)) = children.first_mut() {
                focus_first(first);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane(id: u32, focus: bool) -> Node<u32> {
        Node::Pane { pane: id, focus }
    }

    fn entry(shape: u64, tree: Node<u32>) -> Entry {
        Entry {
            shape,
            tree,
            buffers: vec![(1, 11), (2, 12), (3, 13)],
        }
    }

    fn three(shape: u64) -> Entry {
        entry(
            shape,
            Node::Split {
                across: true,
                children: vec![
                    (Some(Size::Fraction(0.5)), pane(1, true)),
                    (Some(Size::Cells(20)), pane(2, false)),
                    (None, pane(3, false)),
                ],
            },
        )
    }

    /// A walk landing as it was applied, every pane kept.
    fn lands(ring: &mut Ring, to: Entry, back: bool, shape: u64) {
        let tree = restore(&to, &BTreeSet::from([1, 2, 3]), |_| true).unwrap();
        ring.applied(to.clone(), back, tree, 0);
        ring.heard(Entry { shape, ..to }, 50);
    }

    fn one(shape: u64) -> Entry {
        Entry {
            shape,
            tree: pane(1, true),
            buffers: vec![(1, 11)],
        }
    }

    #[test]
    fn undo_walks_back_and_redo_forward() {
        let mut ring = Ring::default();
        ring.heard(one(1), 50);
        ring.heard(three(2), 50);
        assert_eq!(ring.depths(), (1, 0));

        let undone = ring.back(three(2)).unwrap();
        assert_eq!(undone.shape, 1);
        lands(&mut ring, undone, true, 3);
        assert_eq!(
            ring.depths(),
            (0, 1),
            "the walk's own change is not history"
        );
        assert!(ring.back(one(3)).is_none(), "nothing before");

        let redone = ring.forward(one(3)).unwrap();
        assert_eq!(redone.shape, 2);
        lands(&mut ring, redone, false, 4);
        assert_eq!(ring.depths(), (1, 0));
    }

    #[test]
    fn a_new_change_forgets_the_redos() {
        let mut ring = Ring::default();
        ring.heard(one(1), 50);
        ring.heard(three(2), 50);
        let undone = ring.back(three(2)).unwrap();
        lands(&mut ring, undone, true, 3);
        assert_eq!(ring.depths(), (0, 1));
        ring.heard(three(5), 50);
        assert_eq!(ring.depths(), (1, 0), "redo is cleared");
        assert!(ring.forward(three(5)).is_none());
    }

    /// A walk the host refused never lands: the next change is the user's,
    /// and the walk's stacks are put back before it is taken.
    #[test]
    fn a_refused_walk_does_not_swallow_the_next_change() {
        let mut ring = Ring::default();
        ring.heard(one(1), 50);
        ring.heard(three(2), 50);
        let undone = ring.back(three(2)).unwrap();
        let tree = restore(&undone, &BTreeSet::from([1, 2, 3]), |_| true).unwrap();
        ring.applied(undone, true, tree, 2);
        // The user resized instead, and the undo was refused.
        ring.heard(three(6), 50);
        assert!(!ring.walking());
        assert_eq!(ring.depths(), (2, 0), "both arrangements are history");
        assert_eq!(ring.back(three(6)).unwrap().shape, 2);
    }

    /// A walk that never landed (its tab went behind another, say) is
    /// forgotten when the tab is found as it was, and the next walk is made.
    #[test]
    fn a_walk_that_never_landed_is_forgotten() {
        let mut ring = Ring::default();
        ring.heard(one(1), 50);
        ring.heard(three(2), 50);
        let undone = ring.back(three(2)).unwrap();
        let tree = restore(&undone, &BTreeSet::from([1, 2, 3]), |_| true).unwrap();
        ring.applied(undone, true, tree, 2);
        ring.forget_walk_from(7);
        assert!(
            ring.walking(),
            "the tab has changed since: it may still land"
        );
        ring.forget_walk_from(2);
        assert!(!ring.walking());
        assert_eq!(ring.depths(), (1, 0), "as before the walk");
    }

    /// A pane a walk brings back has a new id; the arrangements still held
    /// learn it, so the next walk keeps that pane instead of closing it and
    /// making another.
    #[test]
    fn a_pane_brought_back_is_known_by_its_new_id() {
        let mut ring = Ring::default();
        ring.heard(one(1), 50);
        ring.heard(three(2), 50);
        let mut two = three(3);
        two.tree = Node::Split {
            across: true,
            children: vec![(None, pane(1, true)), (None, pane(2, false))],
        };
        two.buffers.truncate(2);
        ring.heard(two.clone(), 50);
        // Undo the close of pane 3: it comes back as pane 9.
        let undone = ring.back(two).unwrap();
        let tree = restore(&undone, &BTreeSet::from([1, 2]), |_| true).unwrap();
        ring.applied(undone, true, tree, 3);
        let mut landed = three(4);
        landed.tree = Node::Split {
            across: true,
            children: vec![
                (None, pane(1, true)),
                (None, pane(2, false)),
                (None, pane(9, false)),
            ],
        };
        landed.buffers[2] = (9, 13);
        ring.heard(landed.clone(), 50);
        assert!(!ring.walking(), "landed");
        let before = ring.back(landed).unwrap();
        assert_eq!(before.shape, 1);
        let redo = ring.forward(one(5)).unwrap();
        let ids: Vec<u32> = redo.buffers.iter().map(|(pane, _)| *pane).collect();
        assert_eq!(ids, vec![1, 2, 9], "the redo names the pane as it is now");
    }

    /// A restore that is the tab as it is changes nothing.
    #[test]
    fn a_restore_of_the_tab_as_it_is_is_unchanged() {
        let live = three(1);
        let same = restore(&live, &BTreeSet::from([1, 2, 3]), |_| true).unwrap();
        assert!(is_unchanged(&same, &live.tree));
        let fewer = restore(&live, &BTreeSet::from([1, 2]), |_| false).unwrap();
        assert!(!is_unchanged(&fewer, &live.tree));
    }

    /// What the panes show changing, the shape not, is the same arrangement
    /// with newer buffers: nothing to undo to, and nothing lost to redo.
    #[test]
    fn other_buffers_in_the_same_shape_update_the_arrangement() {
        let mut ring = Ring::default();
        ring.heard(entry(1, pane(1, true)), 50);
        ring.heard(three(2), 50);
        let mut shown = three(2);
        shown.buffers = vec![(1, 11), (2, 12), (3, 99)];
        ring.heard(shown, 50);
        assert_eq!(ring.depths(), (1, 0), "nothing new to undo to");
        // Pane 3 closes: undoing that brings it back with what it showed last.
        ring.heard(entry(3, pane(1, true)), 50);
        let undone = ring.back(entry(3, pane(1, true))).unwrap();
        assert_eq!(undone.buffers[2], (3, 99));
    }

    #[test]
    fn the_past_keeps_at_most_its_depth_and_ignores_no_change() {
        let mut ring = Ring::default();
        for shape in 0..10 {
            ring.heard(entry(shape, pane(1, true)), 3);
            ring.heard(entry(shape, pane(1, true)), 3);
        }
        assert_eq!(ring.depths(), (3, 0));
    }

    #[test]
    fn a_discarded_walk_forgets_the_arrangement() {
        let mut ring = Ring::default();
        ring.heard(entry(1, pane(1, true)), 50);
        ring.heard(entry(2, pane(2, true)), 50);
        ring.heard(three(3), 50);
        ring.back(three(3)).unwrap();
        ring.discard(true);
        assert_eq!(ring.depths(), (1, 0), "the arrangement walked to is gone");
        // And the next change is heard as one.
        ring.heard(three(4), 50);
        assert_eq!(ring.depths(), (2, 0));
        assert_eq!(ring.back(three(4)).unwrap().shape, 3);
    }

    /// Every pane still there: the arrangement exactly, sizes and focus.
    #[test]
    fn a_restore_with_every_pane_is_the_arrangement() {
        let live = BTreeSet::from([1, 2, 3]);
        let restored = restore(&three(1), &live, |_| true).unwrap();
        assert_eq!(
            restored,
            Node::Split {
                across: true,
                children: vec![
                    (
                        Some(Size::Fraction(0.5)),
                        Node::Pane {
                            pane: Leaf::Existing(1),
                            focus: true
                        }
                    ),
                    (
                        Some(Size::Cells(20)),
                        Node::Pane {
                            pane: Leaf::Existing(2),
                            focus: false
                        }
                    ),
                    (
                        None,
                        Node::Pane {
                            pane: Leaf::Existing(3),
                            focus: false
                        }
                    ),
                ],
            }
        );
    }

    /// A closed pane comes back with its buffer while that is open, and is
    /// left out once it is not; shares around a lost pane are dropped.
    #[test]
    fn a_closed_pane_comes_back_only_with_its_buffer() {
        let live = BTreeSet::from([1, 2]);
        let back = restore(&three(1), &live, |_| true).unwrap();
        let Node::Split { children, .. } = &back else {
            panic!("{back:?}")
        };
        assert_eq!(
            children[2].1,
            Node::Pane {
                pane: Leaf::Buffer {
                    pane: 3,
                    buffer: 13
                },
                focus: false
            }
        );

        let gone = restore(&three(1), &live, |buffer| buffer != 13).unwrap();
        let Node::Split { children, .. } = &gone else {
            panic!("{gone:?}")
        };
        assert_eq!(children.len(), 2);
        assert_eq!(children[0].0, None, "a share is dropped");
        assert_eq!(children[1].0, Some(Size::Cells(20)), "cells are kept");
    }

    /// A split left one pane is that pane; with none, nothing is left;
    /// focus moves to the first pane when its own is gone.
    #[test]
    fn a_split_closes_up_and_focus_moves() {
        let only = restore(&three(1), &BTreeSet::from([2]), |_| false).unwrap();
        assert_eq!(
            only,
            Node::Pane {
                pane: Leaf::Existing(2),
                focus: true
            }
        );
        assert_eq!(restore(&three(1), &BTreeSet::new(), |_| false), None);
    }
}
