use anyhow::{anyhow, Context};
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::models::ReplyCandidate;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LlmProvider {
    None,
    OpenAiCompatible,
    Anthropic,
}

#[derive(Clone)]
pub struct LlmClient {
    provider: LlmProvider,
    api_key: Option<String>,
    api_base: String,
    model: String,
    client: reqwest::Client,
}

#[derive(Debug, Serialize)]
struct OpenAiChatRequest {
    model: String,
    messages: Vec<OpenAiChatMessage>,
    temperature: f32,
    response_format: OpenAiResponseFormat,
}

#[derive(Debug, Serialize)]
struct OpenAiChatMessage {
    role: String,
    content: String,
}

#[derive(Debug, Serialize)]
struct OpenAiResponseFormat {
    #[serde(rename = "type")]
    kind: String,
}

#[derive(Debug, Deserialize)]
struct OpenAiChatResponse {
    choices: Vec<OpenAiChoice>,
}

#[derive(Debug, Deserialize)]
struct OpenAiChoice {
    message: OpenAiResponseMessage,
}

#[derive(Debug, Deserialize)]
struct OpenAiResponseMessage {
    content: String,
}

#[derive(Debug, Serialize)]
struct AnthropicRequest {
    model: String,
    max_tokens: u32,
    temperature: f32,
    system: String,
    messages: Vec<AnthropicMessage>,
}

#[derive(Debug, Serialize)]
struct AnthropicMessage {
    role: String,
    content: String,
}

#[derive(Debug, Deserialize)]
struct ReplyEnvelope {
    replies: Vec<ReplyBody>,
}

#[derive(Debug, Deserialize)]
struct ReplyBody {
    text: String,
    style_tags: Vec<String>,
    rationale: String,
    confidence: f32,
    risk_note: Option<String>,
}

#[derive(Debug, Default)]
struct PromptContext {
    goal: String,
    user_role: String,
    other_role: String,
    tone: String,
    latest_message: String,
}

impl LlmClient {
    pub fn from_env() -> Self {
        if let Ok(api_key) = std::env::var("LLM_API_KEY") {
            return Self {
                provider: LlmProvider::OpenAiCompatible,
                api_key: Some(api_key),
                api_base: std::env::var("LLM_API_BASE")
                    .unwrap_or_else(|_| "https://api.openai.com/v1/chat/completions".into()),
                model: std::env::var("LLM_MODEL").unwrap_or_else(|_| "gpt-4o-mini".into()),
                client: reqwest::Client::new(),
            };
        }

        if let Ok(api_key) = std::env::var("ANTHROPIC_API_KEY") {
            let base = std::env::var("ANTHROPIC_BASE_URL")
                .unwrap_or_else(|_| "https://api.anthropic.com".into());
            return Self {
                provider: LlmProvider::Anthropic,
                api_key: Some(api_key),
                api_base: normalize_anthropic_messages_url(&base),
                model: std::env::var("ANTHROPIC_MODEL")
                    .or_else(|_| std::env::var("ANTHROPIC_DEFAULT_SONNET_MODEL"))
                    .unwrap_or_else(|_| "claude-3-5-sonnet-latest".into()),
                client: reqwest::Client::new(),
            };
        }

        Self {
            provider: LlmProvider::None,
            api_key: None,
            api_base: String::new(),
            model: String::new(),
            client: reqwest::Client::new(),
        }
    }

    pub async fn generate_replies(&self, prompt: String) -> anyhow::Result<Vec<ReplyCandidate>> {
        let content = match self.provider {
            LlmProvider::None => return Ok(mock_replies(&prompt)),
            LlmProvider::OpenAiCompatible => {
                self.call_openai_compatible(system_prompt(), prompt, 0.8)
                    .await?
            }
            LlmProvider::Anthropic => self.call_anthropic(system_prompt(), prompt, 0.8).await?,
        };

        let envelope = parse_reply_envelope(&content)?;
        Ok(envelope
            .replies
            .into_iter()
            .map(reply_body_to_candidate)
            .collect())
    }

    pub async fn rewrite_reply(
        &self,
        selected_text: &str,
        instruction: &str,
    ) -> anyhow::Result<ReplyCandidate> {
        if self.provider == LlmProvider::None {
            return Ok(ReplyCandidate {
                id: Uuid::new_v4().to_string(),
                text: format!("{}。{}", selected_text.trim_end_matches('。'), instruction),
                style_tags: vec!["local-fallback".into(), "rewrite".into()],
                rationale: "No model API key is configured, so this is a local fallback rewrite."
                    .into(),
                confidence: 0.35,
                risk_note: Some(
                    "Configure LLM_API_KEY or ANTHROPIC_API_KEY for real rewriting.".into(),
                ),
            });
        }

        let system =
            "You rewrite chat replies to be natural, context-aware, and concise. Output JSON only.";
        let prompt = format!(
            "Rewrite this reply while preserving intent and relationship boundaries.\n\nOriginal reply:\n{}\n\nInstruction:\n{}\n\nReturn JSON with fields: text, style_tags, rationale, confidence, risk_note.",
            selected_text, instruction
        );

        let content = match self.provider {
            LlmProvider::None => unreachable!(),
            LlmProvider::OpenAiCompatible => {
                self.call_openai_compatible(system.into(), prompt, 0.75)
                    .await?
            }
            LlmProvider::Anthropic => self.call_anthropic(system.into(), prompt, 0.75).await?,
        };

        let body: ReplyBody =
            parse_json_object(&content).context("failed to parse rewritten JSON")?;
        Ok(reply_body_to_candidate(body))
    }

    async fn call_openai_compatible(
        &self,
        system: String,
        prompt: String,
        temperature: f32,
    ) -> anyhow::Result<String> {
        let request = OpenAiChatRequest {
            model: self.model.clone(),
            messages: vec![
                OpenAiChatMessage {
                    role: "system".into(),
                    content: system,
                },
                OpenAiChatMessage {
                    role: "user".into(),
                    content: prompt,
                },
            ],
            temperature,
            response_format: OpenAiResponseFormat {
                kind: "json_object".into(),
            },
        };

        let response = self
            .client
            .post(&self.api_base)
            .header(CONTENT_TYPE, "application/json")
            .header(AUTHORIZATION, format!("Bearer {}", self.api_key_value()?))
            .json(&request)
            .send()
            .await
            .context("failed to call OpenAI-compatible LLM API")?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow!(
                "OpenAI-compatible LLM API returned {}: {}",
                status,
                body
            ));
        }

        let payload: OpenAiChatResponse = response
            .json()
            .await
            .context("failed to parse OpenAI-compatible LLM response")?;
        payload
            .choices
            .first()
            .map(|choice| choice.message.content.clone())
            .ok_or_else(|| anyhow!("OpenAI-compatible LLM response missing choices"))
    }

    async fn call_anthropic(
        &self,
        system: String,
        prompt: String,
        temperature: f32,
    ) -> anyhow::Result<String> {
        let request = AnthropicRequest {
            model: self.model.clone(),
            max_tokens: 1200,
            temperature,
            system,
            messages: vec![AnthropicMessage {
                role: "user".into(),
                content: prompt,
            }],
        };

        let response = self
            .client
            .post(&self.api_base)
            .header(CONTENT_TYPE, "application/json")
            .header("x-api-key", self.api_key_value()?)
            .header("anthropic-version", "2023-06-01")
            .json(&request)
            .send()
            .await
            .context("failed to call Anthropic Messages API")?;

        if !response.status().is_success() {
            let status = response.status();
            let body = response.text().await.unwrap_or_default();
            return Err(anyhow!(
                "Anthropic Messages API returned {}: {}",
                status,
                body
            ));
        }

        let body = response
            .text()
            .await
            .context("failed to read Anthropic Messages response body")?;
        let payload: Value =
            serde_json::from_str(&body).context("failed to parse Anthropic Messages response")?;

        extract_model_text(&payload).ok_or_else(|| {
            anyhow!(
                "Anthropic Messages response missing text content; body: {}",
                summarize_model_body(&body)
            )
        })
    }

    fn api_key_value(&self) -> anyhow::Result<&str> {
        self.api_key
            .as_deref()
            .ok_or_else(|| anyhow!("model API key is not configured"))
    }
}

fn extract_model_text(payload: &Value) -> Option<String> {
    extract_anthropic_content_text(payload)
        .or_else(|| extract_openai_choice_text(payload))
        .or_else(|| extract_string_field(payload, "completion"))
        .or_else(|| extract_string_field(payload, "text"))
        .map(|text| text.trim().to_string())
        .filter(|text| !text.is_empty())
}

fn extract_anthropic_content_text(payload: &Value) -> Option<String> {
    let content = payload.get("content")?;
    if let Some(text) = content.as_str() {
        return Some(text.to_string());
    }

    let parts = content
        .as_array()?
        .iter()
        .filter_map(|block| {
            block
                .get("text")
                .and_then(Value::as_str)
                .or_else(|| block.get("content").and_then(Value::as_str))
        })
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>();

    if parts.is_empty() {
        None
    } else {
        Some(parts.join("\n"))
    }
}

fn extract_openai_choice_text(payload: &Value) -> Option<String> {
    let choice = payload.get("choices")?.as_array()?.first()?;
    choice
        .get("message")
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .or_else(|| choice.get("text").and_then(Value::as_str))
        .map(str::to_string)
}

fn extract_string_field(payload: &Value, key: &str) -> Option<String> {
    payload.get(key).and_then(Value::as_str).map(str::to_string)
}

fn summarize_model_body(body: &str) -> String {
    let normalized = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if normalized.chars().count() <= 800 {
        normalized
    } else {
        normalized.chars().take(800).collect::<String>() + "..."
    }
}

fn normalize_anthropic_messages_url(base: &str) -> String {
    let trimmed = base.trim_end_matches('/');
    if trimmed.ends_with("/v1/messages") {
        trimmed.to_string()
    } else if trimmed.ends_with("/v1") {
        format!("{}/messages", trimmed)
    } else {
        format!("{}/v1/messages", trimmed)
    }
}

fn system_prompt() -> String {
    "You are a goal-oriented chat reply assistant. Use the user's goal, identity, relationship, tone, constraints, and captured chat history. Generate natural replies that advance the goal without inventing facts. Output JSON only: {\"replies\":[{\"text\":\"...\",\"style_tags\":[\"...\"],\"rationale\":\"...\",\"confidence\":0.0,\"risk_note\":\"...\"}]}.".into()
}

fn parse_reply_envelope(content: &str) -> anyhow::Result<ReplyEnvelope> {
    parse_json_object(content).context("failed to parse model JSON payload")
}

fn parse_json_object<T>(content: &str) -> anyhow::Result<T>
where
    T: for<'de> Deserialize<'de>,
{
    let cleaned = strip_json_fence(content);
    serde_json::from_str(cleaned).or_else(|_| {
        let start = cleaned
            .find('{')
            .ok_or_else(|| anyhow!("model response did not contain JSON object"))?;
        let end = cleaned
            .rfind('}')
            .ok_or_else(|| anyhow!("model response did not contain complete JSON object"))?;
        serde_json::from_str(&cleaned[start..=end])
            .context("failed to parse JSON object in model response")
    })
}

fn strip_json_fence(content: &str) -> &str {
    let trimmed = content.trim();
    if !trimmed.starts_with("```") {
        return trimmed;
    }

    let without_start = trimmed
        .strip_prefix("```json")
        .or_else(|| trimmed.strip_prefix("```"))
        .unwrap_or(trimmed)
        .trim_start();

    without_start
        .strip_suffix("```")
        .unwrap_or(without_start)
        .trim()
}

fn reply_body_to_candidate(reply: ReplyBody) -> ReplyCandidate {
    ReplyCandidate {
        id: Uuid::new_v4().to_string(),
        text: reply.text,
        style_tags: reply.style_tags,
        rationale: reply.rationale,
        confidence: reply.confidence.clamp(0.0, 1.0),
        risk_note: reply.risk_note,
    }
}

fn mock_replies(prompt: &str) -> Vec<ReplyCandidate> {
    let context = parse_prompt_context(prompt);
    let goal = fallback_text(&context.goal, "这个目标");
    let user_role = fallback_text(&context.user_role, "我");
    let other_role = fallback_text(&context.other_role, "对方");
    let tone = fallback_text(&context.tone, "自然、礼貌");
    let latest = fallback_text(&context.latest_message, "刚才的信息");

    vec![
        ReplyCandidate {
            id: Uuid::new_v4().to_string(),
            text: format!(
                "我理解你刚才说的“{}”。从{}的角度，我还是想围绕“{}”再沟通一下：如果可以的话，我们能不能先找一个双方都能接受的处理方式？",
                latest, user_role, goal
            ),
            style_tags: vec![tone.to_string(), "contextual".into(), "local-fallback".into()],
            rationale: format!("Uses the captured latest message and the configured goal instead of a fixed scenario. Other role: {}.", other_role),
            confidence: 0.42,
            risk_note: Some("Local fallback only. Configure LLM_API_KEY or ANTHROPIC_API_KEY for real model generation.".into()),
        },
        ReplyCandidate {
            id: Uuid::new_v4().to_string(),
            text: format!(
                "关于“{}”，我不想让这件事变成单方面为难你。我的想法是先把实际情况说清楚，再看有没有一个折中的办法，你觉得这样可以吗？",
                goal
            ),
            style_tags: vec!["balanced".into(), "negotiation".into(), "local-fallback".into()],
            rationale: "Keeps the reply goal-driven while avoiding invented details.".into(),
            confidence: 0.39,
            risk_note: Some("Local fallback only. Configure LLM_API_KEY or ANTHROPIC_API_KEY for real model generation.".into()),
        },
        ReplyCandidate {
            id: Uuid::new_v4().to_string(),
            text: format!(
                "我明白你的意思。那我换个更稳妥的说法：我希望在不影响你这边安排的前提下，尽量把“{}”推进下去；如果你有顾虑，我也可以配合调整。",
                goal
            ),
            style_tags: vec!["soft".into(), "practical".into(), "local-fallback".into()],
            rationale: "Provides a low-risk continuation when OCR context is noisy or incomplete.".into(),
            confidence: 0.37,
            risk_note: Some("Local fallback only. Configure LLM_API_KEY or ANTHROPIC_API_KEY for real model generation.".into()),
        },
    ]
}

fn parse_prompt_context(prompt: &str) -> PromptContext {
    PromptContext {
        goal: extract_line_value(prompt, "goal:"),
        user_role: extract_line_value(prompt, "user_role:"),
        other_role: extract_line_value(prompt, "other_role:"),
        tone: extract_line_value(prompt, "tone:"),
        latest_message: extract_section_first_line(prompt, "LATEST_MESSAGE_FROM_OTHER"),
    }
}

fn extract_line_value(prompt: &str, key: &str) -> String {
    prompt
        .lines()
        .find_map(|line| line.trim().strip_prefix(key))
        .map(str::trim)
        .unwrap_or_default()
        .to_string()
}

fn extract_section_first_line(prompt: &str, section: &str) -> String {
    let mut in_section = false;
    for line in prompt.lines() {
        let trimmed = line.trim();
        if trimmed == section {
            in_section = true;
            continue;
        }
        if in_section {
            if trimmed.is_empty() {
                continue;
            }
            if trimmed.chars().all(|c| c.is_ascii_uppercase() || c == '_') {
                break;
            }
            return trimmed.to_string();
        }
    }
    String::new()
}

fn fallback_text<'a>(value: &'a str, fallback: &'a str) -> &'a str {
    if value.trim().is_empty() || value == "not specified" {
        fallback
    } else {
        value
    }
}
