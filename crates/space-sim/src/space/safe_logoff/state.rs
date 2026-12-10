//! The transient lease data stored in the original pilot binding.
//! No global character map, database state or replacement-session ownership.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ticket {
    pub(crate) generation: i64,
    pub(crate) character: i64,
    pub(crate) ship: i64,
    pub(crate) system: i64,
    pub(crate) session: i64,
    pub(crate) deadline: i64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Phase { Counting, Ready, Completing }

pub(super) struct Pending {
    pub(super) ticket: Ticket,
    pub(super) phase: Phase,
}

#[derive(Default)]
pub(crate) struct State {
    pub(super) generation: i64,
    pub(super) pending: Option<Pending>,
}

impl State {
    pub(super) fn is(&self, ticket: Ticket, phase: Phase) -> bool {
        self.pending.as_ref().is_some_and(|pending| pending.ticket == ticket && pending.phase == phase)
    }
}
