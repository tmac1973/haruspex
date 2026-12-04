//! Pictures a tool hands the model ([`ToolOutput::model_images`]: a file read
//! as an image, a camera frame, a rendered PDF page, a terminal capture).
//!
//! They reach the model as one `user` message after the round's tool results,
//! since only a user message can carry an image. The label says what made
//! them and that the task goes on: without it a model read the message as the
//! user taking a turn, answered it, and stopped mid-task. Mirrors
//! `src/lib/agent/loop/toolImages.ts`.
//!
//! [`ToolOutput::model_images`]: crate::tools::ToolOutput::model_images

use crate::agent::types::{ChatMessage, ImageUrlPart, MessageContent, MessageContentPart};
use crate::tools::ModelImage;

/// What a tool's result says where a picture it returned goes to the model.
/// The window's hosted tools write the same words (`agent/tools/mcp.ts`).
pub const IMAGE_ATTACHED_NOTE: &str = "[image attached: it follows the tool results]";

/// What that line becomes when the turn's model can't read images.
pub const IMAGE_OMITTED_NOTE: &str = "[image omitted: this model can't read images]";

/// `content` for a model that can't see: a result that promises a picture
/// says it was left out instead. The pictures are dropped for such a model,
/// and a model told one follows describes one it never got (#1555).
pub fn without_attached_notes(content: &str) -> String {
    content.replace(IMAGE_ATTACHED_NOTE, IMAGE_OMITTED_NOTE)
}

/// Opens the message that carries a round's tool pictures.
pub const TOOL_IMAGES_LABEL: &str = "[Images from your tool calls]";

/// Said right after the label, before the list.
const NOT_THE_USER: &str = "These are what your tools returned, not a message from the user. \
     Use them and carry on with the task.";

/// The message carrying `images`, each listed under its label; `None` when
/// there are none.
pub fn tool_images_message(images: &[ModelImage]) -> Option<ChatMessage> {
    if images.is_empty() {
        return None;
    }
    let names: Vec<String> = images
        .iter()
        .enumerate()
        .map(|(i, image)| format!("{}. {}", i + 1, image.label))
        .collect();
    let mut parts = vec![MessageContentPart::Text {
        text: format!(
            "{TOOL_IMAGES_LABEL} {NOT_THE_USER} In order:\n{}",
            names.join("\n")
        ),
    }];
    parts.extend(images.iter().map(|image| MessageContentPart::ImageUrl {
        image_url: ImageUrlPart {
            url: image.data_url.clone(),
        },
    }));
    Some(ChatMessage::user(MessageContent::Parts(parts)))
}

/// Whether `message` carries tool pictures, not something the user wrote. A
/// scan for the user's latest request skips these.
pub fn is_tool_images_message(message: &ChatMessage) -> bool {
    message.role == "user"
        && matches!(
            &message.content,
            MessageContent::Parts(parts)
                if matches!(
                    parts.first(),
                    Some(MessageContentPart::Text { text }) if text.starts_with(TOOL_IMAGES_LABEL)
                )
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(label: &str) -> ModelImage {
        ModelImage {
            label: label.into(),
            data_url: format!("data:image/png;base64,{label}"),
        }
    }

    #[test]
    fn a_blind_model_is_told_the_picture_was_left_out() {
        let content = format!("### Result\n{IMAGE_ATTACHED_NOTE}\nSaved as shot.png");
        let out = without_attached_notes(&content);
        assert!(!out.contains(IMAGE_ATTACHED_NOTE));
        assert_eq!(
            out,
            format!("### Result\n{IMAGE_OMITTED_NOTE}\nSaved as shot.png")
        );
    }

    #[test]
    fn no_images_makes_no_message() {
        assert!(tool_images_message(&[]).is_none());
    }

    #[test]
    fn lists_each_picture_in_order_then_carries_them() {
        let msg = tool_images_message(&[image("a.png"), image("camera Porch")]).unwrap();
        assert_eq!(msg.role, "user");
        let MessageContent::Parts(parts) = &msg.content else {
            panic!("tool pictures are a multimodal message");
        };
        let MessageContentPart::Text { text } = &parts[0] else {
            panic!("the label comes first");
        };
        assert!(text.starts_with(TOOL_IMAGES_LABEL));
        assert!(text.contains("not a message from the user"));
        assert!(text.ends_with("In order:\n1. a.png\n2. camera Porch"));
        assert_eq!(msg.content.image_count(), 2);
        assert!(is_tool_images_message(&msg));
    }

    #[test]
    fn what_the_user_wrote_is_not_a_tool_images_message() {
        assert!(!is_tool_images_message(&ChatMessage::user("hello")));
        let attached = ChatMessage::user(MessageContent::Parts(vec![
            MessageContentPart::Text {
                text: "look at this".into(),
            },
            MessageContentPart::ImageUrl {
                image_url: ImageUrlPart {
                    url: "data:image/png;base64,x".into(),
                },
            },
        ]));
        assert!(!is_tool_images_message(&attached));
    }
}
