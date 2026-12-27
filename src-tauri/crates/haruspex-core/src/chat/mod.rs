//! Rust Chat & Notebook turn orchestrator, mid-turn steering, citations, and reply images.

pub mod citations;
pub mod images;
pub mod live;
pub mod notebook;
pub mod notice;
pub mod steering;
mod summarize;
pub mod turn;

pub use citations::extract_citation_urls;
pub use images::{extract_markdown_image_urls, resolve_reply_images};
pub use live::ChatTurnLive;
pub use notice::NoticePolicy;
pub use steering::ActiveChatTurns;
pub use turn::{
    ChatSendTurnRequest, ChatTurnAck, ChatTurnService, CoreEphemeralTurnRequest,
    CoreEphemeralTurnResponse, TurnOutcome,
};
