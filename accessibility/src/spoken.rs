//! What a shell last asked assistive technology to say.
use crate::core::window;

use accesskit::{Live, Node, NodeId, Rect, Role, TreeUpdate};

/// Announcement nodes count up from here, clear of the low ids widgets
/// rarely hash to.
const FIRST_SPOKEN: u64 = 1 << 63;

/// The last announcement, kept as live-region nodes in one window's tree
/// until the next announcement replaces it.
///
/// Screen readers read a live region when its node appears and look it up
/// again afterwards, so it must outlive the tree update that added it. A
/// fresh node id per announcement makes repeating the same words heard again.
#[derive(Debug, Default)]
pub struct Spoken {
    window: Option<window::Id>,
    nodes: Vec<(NodeId, String)>,
    next: u64,
}

impl Spoken {
    /// Replaces what was said with `texts`, said on `window` alone.
    pub fn say(&mut self, window: window::Id, texts: Vec<String>) {
        self.window = Some(window);
        self.nodes = texts
            .into_iter()
            .map(|text| {
                let id = NodeId(FIRST_SPOKEN | self.next);
                self.next = (self.next + 1) % FIRST_SPOKEN;
                (id, text)
            })
            .collect();
    }

    /// Adds the kept announcement to `window`'s tree, when it was said there.
    pub fn attach(&self, window: window::Id, update: &mut TreeUpdate) {
        if self.window != Some(window) {
            return;
        }
        let Some(root) = update.tree.as_ref().map(|tree| tree.root) else {
            return;
        };

        for (id, text) in &self.nodes {
            if update.nodes.iter().any(|(node_id, _)| node_id == id) {
                continue;
            }
            let mut node = Node::new(Role::Label);
            // A label reads its words from its value.
            node.set_value(text.clone());
            node.set_live(Live::Assertive);
            node.set_bounds(Rect::default());
            update.nodes.push((*id, node));

            if let Some((_, root)) = update
                .nodes
                .iter_mut()
                .find(|(node_id, _)| *node_id == root)
            {
                root.push_child(*id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TreeBuilder;

    fn tree() -> TreeUpdate {
        TreeBuilder::new("Window").build().update
    }

    fn spoken(update: &TreeUpdate) -> Vec<(NodeId, String)> {
        let root = update.tree.as_ref().unwrap().root;
        let children = update
            .nodes
            .iter()
            .find(|(id, _)| *id == root)
            .map(|(_, node)| node.children().to_vec())
            .unwrap();
        update
            .nodes
            .iter()
            .filter(|(id, node)| node.live() == Some(Live::Assertive) && children.contains(id))
            .map(|(id, node)| (*id, node.value().unwrap().to_owned()))
            .collect()
    }

    #[test]
    fn an_announcement_goes_to_one_window() {
        let (focused, other) = (window::Id::unique(), window::Id::unique());
        let mut said = Spoken::default();
        said.say(focused, vec!["Close".to_owned()]);

        let (mut here, mut there) = (tree(), tree());
        said.attach(focused, &mut here);
        said.attach(other, &mut there);

        assert_eq!(spoken(&here).len(), 1);
        assert_eq!(spoken(&here)[0].1, "Close");
        assert!(spoken(&there).is_empty());
    }

    #[test]
    fn an_announcement_stays_until_the_next_replaces_it() {
        let window = window::Id::unique();
        let mut said = Spoken::default();
        said.say(window, vec!["Close".to_owned()]);

        let mut first = tree();
        said.attach(window, &mut first);
        let mut rebuilt = tree();
        said.attach(window, &mut rebuilt);
        assert_eq!(spoken(&first), spoken(&rebuilt));

        said.say(window, vec!["Sound".to_owned()]);
        let mut next = tree();
        said.attach(window, &mut next);
        assert_eq!(spoken(&next).len(), 1);
        assert_eq!(spoken(&next)[0].1, "Sound");
        assert_ne!(spoken(&next)[0].0, spoken(&first)[0].0);
    }

    #[test]
    fn the_same_words_again_get_a_new_node() {
        let window = window::Id::unique();
        let mut said = Spoken::default();
        said.say(window, vec!["Options".to_owned()]);
        let mut first = tree();
        said.attach(window, &mut first);

        said.say(window, vec!["Options".to_owned()]);
        let mut again = tree();
        said.attach(window, &mut again);

        assert_ne!(spoken(&first)[0].0, spoken(&again)[0].0);
    }

    #[test]
    fn moving_to_another_window_leaves_the_first_silent() {
        let (first, second) = (window::Id::unique(), window::Id::unique());
        let mut said = Spoken::default();
        said.say(first, vec!["Close".to_owned()]);
        said.say(second, vec!["Wi-Fi".to_owned()]);

        let (mut a, mut b) = (tree(), tree());
        said.attach(first, &mut a);
        said.attach(second, &mut b);

        assert!(spoken(&a).is_empty());
        assert_eq!(spoken(&b)[0].1, "Wi-Fi");
    }
}
