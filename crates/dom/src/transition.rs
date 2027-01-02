//! E234-M2: the view transition of a document (CSS View Transitions 1 and 2): what the
//! styles, the layout and the painter have to know of it. Scripts never see its nodes.

use std::any::Any;
use std::rc::Rc;

use crate::{Document, NodeId};

/// An active view transition.
#[derive(Clone, Default)]
pub struct ViewTransition {
    /// The element `view-transition`, the last child of the root element in the tree that is
    /// shown but of nothing in the document. Its elements are called as the pseudo-elements
    /// they are, with the attributes `name` and `class`.
    pub root: Option<NodeId>,
    /// The "dynamic view transition style sheet", a part of that of the user agent.
    pub css: String,
    pub types: Vec<String>,
    /// The elements that are painted in their `view-transition-new` only: each with that one.
    pub taken: Vec<(NodeId, NodeId)>,
    /// What a `view-transition-old` shows.
    pub pictures: Vec<(NodeId, Rc<dyn Any>)>,
    /// What the page shows while its rendering is suppressed.
    pub held: Option<Rc<dyn Any>>,
}

impl ViewTransition {
    /// Whether `element` is painted elsewhere.
    pub fn takes(&self, element: NodeId) -> bool {
        self.taken.iter().any(|t| t.0 == element)
    }
}

impl Document {
    pub fn transition(&self) -> Option<&Rc<ViewTransition>> {
        self.transition.1.as_ref()
    }

    pub fn set_transition(&mut self, t: Option<ViewTransition>) {
        if t.is_some() || self.transition.1.is_some() {
            self.transition = (self.transition.0 + 1, t.map(Rc::new));
            self.mutation_version += 1;
        }
    }

    /// Another number for each `set_transition`.
    pub fn transition_version(&self) -> u64 {
        self.transition.0
    }

    /// The root element.
    pub fn document_element(&self) -> Option<NodeId> {
        std::iter::successors(self.first_child(self.root), |&c| self.next_sibling(c)).find(|&c| self.tag_name(c).is_some())
    }

    /// Whether `n` is a pseudo-element of the transition, all of which are the root element's.
    pub fn in_transition(&self, n: NodeId) -> bool {
        let root = self.transition().and_then(|t| t.root);
        root.is_some() && std::iter::successors(Some(n), |&n| self.parent(n)).last() == root
    }

    /// `n`, or the element it is a pseudo-element of.
    pub fn originating(&self, n: NodeId) -> NodeId {
        if self.in_transition(n) { self.document_element().unwrap_or(n) } else { n }
    }

    /// The parent, in the tree that is shown.
    pub(crate) fn parent_shown(&self, n: NodeId) -> Option<NodeId> {
        self.parent(n).or_else(|| {
            self.transition().filter(|t| t.root == Some(n))?;
            self.document_element()
        })
    }
}
