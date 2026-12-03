//! Per-turn recovery & nudge state (`NudgeState`) matching `src/lib/agent/loop/nudges.ts`.

use std::collections::HashSet;

pub const MAKING_TOOLS: &[&str] = &[
    "generate_image",
    "edit_image",
    "upscale_image",
    "generate_video",
    "upscale_video",
    "generate_music",
    "edit_music",
    "generate_speech",
    "make_asset",
    "delegate_3d",
];

pub const MAX_FILE_WRITE_RETRIES: u32 = 2;
pub const MAX_TRUNCATION_RETRIES: u32 = 2;
pub const MAX_LENGTH_CONTINUE_RETRIES: u32 = 2;
pub const MAX_MALFORMED_TOOL_CALL_RETRIES: u32 = 3;
pub const MAX_MID_ANSWER_LENGTH_CONTINUES: u32 = 5;

#[derive(Clone, Debug, Default)]
pub struct NudgeState {
    pub file_written: bool,
    pub file_write_retries: u32,
    pub truncation_retries: u32,
    pub length_continue_retries: u32,
    pub malformed_tool_call_retries: u32,
    pub mid_answer_length_continues: u32,
    pub web_search_used: bool,
    pub image_search_used: bool,
    pub something_made: bool,
    pub research_nudged: bool,
    pub phantom_image_nudged: bool,
    pub diversity_nudged: bool,
    pub pending_narrate_recovery: bool,
    pub fetched_urls: HashSet<String>,
    pub fetched_image_urls: HashSet<String>,
}

impl NudgeState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record_tool_outcome(
        &mut self,
        tool_name: &str,
        is_error: bool,
        args_url: Option<&str>,
        hero_images: &[String],
    ) {
        if !is_error && tool_name.starts_with("fs_write_") {
            self.file_written = true;
        }
        if tool_name == "web_search" {
            self.web_search_used = true;
        }
        if tool_name == "image_search" {
            self.image_search_used = true;
        }
        if !is_error && MAKING_TOOLS.contains(&tool_name) {
            self.something_made = true;
        }
        if !is_error && (tool_name == "fetch_url" || tool_name == "research_url") {
            if let Some(u) = args_url {
                self.fetched_urls.insert(u.to_string());
            }
            for img in hero_images {
                self.fetched_image_urls.insert(img.clone());
            }
        }
    }

    pub fn needs_research_nudge(&self, used_tools: bool, image_only_request: bool) -> bool {
        used_tools
            && self.image_search_used
            && !self.web_search_used
            && self.fetched_urls.is_empty()
            && !image_only_request
            && !self.something_made
            && !self.research_nudged
    }

    pub fn needs_phantom_image_nudge(&self, wrote_unverified_image: bool) -> bool {
        wrote_unverified_image && !self.image_search_used && !self.phantom_image_nudged
    }

    pub fn needs_diversity_nudge(&self) -> bool {
        self.web_search_used
            && self.fetched_urls.len() <= 1
            && !self.something_made
            && !self.diversity_nudged
    }

    pub fn needs_file_write_nudge(&self, expects_file_output: bool) -> bool {
        expects_file_output
            && !self.file_written
            && self.file_write_retries < MAX_FILE_WRITE_RETRIES
    }

    pub fn arm_narrate_recovery(&mut self) {
        self.pending_narrate_recovery = true;
    }

    pub fn consume_narrate_recovery(&mut self) -> bool {
        let was = self.pending_narrate_recovery;
        self.pending_narrate_recovery = false;
        was
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_fetched_hero_images_and_phantom_nudge() {
        let mut state = NudgeState::new();
        state.record_tool_outcome(
            "fetch_url",
            false,
            Some("https://example.com"),
            &["https://example.com/hero.jpg".into()],
        );
        assert!(state
            .fetched_image_urls
            .contains("https://example.com/hero.jpg"));
        assert!(!state.needs_phantom_image_nudge(false));
        assert!(state.needs_phantom_image_nudge(true));
        state.phantom_image_nudged = true;
        assert!(!state.needs_phantom_image_nudge(true));
    }
}
