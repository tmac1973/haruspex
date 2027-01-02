//! `generate_3d_model` and `rig_3d_model`: a 3D model from a picture, and a
//! skeleton for a model. This is what the rest of the core has to know of
//! them: their names and schemas. The models run on a llama-toolchest server,
//! so the host runs the tools (`host_tools::media::model_3d` in
//! `haruspex-services`), with a window or without.
//!
//! They write files for a project, so only the Code tab has them, each while
//! a model of its kind is on in Settings → 3D generation. See
//! [`MODEL_3D_TOOL_FAMILY`].

use serde_json::{json, Value};

use crate::tools::registry::{ToolDefinition, ToolMeta, MODEL_3D_TOOL_FAMILY};

pub const GENERATE_3D_MODEL: &str = "generate_3d_model";
pub const RIG_3D_MODEL: &str = "rig_3d_model";

/// The most triangles a model gets when the call names no number: a game
/// character's, where the server's own default is 300,000.
pub const DEFAULT_FACES: u64 = 15_000;
/// The texture's edge when the call names none.
pub const DEFAULT_TEXTURE: u64 = 1024;

fn tool(name: &str, description: &str, parameters: Value) -> (ToolDefinition, ToolMeta) {
    (
        ToolDefinition::function(name, description, parameters),
        ToolMeta {
            name: name.into(),
            family: MODEL_3D_TOOL_FAMILY.into(),
            deferred_on_lean: true,
            parallel_safe: false,
        },
    )
}

/// `generate_3d_model`.
pub fn generate_definition() -> (ToolDefinition, ToolMeta) {
    tool(
        GENERATE_3D_MODEL,
        "Turn one picture of an object into a textured 3D model, a .glb file in the project. \
         There is no text prompt: make or find the picture first. Use a picture of the whole \
         object and nothing else, on a plain background. A character that will be rigged \
         stands in it with the arms stretched out level with the shoulders. Keep weapons and \
         other held items out of a character's picture, and make each as a model of its own. The model comes back \
         about 1 m in its largest direction and centred on the origin: set its real height and \
         put it on the floor with check_3d, when you have it. It takes from a minute to half an \
         hour. When your next step needs the file, call it without background and it waits for \
         you. Pass background: true only when you have other work to do meanwhile.",
        json!({
            "type": "object",
            "properties": {
                "image": { "type": "string", "description": "The picture: a .png, .jpg or .webp path in the project, \"attached\", or a haruspex-img:// URL." },
                "path": { "type": "string", "description": "Where to write the model, ending .glb." },
                "faces": { "type": "integer", "description": format!("The most triangles, 1000 to 500000. Default {DEFAULT_FACES}, a game character; 5000 or less for a small prop.") },
                "resolution": { "type": "integer", "enum": [512, 1024, 1536], "description": "How much detail is worked out. 512 is several times faster, for a first try. Default 1024." },
                "texture_size": { "type": "integer", "enum": [512, 1024, 2048, 4096], "description": format!("The texture's edge in px. Default {DEFAULT_TEXTURE}.") },
                "normal_map": { "type": "boolean", "description": "Add a texture with the small bumps the triangles can't show. Default true." },
                "seed": { "type": "integer", "description": "Omit for a new one; another seed gives another model." },
                "overwrite": { "type": "boolean", "description": "Replace an existing file. Default false." },
                "model": { "type": "string", "description": "The 3D model maker to use, by its name in Settings. Leave out for the first." },
                "background": { "type": "boolean", "description": "Run it in the background: the answer says it started, and a notification comes when the file is there. Default false." }
            },
            "required": ["image", "path"]
        }),
    )
}

/// `rig_3d_model`.
pub fn rig_definition() -> (ToolDefinition, ToolMeta) {
    tool(
        RIG_3D_MODEL,
        "Give a finished 3D model a skeleton and skin weights, so that it can be animated. \
         Writes a new .glb with the same shape and textures; it makes no animation. Clean the \
         model up first: its height, its place on the floor and its names. Weapons and other \
         held items don't rig well, so leave them out and attach them to a hand bone later. It \
         takes under a minute.",
        json!({
            "type": "object",
            "properties": {
                "source": { "type": "string", "description": "The .glb to rig, in the project: no skeleton, no animation and nothing compressed." },
                "path": { "type": "string", "description": "Where to write the rigged model, ending .glb. Not the source, so another seed can be tried." },
                "bone_names": { "type": "string", "enum": ["mixamo", "godot", "none"], "description": "What a human-like skeleton's bones are called. Use godot for a Godot project. Other skeletons get bone_0, bone_1, … Default mixamo." },
                "seed": { "type": "integer", "description": "Omit for a new one; try another when the skeleton is wrong." },
                "overwrite": { "type": "boolean", "description": "Replace an existing file. Default false." },
                "model": { "type": "string", "description": "The rigging model to use, by its name in Settings. Leave out for the first." },
                "background": { "type": "boolean", "description": "Run it in the background. Default false." }
            },
            "required": ["source", "path"]
        }),
    )
}
