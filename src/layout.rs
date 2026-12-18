//! How panes share a tab: a tree where each branch splits its space between
//! two children, side by side or one above the other.

/// A rectangle in window pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
}

/// Which way a split divides its space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// Children sit side by side.
    Horizontal,
    /// Children are stacked.
    Vertical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

impl Direction {
    fn axis(self) -> Axis {
        match self {
            Self::Left | Self::Right => Axis::Horizontal,
            Self::Up | Self::Down => Axis::Vertical,
        }
    }
}

const MIN_RATIO: f32 = 0.1;

/// The gap between the two halves of a split.
#[derive(Clone, Debug, PartialEq)]
pub struct Divider {
    pub rect: Rect,
    pub axis: Axis,
    /// The space the split shares out.
    pub area: Rect,
    /// Where the split is in the tree: at each level, false for the first
    /// child and true for the second.
    pub path: Vec<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Pane(u64),
    Split {
        axis: Axis,
        /// Share of the space given to `first`.
        ratio: f32,
        first: Box<Node>,
        second: Box<Node>,
    },
}

impl Node {
    pub fn contains(&self, pane: u64) -> bool {
        match self {
            Node::Pane(id) => *id == pane,
            Node::Split { first, second, .. } => first.contains(pane) || second.contains(pane),
        }
    }

    /// Pane ids in reading order.
    pub fn panes(&self) -> Vec<u64> {
        let mut out = Vec::new();
        self.collect(&mut out);
        out
    }

    fn collect(&self, out: &mut Vec<u64>) {
        match self {
            Node::Pane(id) => out.push(*id),
            Node::Split { first, second, .. } => {
                first.collect(out);
                second.collect(out);
            }
        }
    }

    /// Splits `target` in two, putting `new` after it. Returns false if
    /// `target` is not in this tree.
    pub fn split(&mut self, target: u64, axis: Axis, new: u64) -> bool {
        match self {
            Node::Pane(id) if *id == target => {
                *self = Node::Split {
                    axis,
                    ratio: 0.5,
                    first: Box::new(Node::Pane(target)),
                    second: Box::new(Node::Pane(new)),
                };
                true
            }
            Node::Pane(_) => false,
            Node::Split { first, second, .. } => {
                first.split(target, axis, new) || second.split(target, axis, new)
            }
        }
    }

    /// The tree without `target`; its sibling takes over the freed space.
    /// `None` when `target` was the only pane.
    pub fn remove(self, target: u64) -> Option<Node> {
        match self {
            Node::Pane(id) if id == target => None,
            pane @ Node::Pane(_) => Some(pane),
            Node::Split { axis, ratio, first, second } => {
                match (first.remove(target), second.remove(target)) {
                    (Some(first), Some(second)) => Some(Node::Split {
                        axis,
                        ratio,
                        first: Box::new(first),
                        second: Box::new(second),
                    }),
                    (Some(rest), None) | (None, Some(rest)) => Some(rest),
                    (None, None) => None,
                }
            }
        }
    }

    /// Moves the nearest divider around `target` that lies across `direction`
    /// by `amount` of its split's space. Returns false if there is none.
    pub fn resize(&mut self, target: u64, direction: Direction, amount: f32) -> bool {
        let Node::Split { axis, ratio, first, second } = self else { return false };
        let child = if first.contains(target) {
            first
        } else if second.contains(target) {
            second
        } else {
            return false;
        };
        // Prefer the innermost matching divider.
        if child.resize(target, direction, amount) {
            return true;
        }
        if *axis != direction.axis() {
            return false;
        }
        let delta = match direction {
            Direction::Right | Direction::Down => amount,
            Direction::Left | Direction::Up => -amount,
        };
        *ratio = (*ratio + delta).clamp(MIN_RATIO, 1.0 - MIN_RATIO);
        true
    }

    /// Sets the share of the split at `path` given to its first child.
    pub fn set_ratio(&mut self, path: &[bool], value: f32) -> bool {
        let Node::Split { ratio, first, second, .. } = self else { return false };
        match path.split_first() {
            None => {
                *ratio = value.clamp(MIN_RATIO, 1.0 - MIN_RATIO);
                true
            }
            Some((false, rest)) => first.set_ratio(rest, value),
            Some((true, rest)) => second.set_ratio(rest, value),
        }
    }

    /// Lays the tree out in `area`, leaving `gap` pixels between panes.
    /// Appends each pane's rectangle and each split's divider.
    pub fn arrange(&self, area: Rect, gap: f32, panes: &mut Vec<(u64, Rect)>, dividers: &mut Vec<Divider>) {
        self.arrange_at(area, gap, &mut Vec::new(), panes, dividers);
    }

    fn arrange_at(
        &self,
        area: Rect,
        gap: f32,
        path: &mut Vec<bool>,
        panes: &mut Vec<(u64, Rect)>,
        dividers: &mut Vec<Divider>,
    ) {
        let Node::Split { axis, ratio, first, second } = self else {
            if let Node::Pane(id) = self {
                panes.push((*id, area));
            }
            return;
        };
        let (first_area, gap_rect, second_area) = match axis {
            Axis::Horizontal => {
                let first_w = ((area.w - gap) * ratio).round().max(0.0);
                let second_x = area.x + first_w + gap;
                (
                    Rect { w: first_w, ..area },
                    Rect { x: area.x + first_w, w: gap, ..area },
                    Rect { x: second_x, w: (area.x + area.w - second_x).max(0.0), ..area },
                )
            }
            Axis::Vertical => {
                let first_h = ((area.h - gap) * ratio).round().max(0.0);
                let second_y = area.y + first_h + gap;
                (
                    Rect { h: first_h, ..area },
                    Rect { y: area.y + first_h, h: gap, ..area },
                    Rect { y: second_y, h: (area.y + area.h - second_y).max(0.0), ..area },
                )
            }
        };
        dividers.push(Divider { rect: gap_rect, axis: *axis, area, path: path.clone() });
        path.push(false);
        first.arrange_at(first_area, gap, path, panes, dividers);
        path.pop();
        path.push(true);
        second.arrange_at(second_area, gap, path, panes, dividers);
        path.pop();
    }
}

/// The pane next to `from` in `direction`: among panes lying on that side,
/// the one whose centre is closest.
pub fn neighbour(panes: &[(u64, Rect)], from: u64, direction: Direction) -> Option<u64> {
    let origin = panes.iter().find(|(id, _)| *id == from)?.1;
    let (ox, oy) = origin.center();
    panes
        .iter()
        .filter(|(id, _)| *id != from)
        .filter(|(_, rect)| match direction {
            Direction::Left => rect.x + rect.w <= origin.x,
            Direction::Right => rect.x >= origin.x + origin.w,
            Direction::Up => rect.y + rect.h <= origin.y,
            Direction::Down => rect.y >= origin.y + origin.h,
        })
        .map(|(id, rect)| {
            let (cx, cy) = rect.center();
            // Distance along the direction of travel counts most; sideways
            // offset breaks ties between panes at the same distance.
            let (along, across) = match direction.axis() {
                Axis::Horizontal => ((cx - ox).abs(), (cy - oy).abs()),
                Axis::Vertical => ((cy - oy).abs(), (cx - ox).abs()),
            };
            (*id, along + across * 2.0)
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(id, _)| id)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { x: 0.0, y: 0.0, w: 1010.0, h: 610.0 };

    fn arranged(node: &Node) -> (Vec<(u64, Rect)>, Vec<Divider>) {
        let (mut panes, mut dividers) = (Vec::new(), Vec::new());
        node.arrange(AREA, 10.0, &mut panes, &mut dividers);
        (panes, dividers)
    }

    /// 1 on the left; 2 above 3 on the right.
    fn three() -> Node {
        let mut node = Node::Pane(1);
        assert!(node.split(1, Axis::Horizontal, 2));
        assert!(node.split(2, Axis::Vertical, 3));
        node
    }

    #[test]
    fn split_shares_space_and_leaves_a_gap() {
        let (panes, dividers) = arranged(&three());
        assert_eq!(panes[0], (1, Rect { x: 0.0, y: 0.0, w: 500.0, h: 610.0 }));
        assert_eq!(panes[1], (2, Rect { x: 510.0, y: 0.0, w: 500.0, h: 300.0 }));
        assert_eq!(panes[2], (3, Rect { x: 510.0, y: 310.0, w: 500.0, h: 300.0 }));
        assert_eq!(dividers.len(), 2);
        assert_eq!(dividers[0].rect, Rect { x: 500.0, y: 0.0, w: 10.0, h: 610.0 });
        assert!(dividers[0].path.is_empty());
        // The split of panes 2 and 3 is the second child of the root.
        assert_eq!(dividers[1].rect, Rect { x: 510.0, y: 300.0, w: 500.0, h: 10.0 });
        assert_eq!((dividers[1].axis, dividers[1].area.x), (Axis::Vertical, 510.0));
        assert_eq!(dividers[1].path, vec![true]);
    }

    #[test]
    fn dragging_a_divider_sets_its_split() {
        let mut node = three();
        assert!(node.set_ratio(&[true], 0.25));
        assert!(node.set_ratio(&[], 0.7));
        let (panes, _) = arranged(&node);
        assert_eq!(panes[0].1.w, 700.0);
        assert_eq!(panes[1].1.h, 150.0);
        // Out-of-range shares are limited; a path to a pane changes nothing.
        assert!(node.set_ratio(&[], 5.0));
        assert_eq!(arranged(&node).0[0].1.w, 900.0);
        assert!(!node.set_ratio(&[false], 0.5));
    }

    #[test]
    fn split_of_unknown_pane_changes_nothing() {
        let mut node = three();
        assert!(!node.split(99, Axis::Vertical, 4));
        assert_eq!(node.panes(), [1, 2, 3]);
    }

    #[test]
    fn removing_a_pane_gives_its_space_to_the_sibling() {
        let node = three().remove(2).unwrap();
        assert_eq!(node.panes(), [1, 3]);
        let (panes, dividers) = arranged(&node);
        assert_eq!(panes[1].1, Rect { x: 510.0, y: 0.0, w: 500.0, h: 610.0 });
        assert_eq!(dividers.len(), 1);
        assert_eq!(Node::Pane(7).remove(7), None);
    }

    #[test]
    fn focus_moves_to_the_nearest_pane_in_a_direction() {
        let (panes, _) = arranged(&three());
        assert_eq!(neighbour(&panes, 1, Direction::Right), Some(2));
        assert_eq!(neighbour(&panes, 2, Direction::Down), Some(3));
        assert_eq!(neighbour(&panes, 3, Direction::Left), Some(1));
        assert_eq!(neighbour(&panes, 3, Direction::Up), Some(2));
        assert_eq!(neighbour(&panes, 1, Direction::Left), None);
        assert_eq!(neighbour(&panes, 2, Direction::Up), None);
    }

    #[test]
    fn resize_moves_the_innermost_matching_divider() {
        let mut node = three();
        // Pane 3's own split is vertical, so "left" reaches the outer divider.
        assert!(node.resize(3, Direction::Left, 0.1));
        assert!(node.resize(3, Direction::Up, 0.1));
        let (panes, _) = arranged(&node);
        assert_eq!(panes[0].1.w, 400.0);
        assert_eq!(panes[1].1.h, 240.0);
        // A single pane has no divider to move.
        assert!(!Node::Pane(1).resize(1, Direction::Left, 0.1));
    }

    #[test]
    fn resize_stops_before_a_pane_disappears() {
        let mut node = three();
        for _ in 0..50 {
            node.resize(1, Direction::Left, 0.1);
        }
        let (panes, _) = arranged(&node);
        assert_eq!(panes[0].1.w, 100.0);
    }
}
