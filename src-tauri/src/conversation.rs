use std::collections::HashSet;

use crate::models::{CapturedConversation, CapturedMessage, GoalCard, SessionMemory};

pub fn merge_with_session_memory(
    captured_conversation: &CapturedConversation,
    session_memory: Option<&SessionMemory>,
) -> CapturedConversation {
    let mut merged_messages = Vec::new();
    let mut seen = HashSet::new();

    if let Some(memory) = session_memory {
        for message in &memory.recent_messages {
            let key = format!("{}::{}", message.speaker, message.text);
            if seen.insert(key) {
                merged_messages.push(message.clone());
            }
        }
    }

    for message in &captured_conversation.messages {
        let key = format!("{}::{}", message.speaker, message.text);
        if seen.insert(key) {
            merged_messages.push(message.clone());
        }
    }

    merged_messages.sort_by_key(|message| message.order);
    reindex_messages(&mut merged_messages);

    let latest_message_from_other = merged_messages
        .iter()
        .rev()
        .find(|message| message.speaker == "other" || message.speaker == "unknown")
        .map(|message| message.text.clone());

    CapturedConversation {
        messages: merged_messages,
        latest_message_from_other,
        ..captured_conversation.clone()
    }
}

pub fn build_user_prompt(goal_card: &GoalCard, conversation: &CapturedConversation) -> String {
    let messages = conversation
        .messages
        .iter()
        .map(|message| {
            let speaker = match message.speaker.as_str() {
                "self" => "me",
                "other" => "other",
                _ => "unknown",
            };
            format!(
                "{} [confidence {:.2}]: {}",
                speaker, message.source_confidence, message.text
            )
        })
        .collect::<Vec<_>>()
        .join("\n");

    format!(
        "GOAL_CARD\n\
        goal: {}\n\
        user_role: {}\n\
        other_role: {}\n\
        relationship: {}\n\
        tone: {}\n\
        constraints: {}\n\
        success_strategy: {}\n\n\
        CAPTURED_CONVERSATION\n{}\n\n\
        LATEST_MESSAGE_FROM_OTHER\n{}\n\n\
        TASK\n\
        Generate exactly 3 reply candidates. Use the goal card, identity, relationship, tone, constraints, and captured conversation. \
        Do not use a fixed scenario. Do not invent facts. If OCR text is noisy, ignore garbled lines, emoji/image artifacts, and low-confidence lines. \
        Treat unknown speaker lines as context only, not as confirmed messages from the other person. \
        Reply in Chinese unless the conversation is clearly in another language. Output JSON only.",
        goal_card.goal,
        goal_card.user_role,
        goal_card.other_role,
        blank_fallback(&goal_card.relationship),
        blank_fallback(&goal_card.tone),
        blank_fallback(&goal_card.constraints),
        blank_fallback(&goal_card.success_strategy),
        messages,
        conversation
            .latest_message_from_other
            .clone()
            .unwrap_or_else(|| "No clear latest message was captured.".into())
    )
}

fn reindex_messages(messages: &mut [CapturedMessage]) {
    for (index, message) in messages.iter_mut().enumerate() {
        message.order = index + 1;
    }
}

fn blank_fallback(value: &str) -> &str {
    if value.trim().is_empty() {
        "not specified"
    } else {
        value
    }
}
