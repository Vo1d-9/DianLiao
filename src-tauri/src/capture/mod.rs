pub mod accessibility;
mod native_accessibility;
pub mod ocr;

use anyhow::Context;

use crate::models::{ActiveWindowInfo, CapturedConversation};

pub async fn capture_conversation(
    active_window: &ActiveWindowInfo,
) -> anyhow::Result<CapturedConversation> {
    match accessibility::capture(active_window).await {
        Ok(conversation) => Ok(conversation),
        Err(primary_error) => {
            let ocr_fallback = ocr::capture(active_window).await;
            match ocr_fallback {
                Ok(mut conversation) => {
                    conversation
                        .warnings
                        .push(format!("Accessibility capture failed: {}", primary_error));
                    Ok(conversation)
                }
                Err(ocr_error) => {
                    Err(primary_error).context(format!("OCR fallback also failed: {}", ocr_error))
                }
            }
        }
    }
}
