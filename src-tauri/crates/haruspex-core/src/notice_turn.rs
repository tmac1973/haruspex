//! How a turn no page started went: one that tells a chat or Code session
//! a background command or task has ended (`chat::notice`, `code::notice`).

/// How a notice turn went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NoticeEnd {
    /// It ran and its messages are in the session's thread.
    Saved,
    /// The session had a turn running, or a newer turn replaced this one
    /// before it ended: the notice has not been given, so try again later.
    Busy,
    /// The session or its folder is gone: nobody to tell.
    Gone(String),
    /// It could not start, or (in a chat) no model answered it: try again
    /// later.
    Failed(String),
}
