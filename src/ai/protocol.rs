//! OpenAI-compatible single-turn & multi-turn multimodal/text request builders, batch overlay
//! translation payloads, provider-aware fast no-thinking hints, endpoint URL parser,
//! code/LaTeX block extractor, `<think>` streaming filter, and incremental SSE parser.

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64_STANDARD;
use serde_json::{Value, json};

const FAST_DIRECT_SYSTEM_PROMPT: &str =
    "请直接、简洁、快速地输出最终结果，禁止输出任何思考过程、推理步骤、分析草稿或客套话。";

const BATCH_TRANSLATE_SYSTEM_PROMPT: &str = "你是极速精准翻译引擎。将用户给出的编号文本逐条准确、自然地翻译为指定目标语言。严格按 [编号] 译文 格式逐行输出，每条占一行（条内不要换行），保留专有名词和代码标识符，禁止输出原文、思考过程或任何额外解释。";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatTurn {
    /// Initial user turn carrying the captured screenshot.
    UserVision { prompt: String },
    /// Subsequent plain-text user follow-up turn.
    UserText(String),
    /// Prior assistant reply turn.
    Assistant(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedEndpoint {
    pub is_https: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
    pub is_localhost: bool,
}

impl ParsedEndpoint {
    /// Parses a base URL (e.g. `https://api.deepseek.com/v1`, `https://api.openai.com/v1`,
    /// or `http://localhost:11434/v1`) into WinHTTP components targeting `/chat/completions`.
    pub fn parse_chat_completions(base_url: &str) -> Result<Self, String> {
        let trimmed = base_url.trim().trim_end_matches('/');
        let (is_https, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = trimmed.strip_prefix("http://") {
            (false, r)
        } else {
            return Err(format!(
                "AI base_url 必须以 http:// 或 https:// 开头，当前值: {base_url}"
            ));
        };

        let (authority, raw_path) = match rest.find('/') {
            Some(idx) => (&rest[..idx], &rest[idx..]),
            None => (rest, ""),
        };

        if authority.is_empty() {
            return Err(format!("AI base_url 缺少主机名: {base_url}"));
        }

        let default_port = if is_https { 443 } else { 80 };
        let (host, port) = if let Some(bracket_end) = authority.find(']') {
            let h = authority[1..bracket_end].to_string();
            let p = authority[bracket_end + 1..]
                .strip_prefix(':')
                .map(|ps| ps.parse::<u16>().map_err(|_| format!("无效端口: {ps}")))
                .transpose()?
                .unwrap_or(default_port);
            (h, p)
        } else if let Some((h, ps)) = authority.rsplit_once(':') {
            let p = ps.parse::<u16>().map_err(|_| format!("无效端口: {ps}"))?;
            (h.to_string(), p)
        } else {
            (authority.to_string(), default_port)
        };

        if host.is_empty() {
            return Err(format!("AI base_url 主机名为空: {base_url}"));
        }

        let clean_path = raw_path.trim_end_matches('/');
        let path = if clean_path.ends_with("/chat/completions") {
            clean_path.to_string()
        } else if clean_path.is_empty() {
            "/v1/chat/completions".to_string()
        } else {
            format!("{clean_path}/chat/completions")
        };

        let is_localhost =
            host.eq_ignore_ascii_case("localhost") || host == "127.0.0.1" || host == "::1";

        Ok(Self {
            is_https,
            host,
            port,
            path,
            is_localhost,
        })
    }
}

/// Applies provider-aware fast non-thinking parameters so reasoning-capable models respond
/// immediately without spending tens of seconds silently thinking.
/// If a strict OpenAI-compatible proxy rejects an extra field with HTTP 400/422, callers
/// automatically retry with `disable_thinking = false`.
pub fn apply_no_thinking_hint(payload: &mut Value, base_url: &str, model: &str) {
    let url_l = base_url.to_ascii_lowercase();
    let model_l = model.to_ascii_lowercase();

    if url_l.contains("generativelanguage.googleapis.com") || model_l.contains("gemini") {
        payload["reasoning_effort"] = json!("none");
    } else if url_l.contains("dashscope.aliyuncs.com") || model_l.contains("qwen") {
        payload["enable_thinking"] = json!(false);
    } else if url_l.contains("deepseek") || model_l.contains("deepseek") {
        payload["thinking"] = json!({ "type": "disabled" });
    } else if url_l.contains("localhost") || url_l.contains("127.0.0.1") || url_l.contains("::1") {
        payload["think"] = json!(false);
    } else if model_l.starts_with("o1")
        || model_l.starts_with("o3")
        || model_l.starts_with("o4")
        || model_l.starts_with("gpt-5")
    {
        payload["reasoning_effort"] = json!("low");
    } else if !model_l.starts_with("gpt-4") {
        payload["reasoning_effort"] = json!("none");
    }
}

/// Builds a streaming OpenAI-compatible multi-turn multimodal chat completion payload.
pub fn build_multimodal_chat_body(
    base_url: &str,
    model: &str,
    turns: &[ChatTurn],
    png_bytes: &[u8],
    disable_thinking: bool,
) -> Result<String, String> {
    let b64 = BASE64_STANDARD.encode(png_bytes);
    let data_url = format!("data:image/png;base64,{b64}");

    let mut messages = Vec::with_capacity(turns.len() + 1);
    messages.push(json!({
        "role": "system",
        "content": FAST_DIRECT_SYSTEM_PROMPT
    }));
    for turn in turns {
        match turn {
            ChatTurn::UserVision { prompt } => {
                messages.push(json!({
                    "role": "user",
                    "content": [
                        { "type": "text", "text": prompt },
                        { "type": "image_url", "image_url": { "url": data_url } }
                    ]
                }));
            }
            ChatTurn::UserText(text) => {
                messages.push(json!({
                    "role": "user",
                    "content": text
                }));
            }
            ChatTurn::Assistant(text) => {
                messages.push(json!({
                    "role": "assistant",
                    "content": text
                }));
            }
        }
    }

    let mut payload = json!({
        "model": model,
        "stream": true,
        "messages": messages,
    });
    if disable_thinking {
        apply_no_thinking_hint(&mut payload, base_url, model);
    }

    serde_json::to_string(&payload).map_err(|e| format!("序列化 AI 请求体失败: {e}"))
}

/// Builds a streaming multi-turn text-only chat completion payload used as automatic zero-memory
/// OCR fallback when targeting text-only models (such as `deepseek-chat` or `deepseek-reasoner`).
pub fn build_text_fallback_chat_body(
    base_url: &str,
    model: &str,
    turns: &[ChatTurn],
    ocr_text: &str,
    disable_thinking: bool,
) -> Result<String, String> {
    let mut messages = Vec::with_capacity(turns.len() + 1);
    messages.push(json!({
        "role": "system",
        "content": FAST_DIRECT_SYSTEM_PROMPT
    }));
    for turn in turns {
        match turn {
            ChatTurn::UserVision { prompt } => {
                let combined = format!(
                    "{prompt}\n\n以下是从截图通过本地 OCR 提取的文本内容：\n```\n{ocr_text}\n```"
                );
                messages.push(json!({
                    "role": "user",
                    "content": combined
                }));
            }
            ChatTurn::UserText(text) => {
                messages.push(json!({
                    "role": "user",
                    "content": text
                }));
            }
            ChatTurn::Assistant(text) => {
                messages.push(json!({
                    "role": "assistant",
                    "content": text
                }));
            }
        }
    }

    let mut payload = json!({
        "model": model,
        "stream": true,
        "messages": messages,
    });
    if disable_thinking {
        apply_no_thinking_hint(&mut payload, base_url, model);
    }

    serde_json::to_string(&payload).map_err(|e| format!("序列化文本回退请求体失败: {e}"))
}

/// Builds a fast, CoT-free text-only streaming batch translation request for WeChat-style
/// in-place screenshot overlay translation.
pub fn build_batch_translate_body(
    base_url: &str,
    model: &str,
    source_blocks: &[String],
    target_lang: &str,
    disable_thinking: bool,
) -> Result<String, String> {
    let mut user_content = format!(
        "请将以下 {} 条文本翻译为【{target_lang}】，严格按 [编号] 译文 格式逐行输出：\n",
        source_blocks.len()
    );
    for (idx, block) in source_blocks.iter().enumerate() {
        let one_line: String = block
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        user_content.push_str(&format!("[{}] {}\n", idx + 1, one_line));
    }

    let mut payload = json!({
        "model": model,
        "stream": true,
        "messages": [
            { "role": "system", "content": BATCH_TRANSLATE_SYSTEM_PROMPT },
            { "role": "user", "content": user_content }
        ],
    });
    if disable_thinking {
        apply_no_thinking_hint(&mut payload, base_url, model);
    }

    serde_json::to_string(&payload).map_err(|e| format!("序列化批量翻译请求体失败: {e}"))
}

/// Parses a streamed numbered translation line such as `[1] 你好世界`, `1. 你好世界`, `1) 你好世界`,
/// or `1：你好世界` into a 0-based block index and trimmed translated text.
pub fn parse_numbered_translation_line(line: &str) -> Option<(usize, String)> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(rest) = trimmed.strip_prefix('[')
        && let Some(end) = rest.find(']')
    {
        let num_str = rest[..end].trim();
        if let Ok(n) = num_str.parse::<usize>()
            && n >= 1
        {
            let body = rest[end + 1..]
                .trim_start_matches([':', '：', '.', '、', ' ', '\t'])
                .trim();
            if !body.is_empty() {
                return Some((n - 1, body.to_string()));
            }
        }
    }

    let digit_end = trimmed.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digit_end > 0
        && let Ok(n) = trimmed[..digit_end].parse::<usize>()
        && n >= 1
    {
        let after = &trimmed[digit_end..];
        let sep = after
            .strip_prefix('.')
            .or_else(|| after.strip_prefix(')'))
            .or_else(|| after.strip_prefix('）'))
            .or_else(|| after.strip_prefix(':'))
            .or_else(|| after.strip_prefix('：'))
            .or_else(|| after.strip_prefix('、'));
        if let Some(body) = sep {
            let clean = body.trim();
            if !clean.is_empty() {
                return Some((n - 1, clean.to_string()));
            }
        }
    }

    None
}

/// Streaming filter that strips inline `<think>...</think>` blocks emitted inside `delta.content`
/// by local Ollama / OpenAI-compatible reasoning models so CoT never appears in UI output.
#[derive(Default)]
pub struct InlineThinkFilter {
    state: ThinkFilterState,
}

#[derive(Default)]
enum ThinkFilterState {
    #[default]
    CheckStart,
    StartPrefix(String),
    InsideThink(String),
    TrimPostThink,
    Passthrough,
}

impl InlineThinkFilter {
    pub fn reset(&mut self) {
        self.state = ThinkFilterState::CheckStart;
    }

    pub fn filter_chunk(&mut self, chunk: &str) -> String {
        let mut out = String::new();
        for ch in chunk.chars() {
            match &mut self.state {
                ThinkFilterState::CheckStart => {
                    if ch.is_whitespace() {
                        continue;
                    }
                    if ch == '<' {
                        self.state = ThinkFilterState::StartPrefix("<".to_string());
                    } else {
                        out.push(ch);
                        self.state = ThinkFilterState::Passthrough;
                    }
                }
                ThinkFilterState::StartPrefix(buf) => {
                    buf.push(ch);
                    let lower = buf.to_ascii_lowercase();
                    if lower == "<think>" || lower == "<thought>" {
                        self.state = ThinkFilterState::InsideThink(String::new());
                    } else if !"<think>".starts_with(&lower) && !"<thought>".starts_with(&lower) {
                        out.push_str(buf);
                        self.state = ThinkFilterState::Passthrough;
                    }
                }
                ThinkFilterState::InsideThink(buf) => {
                    buf.push(ch);
                    if buf.len() > 36 {
                        let keep_from = buf.len() - 18;
                        let valid_idx = buf
                            .char_indices()
                            .map(|(i, _)| i)
                            .find(|&i| i >= keep_from)
                            .unwrap_or(0);
                        buf.drain(..valid_idx);
                    }
                    let lower = buf.to_ascii_lowercase();
                    if lower.ends_with("</think>") || lower.ends_with("</thought>") {
                        self.state = ThinkFilterState::TrimPostThink;
                    }
                }
                ThinkFilterState::TrimPostThink => {
                    if ch.is_whitespace() {
                        continue;
                    }
                    out.push(ch);
                    self.state = ThinkFilterState::Passthrough;
                }
                ThinkFilterState::Passthrough => {
                    out.push(ch);
                }
            }
        }
        out
    }
}

/// Extracts fenced Markdown code blocks (```` ```...``` ````) or LaTeX display math blocks
/// (`$$...$$` / `\[...\]`) from an AI response for 1-click clean copying without prose chatter.
pub fn extract_code_or_latex_blocks(answer: &str) -> Option<String> {
    // 1. Prefer fenced Markdown code blocks (```lang ... ```)
    let mut fenced_blocks: Vec<String> = Vec::new();
    let mut in_fence = false;
    let mut current = Vec::new();

    for line in answer.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            if in_fence {
                let block = current.join("\n").trim_end().to_string();
                if !block.trim().is_empty() {
                    fenced_blocks.push(block);
                }
                current.clear();
                in_fence = false;
            } else {
                in_fence = true;
                current.clear();
            }
        } else if in_fence {
            current.push(line);
        }
    }
    if in_fence && !current.is_empty() {
        let block = current.join("\n").trim_end().to_string();
        if !block.trim().is_empty() {
            fenced_blocks.push(block);
        }
    }
    if !fenced_blocks.is_empty() {
        return Some(fenced_blocks.join("\n\n"));
    }

    // 2. Fallback to display LaTeX math blocks (`$$...$$` or `\[...\]`)
    let mut math_blocks: Vec<String> = Vec::new();
    let mut rest = answer;
    while let Some(start) = rest.find("$$") {
        let after_open = &rest[start + 2..];
        if let Some(end) = after_open.find("$$") {
            let formula = after_open[..end].trim();
            if !formula.is_empty() {
                math_blocks.push(formula.to_string());
            }
            rest = &after_open[end + 2..];
        } else {
            break;
        }
    }

    let mut rest_br = answer;
    while let Some(start) = rest_br.find("\\[") {
        let after_open = &rest_br[start + 2..];
        if let Some(end) = after_open.find("\\]") {
            let formula = after_open[..end].trim();
            if !formula.is_empty() {
                math_blocks.push(formula.to_string());
            }
            rest_br = &after_open[end + 2..];
        } else {
            break;
        }
    }

    if !math_blocks.is_empty() {
        return Some(math_blocks.join("\n\n"));
    }

    None
}

/// Detects HTTP 400/422 responses indicating the chosen model does not accept `image_url` inputs.
pub fn is_image_unsupported_error(status: u32, raw_body: &str) -> bool {
    if status != 400 && status != 422 {
        return false;
    }
    let lower = raw_body.to_ascii_lowercase();
    lower.contains("image_url")
        || lower.contains("unknown variant")
        || lower.contains("does not support image")
        || lower.contains("multimodal")
        || lower.contains("vision is not supported")
        || lower.contains("expected a string")
}

/// Detects HTTP 400/422 responses indicating the endpoint rejected our optional thinking-suppression
/// parameter (`thinking` / `reasoning_effort` / `enable_thinking` / `think`) so we can retry cleanly.
pub fn is_unsupported_thinking_param_error(status: u32, raw_body: &str) -> bool {
    if (status != 400 && status != 422) || is_image_unsupported_error(status, raw_body) {
        return false;
    }
    let lower = raw_body.to_ascii_lowercase();
    lower.contains("thinking")
        || lower.contains("reasoning_effort")
        || lower.contains("enable_thinking")
        || lower.contains("\"think\"")
        || lower.contains("`think`")
        || lower.contains("unknown field")
        || lower.contains("unrecognized")
        || lower.contains("extra_forbidden")
        || lower.contains("unsupported parameter")
        || lower.contains("not supported")
        || lower.contains("additional properties")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SseEvent {
    Reasoning(String),
    Delta(String),
    Done,
    Error(String),
}

/// Incremental UTF-8 safe SSE parser supporting both standard `delta.content` and
/// DeepSeek `delta.reasoning_content` thinking streams.
#[derive(Default)]
pub struct SseStreamParser {
    byte_buf: Vec<u8>,
    saw_sse: bool,
    raw_fallback: Vec<u8>,
}

impl SseStreamParser {
    pub fn push_bytes(&mut self, chunk: &[u8]) -> Vec<SseEvent> {
        self.byte_buf.extend_from_slice(chunk);
        if !self.saw_sse && self.raw_fallback.len() < 128 * 1024 {
            self.raw_fallback.extend_from_slice(chunk);
        }

        let mut events = Vec::new();
        while let Some(pos) = self.byte_buf.iter().position(|&b| b == b'\n') {
            let mut line_bytes: Vec<u8> = self.byte_buf.drain(..=pos).collect();
            if line_bytes.ends_with(b"\n") {
                line_bytes.pop();
            }
            if line_bytes.ends_with(b"\r") {
                line_bytes.pop();
            }
            let line = String::from_utf8_lossy(&line_bytes);
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with(':') {
                continue;
            }
            if let Some(data) = trimmed.strip_prefix("data:") {
                self.saw_sse = true;
                let payload = data.trim();
                if payload == "[DONE]" {
                    events.push(SseEvent::Done);
                } else {
                    parse_json_chunk_into(payload, &mut events);
                }
            }
        }
        events
    }

    /// Flushes any remaining non-SSE JSON response body.
    pub fn finish(&mut self) -> Vec<SseEvent> {
        let mut events = Vec::new();
        if !self.byte_buf.is_empty() {
            let line = String::from_utf8_lossy(&self.byte_buf);
            let trimmed = line.trim();
            if let Some(data) = trimmed.strip_prefix("data:") {
                self.saw_sse = true;
                let payload = data.trim();
                if payload == "[DONE]" {
                    events.push(SseEvent::Done);
                } else {
                    parse_json_chunk_into(payload, &mut events);
                }
            }
            self.byte_buf.clear();
        }

        if !self.saw_sse && !self.raw_fallback.is_empty() {
            let raw = String::from_utf8_lossy(&self.raw_fallback);
            parse_json_chunk_into(raw.trim(), &mut events);
        }
        events
    }
}

pub fn parse_json_chunk_into(raw: &str, out: &mut Vec<SseEvent>) {
    let Ok(v) = serde_json::from_str::<Value>(raw) else {
        return;
    };

    if let Some(err_msg) = v.get("error").and_then(|e| {
        e.get("message")
            .and_then(Value::as_str)
            .or_else(|| e.as_str())
    }) {
        out.push(SseEvent::Error(err_msg.to_string()));
        return;
    }

    let Some(first_choice) = v.get("choices").and_then(|c| c.get(0)) else {
        return;
    };

    if let Some(delta) = first_choice.get("delta") {
        if let Some(reasoning) = delta.get("reasoning_content").and_then(Value::as_str)
            && !reasoning.is_empty()
        {
            out.push(SseEvent::Reasoning(reasoning.to_string()));
        }
        if let Some(content) = delta.get("content").and_then(Value::as_str)
            && !content.is_empty()
        {
            out.push(SseEvent::Delta(content.to_string()));
        }
        return;
    }

    if let Some(msg) = first_choice.get("message") {
        if let Some(reasoning) = msg.get("reasoning_content").and_then(Value::as_str)
            && !reasoning.is_empty()
        {
            out.push(SseEvent::Reasoning(reasoning.to_string()));
        }
        if let Some(content) = msg.get("content").and_then(Value::as_str)
            && !content.is_empty()
        {
            out.push(SseEvent::Delta(content.to_string()));
        }
    }
}

/// Extracts a human-readable error message from a non-2xx HTTP JSON or plain-text response body.
pub fn extract_http_error(status: u32, body: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(body)
        && let Some(msg) = v
            .get("error")
            .and_then(|e| {
                e.get("message")
                    .and_then(Value::as_str)
                    .or_else(|| e.as_str())
            })
            .or_else(|| v.get("message").and_then(Value::as_str))
    {
        return format!("HTTP {status}: {msg}");
    }
    let snippet: String = body.trim().chars().take(280).collect();
    if snippet.is_empty() {
        format!("HTTP {status}（接口未返回详细错误信息）")
    } else {
        format!("HTTP {status}: {snippet}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cloud_deepseek_and_local_endpoints() {
        let ds = ParsedEndpoint::parse_chat_completions("https://api.deepseek.com").unwrap();
        assert!(ds.is_https);
        assert!(!ds.is_localhost);
        assert_eq!(ds.host, "api.deepseek.com");
        assert_eq!(ds.path, "/v1/chat/completions");

        let gemini = ParsedEndpoint::parse_chat_completions(
            "https://generativelanguage.googleapis.com/v1beta/openai/",
        )
        .unwrap();
        assert_eq!(gemini.path, "/v1beta/openai/chat/completions");

        let ollama = ParsedEndpoint::parse_chat_completions("http://localhost:11434/v1").unwrap();
        assert!(!ollama.is_https);
        assert!(ollama.is_localhost);
        assert_eq!(ollama.port, 11434);

        let full =
            ParsedEndpoint::parse_chat_completions("http://127.0.0.1:1234/v1/chat/completions")
                .unwrap();
        assert_eq!(full.path, "/v1/chat/completions");
        assert!(ParsedEndpoint::parse_chat_completions("ftp://invalid").is_err());
    }

    #[test]
    fn builds_valid_multimodal_multi_turn_and_text_fallback_payloads() {
        let turns = vec![
            ChatTurn::UserVision {
                prompt: "解析公式".to_string(),
            },
            ChatTurn::Assistant("这是欧拉公式".to_string()),
            ChatTurn::UserText("转成 Python".to_string()),
        ];
        let body = build_multimodal_chat_body(
            "https://api.deepseek.com/v1",
            "deepseek-flash",
            &turns,
            b"\x89PNG",
            true,
        )
        .unwrap();
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["model"], "deepseek-flash");
        assert_eq!(v["thinking"]["type"], "disabled");
        assert_eq!(v["messages"].as_array().unwrap().len(), 4);
        assert_eq!(v["messages"][0]["role"], "system");
        assert_eq!(v["messages"][2]["role"], "assistant");
        assert_eq!(v["messages"][3]["content"], "转成 Python");

        let fb = build_text_fallback_chat_body(
            "https://generativelanguage.googleapis.com/v1beta/openai",
            "gemini-2.5-flash",
            &turns,
            "e^{i\\pi}+1=0",
            true,
        )
        .unwrap();
        let fv: Value = serde_json::from_str(&fb).unwrap();
        assert_eq!(fv["reasoning_effort"], "none");
        assert_eq!(fv["messages"].as_array().unwrap().len(), 4);
        assert!(
            fv["messages"][1]["content"]
                .as_str()
                .unwrap()
                .contains("e^{i\\pi}+1=0")
        );

        let batch = build_batch_translate_body(
            "https://api.deepseek.com/v1",
            "deepseek-flash",
            &["Hello World".to_string(), "Save\nChanges".to_string()],
            "中文",
            true,
        )
        .unwrap();
        let bv: Value = serde_json::from_str(&batch).unwrap();
        assert_eq!(bv["thinking"]["type"], "disabled");
        let user_msg = bv["messages"][1]["content"].as_str().unwrap();
        assert!(user_msg.contains("[1] Hello World"));
        assert!(user_msg.contains("[2] Save Changes"));
    }

    #[test]
    fn parses_numbered_translation_lines_and_strips_inline_think() {
        assert_eq!(
            parse_numbered_translation_line("[1] 你好，世界"),
            Some((0, "你好，世界".to_string()))
        );
        assert_eq!(
            parse_numbered_translation_line("2. 保存更改"),
            Some((1, "保存更改".to_string()))
        );
        assert_eq!(
            parse_numbered_translation_line("12）立即生效"),
            Some((11, "立即生效".to_string()))
        );
        assert_eq!(parse_numbered_translation_line("   "), None);

        let mut filter = InlineThinkFilter::default();
        let raw: Vec<char> = "  <think>\nLet me analyze...\n</think>\n\n你好，世界！"
            .chars()
            .collect();
        let mut out = String::new();
        for chunk in raw.chunks(3) {
            let s: String = chunk.iter().collect();
            out.push_str(&filter.filter_chunk(&s));
        }
        assert_eq!(out, "你好，世界！");

        let mut filter2 = InlineThinkFilter::default();
        assert_eq!(filter2.filter_chunk("<b>标题</b>"), "<b>标题</b>");
    }

    #[test]
    fn extracts_fenced_code_and_latex_math_blocks() {
        let md =
            "下面是实现：\n```rust\nfn main() {\n    println!(\"hi\");\n}\n```\n希望对你有帮助！";
        assert_eq!(
            extract_code_or_latex_blocks(md).as_deref(),
            Some("fn main() {\n    println!(\"hi\");\n}")
        );

        let latex = "识别出的公式如下：\n$$\n\\int_0^\\infty e^{-x^2} dx = \\frac{\\sqrt{\\pi}}{2}\n$$\n完毕。";
        assert_eq!(
            extract_code_or_latex_blocks(latex).as_deref(),
            Some("\\int_0^\\infty e^{-x^2} dx = \\frac{\\sqrt{\\pi}}{2}")
        );

        assert_eq!(
            extract_code_or_latex_blocks("这是一段普通纯文本解释。"),
            None
        );
    }

    #[test]
    fn parses_split_utf8_deepseek_reasoning_and_content_sse() {
        let mut parser = SseStreamParser::default();
        let raw = concat!(
            "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"分析中\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\n\n",
            "data: {\"choices\":[{\"delta\":{\"content\":\"世界\"}}]}\n\n",
            "data: [DONE]\n"
        );
        let bytes = raw.as_bytes();
        let mut events = Vec::new();
        for chunk in bytes.chunks(5) {
            events.extend(parser.push_bytes(chunk));
        }
        events.extend(parser.finish());
        assert_eq!(
            events,
            vec![
                SseEvent::Reasoning("分析中".to_string()),
                SseEvent::Delta("你好".to_string()),
                SseEvent::Delta("世界".to_string()),
                SseEvent::Done,
            ]
        );
    }

    #[test]
    fn detects_image_unsupported_errors_for_text_only_models() {
        assert!(is_image_unsupported_error(
            400,
            r#"{"error":{"message":"Failed to deserialize the JSON body: unknown variant `image_url`, expected `text`"}}"#
        ));
        assert!(!is_image_unsupported_error(
            401,
            r#"{"error":{"message":"Invalid API key"}}"#
        ));
        let err = extract_http_error(401, r#"{"error":{"message":"Invalid API key"}}"#);
        assert_eq!(err, "HTTP 401: Invalid API key");
    }
}
