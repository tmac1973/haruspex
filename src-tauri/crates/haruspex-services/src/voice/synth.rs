//! What a conversation speaks with.

use super::speech::{SampleSink, Synthesize};
use crate::server_util::BoxFuture;
use crate::tts::KokoServer;
use std::sync::Arc;

/// Kokoro, in one of its voices and at its own pace.
pub struct KokoVoice {
    pub koko: Arc<KokoServer>,
    pub voice: String,
}

impl Synthesize for KokoVoice {
    fn stream(&self, text: String, mut on: SampleSink) -> BoxFuture<Result<(), String>> {
        let koko = Arc::clone(&self.koko);
        let voice = self.voice.clone();
        Box::pin(async move {
            let give = |samples| {
                on(samples);
                true
            };
            koko.stream(&text, &voice, 1.0, give).await.map(drop)
        })
    }
}
