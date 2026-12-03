//! Tracks loaded skill instructions within a turn so domain-specific tools
//! can verify or preload their covering skill without duplicating it.

use std::collections::HashSet;

#[derive(Clone, Debug, Default)]
pub struct SkillGate {
    loaded: HashSet<String>,
}

impl SkillGate {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mark_loaded(&mut self, slug: impl Into<String>) {
        self.loaded.insert(slug.into());
    }

    pub fn is_loaded(&self, slug: &str) -> bool {
        self.loaded.contains(slug)
    }

    pub fn loaded_set_mut(&mut self) -> &mut HashSet<String> {
        &mut self.loaded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_loaded_skills() {
        let mut gate = SkillGate::new();
        assert!(!gate.is_loaded("slides"));
        gate.mark_loaded("slides");
        assert!(gate.is_loaded("slides"));
    }
}
