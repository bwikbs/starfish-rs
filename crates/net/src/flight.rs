//! E162-M1: loads on their way. [`crate::fetch::start`] sends one on a thread; whoever
//! wants the answer finds it here, and waits for it if it must.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Weak};

use url::Url;

use crate::loader::{LoadError, Resource};

/// Tells whether a load is over.
#[derive(Debug, Clone)]
pub struct Ticket(Weak<()>);

impl Ticket {
    /// One for work that owns the other half until it is over.
    pub(crate) fn new() -> (Arc<()>, Ticket) {
        let work = Arc::new(());
        let ticket = Ticket(Arc::downgrade(&work));
        (work, ticket)
    }

    pub fn is_done(&self) -> bool {
        self.0.strong_count() == 0
    }
}

/// The URL, and for a load with CORS the origin and whether with cookies.
pub(crate) type Key = (Option<(String, bool)>, Url);

type Answer = Receiver<Result<Resource, LoadError>>;

/// The loads on their way for a loader that keeps answers.
#[derive(Default)]
pub struct Flights(RefCell<HashMap<Key, (Ticket, Answer)>>);

impl Flights {
    pub(crate) fn add(&self, key: Key, ticket: Ticket, answer: Answer) {
        self.0.borrow_mut().insert(key, (ticket, answer));
    }

    pub(crate) fn ticket(&self, key: &Key) -> Option<Ticket> {
        self.0.borrow().get(key).map(|(ticket, _)| ticket.clone())
    }

    /// The answer, once it is there. `None`: nothing was sent, or it was not allowed to
    /// go where it was led.
    pub(crate) fn land(&self, key: &Key) -> Option<Result<Resource, LoadError>> {
        let (_, answer) = self.0.borrow_mut().remove(key)?;
        answer.recv().ok()
    }
}
