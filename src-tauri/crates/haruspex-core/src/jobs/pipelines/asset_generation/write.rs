//! Writing a spec back to disk. Ports `renderAssetSpec`
//! (`src/lib/assets/spec/write.ts`).
//!
//! Keys in a fixed order with two-space indentation, so a job that rewrites
//! the file (the anchor stage writes the palette into it) makes a small diff
//! rather than a reordered file the user has to read in full to trust.
//!
//! Byte for byte the TypeScript's for the same spec, with two exceptions that
//! come from the typed spec (`spec::parse_asset_spec`), not from here: the
//! `normalize` profile is written in its struct's order with only the fields
//! it knows, and a recipe, an edge or a key of the user's own is written with
//! its keys sorted, as `serde_json` keeps them.

use serde::ser::{Serialize, SerializeMap, Serializer};
use serde_json::Value;

use crate::image_ops::profile::AssetKind;
use crate::image_ops::texture::transition::TransitionView;
use crate::jobs::specs::assets::render_json;

use super::spec::{AssetEntry, AssetSpec, TransitionEntry};

/// One entry in `orderedEntry`'s key order.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct OrderedEntry<'a> {
    id: &'a str,
    kind: AssetKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    sheet: Option<&'a str>,
    prompt: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    negative_prompt: Option<&'a str>,
    out: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    size: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seamless: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    seed: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rejected: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    recipe: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    drawn: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    variants: Option<&'a [String]>,
}

impl<'a> From<&'a AssetEntry> for OrderedEntry<'a> {
    fn from(e: &'a AssetEntry) -> Self {
        OrderedEntry {
            id: &e.id,
            kind: e.kind,
            sheet: e.sheet.as_deref(),
            prompt: &e.prompt,
            negative_prompt: e.negative_prompt.as_deref(),
            out: &e.out,
            size: e.size,
            seamless: e.seamless,
            seed: e.seed,
            notes: e.notes.as_deref(),
            rejected: e.rejected.as_deref(),
            recipe: e.recipe.as_ref(),
            drawn: e.drawn.as_deref(),
            variants: e.variants.as_deref(),
        }
    }
}

/// One transition set in `orderedTransition`'s key order.
#[derive(serde::Serialize)]
struct OrderedTransition<'a> {
    id: &'a str,
    view: TransitionView,
    a: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    b: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cap: Option<&'a str>,
    out: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    edge: Option<&'a Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    notes: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rejected: Option<&'a str>,
}

impl<'a> From<&'a TransitionEntry> for OrderedTransition<'a> {
    fn from(t: &'a TransitionEntry) -> Self {
        OrderedTransition {
            id: &t.id,
            view: t.view,
            a: &t.a,
            b: t.b.as_deref(),
            cap: t.cap.as_deref(),
            out: &t.out,
            edge: t.edge.as_ref(),
            notes: t.notes.as_deref(),
            rejected: t.rejected.as_deref(),
        }
    }
}

/// The whole spec in `renderAssetSpec`'s key order.
struct Ordered<'a>(&'a AssetSpec);

impl Serialize for Ordered<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let spec = self.0;
        let mut map = serializer.serialize_map(None)?;
        // The user's own keys first: they are notes about the file, and
        // burying them under a hundred entries makes them invisible.
        for (k, v) in &spec.unknown {
            map.serialize_entry(k, v)?;
        }
        map.serialize_entry("version", &spec.version)?;
        map.serialize_entry("style", &spec.style)?;
        map.serialize_entry("anchor", &spec.anchor)?;
        map.serialize_entry("normalize", &spec.normalize)?;
        let entries: Vec<OrderedEntry<'_>> = spec.entries.iter().map(Into::into).collect();
        map.serialize_entry("entries", &entries)?;
        // Left out when there are none, so a spec without sets is unchanged.
        if let Some(sets) = spec.transitions.as_ref().filter(|t| !t.is_empty()) {
            let sets: Vec<OrderedTransition<'_>> = sets.iter().map(Into::into).collect();
            map.serialize_entry("transitions", &sets)?;
        }
        map.end()
    }
}

/// The file text for a spec: `JSON.stringify` with two-space indents, and a
/// newline.
pub fn render_asset_spec(spec: &AssetSpec) -> String {
    render_json(&Ordered(spec))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::super::spec::fixtures::{entry, spec};
    use super::super::spec::parse_asset_spec;
    use super::*;
    use crate::job_images::LoraRef;

    #[test]
    fn writes_keys_in_the_typescripts_order_and_skips_what_is_unset() {
        let mut s = spec();
        s.unknown.insert("mine".into(), json!("a note"));
        s.style.negative_prompt = Some("blur".into());
        s.style.loras = Some(vec![LoraRef {
            name: "px".into(),
            strength: 0.5,
        }]);
        let mut coin = entry("coin");
        coin.sheet = Some("items".into());
        coin.size = Some(64.0);
        coin.seed = Some(7);
        coin.rejected = Some("a hammer".into());
        s.entries = vec![coin];
        let text = render_asset_spec(&s);
        assert!(
            text.starts_with("{\n  \"mine\": \"a note\",\n  \"version\": 1,\n"),
            "{text}"
        );
        assert!(text.contains(
            "  \"style\": {\n    \"prompt\": \"flat pixel art\",\n    \"negativePrompt\": \
             \"blur\",\n    \"loras\": [\n      {\n        \"name\": \"px\",\n        \
             \"strength\": 0.5\n      }\n    ]\n  },\n"
        ));
        assert!(text.contains(
            "    {\n      \"id\": \"coin\",\n      \"kind\": \"sprite\",\n      \"sheet\": \
             \"items\",\n      \"prompt\": \"a coin\",\n      \"out\": \"out/coin.png\",\n      \
             \"size\": 64,\n      \"seed\": 7,\n      \"rejected\": \"a hammer\"\n    }\n"
        ));
        assert!(text.ends_with("  ]\n}\n"));
        assert!(!text.contains("transitions"));
    }

    #[test]
    fn writes_the_profiles_thresholds_as_the_window_received_them() {
        let text = render_asset_spec(&parse_asset_spec(&render_asset_spec(&spec())).unwrap());
        assert_eq!(text, render_asset_spec(&spec()));
        let s = crate::jobs::specs::assets::derive_plan_asset_spec(&json!({
            "style": { "prompt": "pixel art" },
            "entries": [{ "id": "coin", "kind": "sprite", "prompt": "a gold coin" }]
        }))
        .rendered;
        assert!(s.contains("\"min_island_fraction\": 0.05\n"));
        assert!(s.contains("\"alpha_min\": 0.999,"));
        let round_trip = render_asset_spec(&parse_asset_spec(&s).unwrap());
        assert_eq!(round_trip, s);
    }
}
