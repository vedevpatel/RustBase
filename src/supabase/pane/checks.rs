//! Keychain checks started by the accounts dialog: whether each account's
//! token is still saved.
//!
//! At most one check runs per account, however often the dialog opens. Each
//! check carries a ticket, and its answer applies only while that ticket is
//! still the account's current one: removing the account or replacing its
//! token cancels the check, so an answer read before that cannot land after
//! it. A finished, cancelled or replaced check drops its task handle.
//!
//! No GPUI here, so the rules are tested directly; the pane stores its
//! `Task`s as `T`.

use std::collections::HashMap;

/// Identifies one check, so a cancelled or replaced one cannot answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Ticket(u64);

pub(super) struct Checks<T> {
    running: HashMap<String, (Ticket, T)>,
    issued: u64,
}

impl<T> Default for Checks<T> {
    fn default() -> Self {
        Self {
            running: HashMap::new(),
            issued: 0,
        }
    }
}

impl<T> Checks<T> {
    /// Starts a check for `account` unless one is already running. `start`
    /// receives the new check's ticket and returns its task. Returns whether
    /// a check was started.
    pub fn start(&mut self, account: &str, start: impl FnOnce(Ticket) -> T) -> bool {
        if self.running.contains_key(account) {
            return false;
        }
        self.issued += 1;
        let ticket = Ticket(self.issued);
        let task = start(ticket);
        self.running.insert(account.to_owned(), (ticket, task));
        true
    }

    /// A check has its answer. Returns whether the answer still applies, and
    /// if it does, lets go of the check.
    pub fn finish(&mut self, account: &str, ticket: Ticket) -> bool {
        let current = self
            .running
            .get(account)
            .is_some_and(|(running, _)| *running == ticket);
        if current {
            self.running.remove(account);
        }
        current
    }

    /// Stops the check for `account`, if one is running: the account was
    /// removed, or its token was replaced.
    pub fn cancel(&mut self, account: &str) {
        self.running.remove(account);
    }

    #[cfg(any(test, feature = "trace"))]
    pub fn running(&self, account: &str) -> bool {
        self.running.contains_key(account)
    }

    #[cfg(any(test, feature = "trace"))]
    pub fn len(&self) -> usize {
        self.running.len()
    }
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    /// Stands in for a task handle; dropped when the check lets go of it.
    type Handle = Rc<()>;

    fn start(checks: &mut Checks<Handle>, account: &str, handle: &Handle) -> Option<Ticket> {
        let mut issued = None;
        checks.start(account, |ticket| {
            issued = Some(ticket);
            handle.clone()
        });
        issued
    }

    #[test]
    fn at_most_one_check_runs_per_account() {
        let mut checks = Checks::default();
        let handle = Handle::default();
        assert!(start(&mut checks, "a", &handle).is_some());
        for _ in 0..5 {
            assert!(start(&mut checks, "a", &handle).is_none());
        }
        assert_eq!(checks.len(), 1);
        assert_eq!(Rc::strong_count(&handle), 2, "only one handle is held");
    }

    #[test]
    fn a_finished_check_lets_go_and_a_new_one_can_start() {
        let mut checks = Checks::default();
        let handle = Handle::default();
        let first = start(&mut checks, "a", &handle).unwrap();
        assert!(checks.finish("a", first));
        assert_eq!(checks.len(), 0);
        assert_eq!(
            Rc::strong_count(&handle),
            1,
            "the finished handle is dropped"
        );
        assert!(!checks.finish("a", first), "an answer applies once");
        assert!(start(&mut checks, "a", &handle).is_some());
    }

    #[test]
    fn a_cancelled_check_cannot_answer() {
        let mut checks = Checks::default();
        let handle = Handle::default();
        let ticket = start(&mut checks, "a", &handle).unwrap();
        checks.cancel("a");
        assert_eq!(
            Rc::strong_count(&handle),
            1,
            "the cancelled handle is dropped"
        );
        assert!(!checks.finish("a", ticket));
    }

    #[test]
    fn an_answer_from_a_replaced_check_does_not_apply() {
        let mut checks = Checks::default();
        let handle = Handle::default();
        let old = start(&mut checks, "a", &handle).unwrap();
        checks.cancel("a");
        let new = start(&mut checks, "a", &handle).unwrap();
        assert_ne!(old, new);
        assert!(!checks.finish("a", old), "the old answer is stale");
        assert!(checks.running("a"), "and does not end the new check");
        assert!(checks.finish("a", new));
    }

    #[test]
    fn accounts_do_not_affect_each_other() {
        let mut checks = Checks::default();
        let handle = Handle::default();
        let a = start(&mut checks, "a", &handle).unwrap();
        let b = start(&mut checks, "b", &handle).unwrap();
        checks.cancel("b");
        assert!(checks.running("a") && !checks.running("b"));
        assert!(
            !checks.finish("a", b),
            "a ticket answers only for its account"
        );
        assert!(checks.finish("a", a));
    }
}
