//! `make_asset`: a sprite, icon or picture for the project, drawn by the
//! image model and finished as the asset job finishes one. This is what the
//! rest of the core has to know of it: its name, its line in the prompt and
//! its schema. The image models live in the host, so the host runs it
//! (`host_tools::media::make_asset` in `haruspex-services`), with a window or
//! without. Textures are drawn by code, by [`super::draw_texture`].
//!
//! The Code tab has it while its Sprites and icons helper is on, and the
//! Shell with Full access. See [`ASSET_TOOL_FAMILY`].

use serde_json::json;

use crate::tools::registry::{ToolDefinition, ToolMeta, ASSET_TOOL_FAMILY};

pub const MAKE_ASSET_TOOL: &str = "make_asset";

/// Its line in the Code system prompt, while the session is offered it.
pub const MAKE_ASSET_PROMPT: &str =
    "- make_asset — make a sprite, icon or picture file for the project.";

/// The edge each kind is made at when the call names none.
pub const SPRITE_SIZE: u32 = 64;
pub const ICON_SIZE: u32 = 32;
pub const IMAGE_SIZE: u32 = 1024;

pub fn definition() -> (ToolDefinition, ToolMeta) {
    (
        ToolDefinition::function(
            MAKE_ASSET_TOOL,
            "Make an image file for the project: a sprite or icon made the way a game asset \
             should be (transparent background, cropped, sized, reduced to a palette), or a plain \
             picture. It uses the image generation in Settings → Image generation and takes 30 s \
             to a few minutes. Pass palette_from with an existing asset to keep a set consistent.",
            json!({
                "type": "object",
                "properties": {
                    "kind": {
                        "type": "string",
                        "enum": ["sprite", "icon", "image"],
                        "description": "What to make."
                    },
                    "prompt": {
                        "type": "string",
                        "description": "The subject, in a short phrase: \"a gold coin\"."
                    },
                    "path": {
                        "type": "string",
                        "description": "Where to write the PNG, relative to the current directory or absolute."
                    },
                    "size": {
                        "type": "number",
                        "description": format!(
                            "Target edge in px (sprite {SPRITE_SIZE}, icon {ICON_SIZE} by default). Use the size the project uses."
                        )
                    },
                    "style": {
                        "type": "string",
                        "description": "One line of style, e.g. \"16-bit pixel art, dark outlines\"."
                    },
                    "seamless": {
                        "type": "boolean",
                        "description": "Image only: make the picture tile edge to edge, for a painted material."
                    },
                    "palette_from": {
                        "type": "string",
                        "description": "An existing image whose colours to draw in, to match a set's palette."
                    },
                    "overwrite": {
                        "type": "boolean",
                        "description": "Replace an existing file. Default false."
                    }
                },
                "required": ["kind", "prompt", "path"]
            }),
        ),
        ToolMeta {
            name: MAKE_ASSET_TOOL.into(),
            family: ASSET_TOOL_FAMILY.into(),
            deferred_on_lean: false,
            covering_skill: None,
            parallel_safe: false,
        },
    )
}
