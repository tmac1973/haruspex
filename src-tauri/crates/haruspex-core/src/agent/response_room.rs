//! How much of the window a model call's response gets, as the window's loop
//! sizes it (`src/lib/agent/loop/responseRoom.ts`, `promptReserve`).
//!
//! The prompt fit used to reserve the whole response ceiling on every call. A
//! file-write turn's ceiling is half the window, so a Code turn on a 64K
//! window kept about 22K for its prompt once the system prompt was in, and the
//! model summarised files it no longer had (#1022). The fit reserves less
//! now, and each call is sent whatever room the prompt leaves, up to the
//! ceiling. A call that runs out of room makes the next one reserve it all.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// The least the prompt fit leaves for a response.
const RESPONSE_RESERVE_MIN: usize = 8192;
/// The most a window's own share (an eighth) raises that to.
const RESPONSE_FLOOR_MAX: usize = 32_768;
/// Tokens kept clear between the prompt and the response, for estimate error.
const RESPONSE_ROOM_MARGIN: usize = 256;

/// A turn's memory of whether its last call ran out of room.
#[derive(Clone, Debug, Default)]
pub struct ResponseRoom {
    ran_out: Arc<AtomicBool>,
}

impl ResponseRoom {
    /// What the prompt fit leaves free in a `context_size` window, for a turn
    /// whose responses may run to `ceiling`.
    pub fn reserve(&self, context_size: usize, ceiling: usize) -> usize {
        if self.ran_out.load(Ordering::Relaxed) {
            return ceiling;
        }
        let floor = (context_size / 8).min(RESPONSE_FLOOR_MAX);
        ceiling.min(RESPONSE_RESERVE_MIN.max(floor))
    }

    /// The `max_tokens` to send with a `prompt`-token prompt: the room it
    /// leaves, up to `ceiling` and never below `reserve`. With no known
    /// window (0), the ceiling.
    pub fn limit(context_size: usize, prompt: usize, ceiling: usize, reserve: usize) -> usize {
        if context_size == 0 {
            return ceiling;
        }
        let room = context_size.saturating_sub(prompt + RESPONSE_ROOM_MARGIN);
        reserve.max(ceiling.min(room))
    }

    /// Note how a call ended: one cut off for length makes the next reserve
    /// the whole ceiling.
    pub fn finished(&self, finish_reason: &str) {
        self.ran_out
            .store(finish_reason == "length", Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fit_reserves_a_share_of_the_window_not_the_whole_ceiling() {
        let room = ResponseRoom::default();
        // A Code turn on a 64K window, writing a file: ceiling half the window.
        assert_eq!(room.reserve(65_536, 32_768), 8192);
        // A 256K window keeps its eighth, up to 32K.
        assert_eq!(room.reserve(262_144, 65_536), 32_768);
        // Never more than the ceiling.
        assert_eq!(room.reserve(65_536, 4096), 4096);
    }

    #[test]
    fn a_call_cut_off_for_length_makes_the_next_reserve_it_all() {
        let room = ResponseRoom::default();
        room.finished("length");
        assert_eq!(room.reserve(65_536, 32_768), 32_768);
        room.finished("stop");
        assert_eq!(room.reserve(65_536, 32_768), 8192);
    }

    #[test]
    fn a_call_is_sent_the_room_its_prompt_leaves() {
        // 20K prompt in a 64K window, ceiling 32K: the whole ceiling fits.
        assert_eq!(ResponseRoom::limit(65_536, 20_000, 32_768, 8192), 32_768);
        // 50K prompt: what's left, less the margin.
        assert_eq!(ResponseRoom::limit(65_536, 50_000, 32_768, 8192), 15_280);
        // Never below what the fit reserved.
        assert_eq!(ResponseRoom::limit(65_536, 60_000, 32_768, 8192), 8192);
        // No known window: the ceiling.
        assert_eq!(ResponseRoom::limit(0, 60_000, 32_768, 8192), 32_768);
    }
}
