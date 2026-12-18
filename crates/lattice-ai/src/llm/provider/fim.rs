//! Fill-in-the-middle completions: the text before the cursor goes as
//! `prompt`, the text after it as `suffix`, and the model answers with what
//! goes between.
//!
//! One request shape serves the endpoints that have one: Mistral's
//! `/v1/fim/completions` (Codestral), DeepSeek's `/beta/completions`, and the
//! OpenAI-style `/v1/completions` of Ollama, vLLM and the like. The URL is the
//! provider's `fim_url`, so no endpoint is guessed from a host name. Their
//! streams differ only in where a chunk keeps its text, `choices[0].text` or
//! `choices[0].delta.content`, and the OpenAI decoder reads both.
//!
//! A FIM request carries no messages and no system prompt: the model was
//! trained on the two halves of a file, and anything else in `prompt` is text
//! it would continue.

use serde_json::json;

use super::openai::OpenAiDecoder;
use super::{Provider, StreamDecoder};
use crate::llm::{ApiKey, HttpRequest, LlmRequest, ProviderError};

/// One fill-in-the-middle exchange. Built per request: the two halves of the
/// text are the request.
#[derive(Debug, Clone)]
pub struct FimProvider {
    url: String,
    prefix: String,
    suffix: String,
}

impl FimProvider {
    pub fn new(url: impl Into<String>, prefix: String, suffix: String) -> Self {
        Self {
            url: url.into(),
            prefix,
            suffix,
        }
    }
}

impl Provider for FimProvider {
    /// Takes the model and parameters from `req`; its messages, system
    /// prompt and tools are not sent.
    fn build(&self, req: &LlmRequest, auth: &ApiKey) -> Result<HttpRequest, ProviderError> {
        let mut body = json!({
            "model": req.model,
            "prompt": self.prefix,
            "suffix": self.suffix,
            "stream": true,
        });
        if let Some(n) = req.params.max_tokens {
            body["max_tokens"] = json!(n);
        }
        if let Some(t) = req.params.temperature {
            body["temperature"] = json!(t);
        }
        let body =
            serde_json::to_vec(&body).map_err(|e| ProviderError::InvalidRequest(e.to_string()))?;
        let mut headers = vec![
            ("content-type".to_string(), "application/json".to_string()),
            ("accept".to_string(), "text/event-stream".to_string()),
        ];
        if !auth.is_empty() {
            headers.push((
                "authorization".to_string(),
                format!("Bearer {}", auth.expose()),
            ));
        }
        Ok(HttpRequest {
            method: "POST".into(),
            url: self.url.clone(),
            headers,
            body,
        })
    }

    fn decoder(&self) -> Box<dyn StreamDecoder> {
        Box::new(OpenAiDecoder::default())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::llm::{Message, Params, StopReason, StreamEvent};
    use serde_json::Value;

    fn req() -> LlmRequest {
        LlmRequest {
            model: "codestral-latest".into(),
            system: Some("never sent".into()),
            messages: vec![Message::User("never sent".into())],
            tools: Vec::new(),
            params: Params {
                max_tokens: Some(64),
                temperature: None,
            },
        }
    }

    fn fim() -> FimProvider {
        FimProvider::new(
            "https://api.mistral.ai/v1/fim/completions",
            "fn add(a: i32, b: i32) -> i32 {\n    ".into(),
            "\n}\n".into(),
        )
    }

    #[test]
    fn the_halves_go_as_prompt_and_suffix_and_the_key_in_its_header_only() {
        let http = fim().build(&req(), &ApiKey::new("sk-secret")).unwrap();
        assert_eq!(http.url, "https://api.mistral.ai/v1/fim/completions");
        let body: Value = serde_json::from_slice(&http.body).unwrap();
        assert_eq!(
            body,
            json!({
                "model": "codestral-latest",
                "prompt": "fn add(a: i32, b: i32) -> i32 {\n    ",
                "suffix": "\n}\n",
                "stream": true,
                "max_tokens": 64,
            })
        );
        assert!(!String::from_utf8_lossy(&http.body).contains("sk-secret"));
        assert!(
            http.headers
                .iter()
                .any(|(n, v)| n == "authorization" && v == "Bearer sk-secret")
        );
    }

    #[test]
    fn a_local_server_gets_no_authorization() {
        let http = fim().build(&req(), &ApiKey::new("")).unwrap();
        assert!(http.headers.iter().all(|(n, _)| n != "authorization"));
    }

    fn decode(stream: &str) -> Vec<StreamEvent> {
        let mut decoder = fim().decoder();
        let mut out = decoder.push(stream.as_bytes());
        out.extend(decoder.finish());
        out
    }

    fn text(events: &[StreamEvent]) -> String {
        events
            .iter()
            .filter_map(|e| match e {
                StreamEvent::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .collect()
    }

    /// DeepSeek's `/beta/completions` and Ollama's `/v1/completions`.
    #[test]
    fn a_completions_stream_is_read() {
        let events = decode(concat!(
            "data: {\"choices\":[{\"index\":0,\"text\":\"a + \"}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"text\":\"b\",\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n",
        ));
        assert_eq!(text(&events), "a + b");
        assert_eq!(events.last(), Some(&StreamEvent::Done(StopReason::EndTurn)));
    }

    /// Mistral's `/v1/fim/completions` streams chat-shaped chunks.
    #[test]
    fn a_chat_shaped_stream_is_read() {
        let events = decode(concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"a + b\"}}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"\"},\"finish_reason\":\"length\"}]}\n\n",
            "data: [DONE]\n\n",
        ));
        assert_eq!(text(&events), "a + b");
        assert_eq!(
            events.last(),
            Some(&StreamEvent::Done(StopReason::MaxTokens))
        );
    }
}
