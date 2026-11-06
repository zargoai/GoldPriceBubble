use futures_util::future::{AbortHandle, Abortable};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{path::PathBuf, sync::Mutex, time::Duration};
use tauri::{AppHandle, State};

pub mod harness;
pub(crate) mod structured;

const RESEARCH_TIMEOUT_SECONDS: u64 = 300;
const ANALYSIS_TIMEOUT_SECONDS: u64 = 90;

#[derive(Default)]
pub struct AiState {
    requests: Mutex<Requests>,
    settings_lock: Mutex<()>,
    pub(crate) harness_cache: Mutex<Option<harness::CacheEntry>>,
    pub(crate) harness_progress: Mutex<Option<Value>>,
    #[cfg(not(windows))]
    session_key: Mutex<Option<(String, String)>>,
}

#[derive(Default)]
struct Requests {
    active: Option<(String, AbortHandle)>,
    cancelled: std::collections::VecDeque<String>,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    base_url: String,
    model: String,
    #[serde(default)]
    protocol: Protocol,
}

#[derive(Clone, Copy, Default, Deserialize, Serialize, PartialEq, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Protocol {
    #[default]
    ChatCompletions,
    Responses,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsView {
    base_url: String,
    model: String,
    protocol: Protocol,
    has_key: bool,
    persistent_key: bool,
}

fn settings_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(super::app_data_dir(app)?.join("ai-settings.json"))
}

fn read_settings(app: &AppHandle) -> Result<Settings, String> {
    let path = settings_path(app)?;
    if !path.exists() {
        return Ok(Settings::default());
    }
    serde_json::from_slice(&std::fs::read(path).map_err(|_| "无法读取 AI 设置")?)
        .map_err(|_| "AI 设置格式无效，请重新配置".to_string())
}

fn normalize_url(raw: &str) -> Result<String, String> {
    let mut url = reqwest::Url::parse(raw.trim()).map_err(|_| "请输入完整的 API 地址")?;
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if url.scheme() != "https" && !(url.scheme() == "http" && local) {
        return Err("API 地址须使用 HTTPS；本机服务可使用 HTTP".into());
    }
    if url.host_str().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("API 地址不能包含密钥、账号、查询参数或片段".into());
    }
    let path = url.path().trim_end_matches('/').to_string();
    url.set_path(&path);
    Ok(url.as_str().trim_end_matches('/').to_string())
}

fn credential_scope(endpoint: &str) -> &str {
    endpoint
        .trim_end_matches("/chat/completions")
        .trim_end_matches("/responses")
}

fn completion_url(settings: &Settings) -> String {
    let suffix = match settings.protocol {
        Protocol::ChatCompletions => "/chat/completions",
        Protocol::Responses => "/responses",
    };
    if settings.base_url.ends_with(suffix) {
        settings.base_url.clone()
    } else {
        format!("{}{}", settings.base_url, suffix)
    }
}

fn models_url(base_url: &str) -> Result<String, String> {
    let normalized = normalize_url(base_url)?;
    Ok(format!("{}/models", credential_scope(&normalized)))
}

fn parse_models(bytes: &[u8]) -> Result<Vec<String>, String> {
    let body: Value = serde_json::from_slice(bytes)
        .map_err(|_| "服务未返回有效的模型列表，可手动输入模型名称")?;
    let data = body["data"]
        .as_array()
        .ok_or("该服务未返回兼容格式的模型列表，可手动输入模型名称")?;
    if data.len() > 5000 {
        return Err("模型列表过大，请手动输入模型名称".into());
    }
    let mut models: Vec<String> = data
        .iter()
        .filter_map(|entry| {
            let id = entry["id"].as_str()?.trim();
            (!id.is_empty() && id.len() <= 160 && !id.chars().any(char::is_control))
                .then(|| id.to_string())
        })
        .collect();
    models.sort();
    models.dedup();
    if models.is_empty() {
        return Err("该服务暂未返回可选模型，可手动输入模型名称".into());
    }
    Ok(models)
}

#[tauri::command]
pub async fn ai_list_models(
    app: AppHandle,
    state: State<'_, AiState>,
    base_url: String,
    api_key: Option<String>,
) -> Result<Vec<String>, String> {
    let base = normalize_url(&base_url)?;
    let url = models_url(&base)?;
    // Use the edited credential without saving it; never fall back to another service's key.
    let key = if let Some(key) = api_key.filter(|key| !key.trim().is_empty()) {
        let key = key.trim().to_string();
        if key.len() > 2500 || key.chars().any(char::is_control) {
            return Err("API 密钥格式无效".into());
        }
        Some(key)
    } else {
        let _lock = state.settings_lock.lock().map_err(|_| "设置暂不可用")?;
        load_key(&app, &state, &base)?
    };
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "无法创建模型列表连接")?;
    let mut request = client
        .get(url)
        .header(reqwest::header::ACCEPT, "application/json");
    if let Some(key) = &key {
        request = request.bearer_auth(key);
    }
    let mut response = request.send().await.map_err(|error| {
        if error.is_timeout() {
            "获取模型列表超时，可重试或手动输入模型名称"
        } else {
            "无法连接模型列表服务，请检查请求地址与网络"
        }
    })?;
    let status = response.status().as_u16();
    if matches!(status, 404 | 405 | 501) {
        return Err("该服务不提供兼容的模型列表，请手动输入模型名称".into());
    }
    let success = response.status().is_success();
    let limit = if success { 1024 * 1024 } else { 65536 };
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| "模型列表读取失败，请重试")?
    {
        if bytes.len() + chunk.len() > limit {
            return Err("模型列表响应过大，请手动输入模型名称".into());
        }
        bytes.extend_from_slice(&chunk);
    }
    if !success {
        return Err(provider_error(status, &bytes, key.as_deref().unwrap_or("")));
    }
    let models = parse_models(&bytes)?;
    let _ = super::append_client_log_entry(
        &app,
        "info",
        "ai",
        "models_loaded",
        "model catalog loaded",
        Some(json!({"count": models.len()})),
    );
    Ok(models)
}

#[cfg(windows)]
fn credential_target(app: &AppHandle, endpoint: &str) -> Result<Vec<u16>, String> {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    super::app_data_dir(app)?.hash(&mut hash);
    credential_scope(endpoint).hash(&mut hash);
    Ok(format!("GoldPrice/AI/{:016x}\0", hash.finish())
        .encode_utf16()
        .collect())
}

#[cfg(windows)]
fn load_key(app: &AppHandle, _state: &AiState, endpoint: &str) -> Result<Option<String>, String> {
    use windows::{core::PCWSTR, Win32::Security::Credentials::*};
    let target = credential_target(app, endpoint)?;
    let mut credential = std::ptr::null_mut();
    unsafe {
        if let Err(error) = CredReadW(
            PCWSTR(target.as_ptr()),
            CRED_TYPE_GENERIC,
            0,
            &mut credential,
        ) {
            if error.code().0 as u32 == 0x80070490 {
                return Ok(None);
            }
            return Err("无法访问系统凭据，请重新保存 API 密钥".into());
        }
        let result = if (*credential).CredentialBlobSize == 0 {
            None
        } else {
            String::from_utf8(
                std::slice::from_raw_parts(
                    (*credential).CredentialBlob,
                    (*credential).CredentialBlobSize as usize,
                )
                .to_vec(),
            )
            .ok()
        };
        CredFree(credential.cast());
        Ok(result)
    }
}

#[cfg(windows)]
fn save_key(
    app: &AppHandle,
    _state: &AiState,
    endpoint: &str,
    key: Option<&str>,
) -> Result<(), String> {
    use windows::{
        core::{PCWSTR, PWSTR},
        Win32::Security::Credentials::*,
    };
    let mut target = credential_target(app, endpoint)?;
    unsafe {
        if let Some(key) = key {
            let credential = CREDENTIALW {
                Type: CRED_TYPE_GENERIC,
                TargetName: PWSTR(target.as_mut_ptr()),
                CredentialBlobSize: key.len() as u32,
                CredentialBlob: key.as_ptr() as *mut u8,
                Persist: CRED_PERSIST_LOCAL_MACHINE,
                ..Default::default()
            };
            CredWriteW(&credential, 0).map_err(|_| "系统凭据保存失败，请重试".to_string())
        } else {
            match CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, 0) {
                Ok(()) => Ok(()),
                Err(error) if error.code().0 as u32 == 0x80070490 => Ok(()),
                Err(_) => Err("系统凭据删除失败".into()),
            }
        }
    }
}

#[cfg(not(windows))]
fn load_key(_app: &AppHandle, state: &AiState, endpoint: &str) -> Result<Option<String>, String> {
    Ok(state
        .session_key
        .lock()
        .map_err(|_| "密钥暂不可用")?
        .as_ref()
        .filter(|(base, _)| base == credential_scope(endpoint))
        .map(|(_, key)| key.clone()))
}

#[cfg(not(windows))]
fn save_key(
    _app: &AppHandle,
    state: &AiState,
    endpoint: &str,
    key: Option<&str>,
) -> Result<(), String> {
    *state.session_key.lock().map_err(|_| "密钥暂不可用")? =
        key.map(|key| (credential_scope(endpoint).into(), key.into()));
    Ok(())
}

fn settings_view(
    app: &AppHandle,
    state: &AiState,
    settings: Settings,
) -> Result<SettingsView, String> {
    let has_key =
        !settings.base_url.is_empty() && load_key(app, state, &settings.base_url)?.is_some();
    Ok(SettingsView {
        base_url: settings.base_url,
        model: settings.model,
        protocol: settings.protocol,
        has_key,
        persistent_key: cfg!(windows),
    })
}

#[tauri::command]
pub fn ai_get_settings(app: AppHandle, state: State<AiState>) -> Result<SettingsView, String> {
    let _lock = state.settings_lock.lock().map_err(|_| "设置暂不可用")?;
    settings_view(&app, &state, read_settings(&app)?)
}

#[tauri::command]
pub fn ai_save_settings(
    app: AppHandle,
    state: State<AiState>,
    base_url: String,
    model: String,
    api_key: Option<String>,
    protocol: Option<Protocol>,
) -> Result<SettingsView, String> {
    let _lock = state.settings_lock.lock().map_err(|_| "设置暂不可用")?;
    harness::invalidate(&state);
    let settings = Settings {
        base_url: normalize_url(&base_url)?,
        model: model.trim().to_string(),
        protocol: protocol.unwrap_or_default(),
    };
    if (settings.base_url.ends_with("/responses") && settings.protocol != Protocol::Responses)
        || (settings.base_url.ends_with("/chat/completions")
            && settings.protocol != Protocol::ChatCompletions)
    {
        return Err("完整接口地址与所选协议不一致，请调整接口协议".into());
    }
    if settings.model.is_empty() || settings.model.len() > 160 {
        return Err("请输入有效的模型名称".into());
    }
    if let Some(key) = api_key.as_deref().filter(|key| !key.trim().is_empty()) {
        let key = key.trim();
        if key.len() > 2500 || key.chars().any(char::is_control) {
            return Err("API 密钥格式无效".into());
        }
        save_key(&app, &state, &settings.base_url, Some(key))?;
    }
    let path = settings_path(&app)?;
    let mut file = tempfile::NamedTempFile::new_in(path.parent().ok_or("设置目录无效")?)
        .map_err(|_| "无法保存 AI 设置")?;
    use std::io::Write;
    file.write_all(&serde_json::to_vec(&settings).map_err(|_| "设置无效")?)
        .map_err(|_| "设置保存失败")?;
    file.as_file().sync_all().map_err(|_| "设置保存失败")?;
    file.persist(path).map_err(|_| "设置保存失败")?;
    settings_view(&app, &state, settings)
}

#[tauri::command]
pub fn ai_clear_key(app: AppHandle, state: State<AiState>) -> Result<(), String> {
    let _lock = state.settings_lock.lock().map_err(|_| "设置暂不可用")?;
    harness::invalidate(&state);
    let settings = read_settings(&app)?;
    if !settings.base_url.is_empty() {
        save_key(&app, &state, &settings.base_url, None)?;
    }
    Ok(())
}

#[derive(Deserialize, Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct News {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) url: String,
    pub(crate) published_at: String,
    pub(crate) content: String,
    #[serde(default)]
    pub(crate) source: String,
    #[serde(default)]
    pub(crate) kind: String,
    #[serde(default)]
    pub(crate) native_excerpt: String,
    #[serde(default)]
    pub(crate) source_only: bool,
    #[serde(default)]
    pub(crate) date_status: String,
}
fn completion_request(settings: &Settings, messages: Value, max_tokens: u32) -> (String, Value) {
    match settings.protocol {
        Protocol::ChatCompletions => (
            completion_url(settings),
            json!({"model":settings.model,"messages":messages,"stream":false,"max_tokens":max_tokens}),
        ),
        Protocol::Responses => (
            completion_url(settings),
            json!({"model":settings.model,"input":messages,"store":false,"stream":true,
                "max_output_tokens":if max_tokens == 32 { 512 } else { max_tokens }}),
        ),
    }
}

fn incomplete_response_message(body: &Value) -> &'static str {
    if body["incomplete_details"]["reason"] == "max_output_tokens" {
        "模型输出达到长度上限，本次内容不完整，请重新生成或更换模型"
    } else {
        "模型输出未完成，请重新生成或更换模型"
    }
}

fn response_text(body: &Value) -> Result<String, String> {
    if body["error"].is_object() || matches!(body["status"].as_str(), Some("failed" | "cancelled"))
    {
        return Err("AI 服务未能完成请求，请检查模型权限或稍后重试".into());
    }
    if body["status"] == "incomplete" {
        return Err(incomplete_response_message(body).into());
    }
    let text = body["output"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["type"] == "message" && item["role"] == "assistant")
        .flat_map(|item| item["content"].as_array().into_iter().flatten())
        .filter(|part| part["type"] == "output_text")
        .filter_map(|part| part["text"].as_str())
        .collect::<Vec<_>>()
        .join("");
    if text.trim().is_empty() {
        return Err("模型未返回正文，请检查模型是否支持 Responses API".into());
    }
    Ok(text)
}

fn completed_body(bytes: &[u8]) -> Result<Value, String> {
    if let Ok(body) = serde_json::from_slice(bytes) {
        return Ok(body);
    }
    let stream = std::str::from_utf8(bytes).map_err(|_| "AI 响应编码无效")?;
    let mut completed = None;
    for line in stream.lines().filter_map(|line| line.strip_prefix("data:")) {
        let Ok(event) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        match event["type"].as_str() {
            Some("response.completed") => completed = Some(event["response"].clone()),
            Some("response.incomplete") => {
                return Err(incomplete_response_message(&event["response"]).into())
            }
            Some("response.failed" | "error") => return Err("AI 联网检索未完成".into()),
            _ => (),
        }
    }
    completed.ok_or_else(|| "AI 联网检索响应中断".into())
}

fn completion_text(bytes: &[u8], protocol: Protocol) -> Result<String, String> {
    if protocol == Protocol::Responses {
        if let Ok(body) = serde_json::from_slice::<Value>(bytes) {
            return response_text(&body);
        }
        // Some Responses providers require streaming. Only accept the final completed
        // response, so interrupted streams never become a partial financial report.
        let stream = std::str::from_utf8(bytes).map_err(|_| "AI 响应编码无效")?;
        let mut completed = None;
        for line in stream.lines().filter_map(|line| line.strip_prefix("data:")) {
            let Ok(event) = serde_json::from_str::<Value>(line.trim()) else {
                continue;
            };
            match event["type"].as_str() {
                Some("response.completed") => completed = Some(event["response"].clone()),
                Some("response.incomplete") => {
                    return Err(incomplete_response_message(&event["response"]).into())
                }
                Some("response.failed" | "error") => {
                    return Err("AI 响应未完成，请检查模型权限、额度或稍后重试".into())
                }
                _ => (),
            }
        }
        return completed
            .as_ref()
            .ok_or_else(|| "AI 响应中断或格式无效，请重新生成".to_string())
            .and_then(response_text);
    }
    let body: Value =
        serde_json::from_slice(bytes).map_err(|_| "AI 服务返回的内容不是有效 JSON")?;
    if body["choices"][0]["finish_reason"] == "length" {
        return Err("模型输出达到长度上限，本次内容不完整".into());
    }
    if body["choices"][0]["finish_reason"] == "content_filter"
        || body["choices"][0]["message"]["refusal"]
            .as_str()
            .is_some_and(|s| !s.is_empty())
    {
        return Err("服务商未提供可用正文，本次响应未作为解读展示".into());
    }
    body["choices"][0]["message"]["content"]
        .as_str()
        .filter(|text| !text.trim().is_empty())
        .map(str::to_string)
        .ok_or_else(|| "模型未返回文本，请检查模型是否支持 Chat Completions".into())
}

fn provider_error(status: u16, bytes: &[u8], key: &str) -> String {
    let hint = match status {
        400 | 422 => "请求参数不兼容，请检查接口协议和服务商要求",
        401 => "认证失败，请检查当前 API 地址对应的密钥",
        403 => "访问被拒绝，请检查模型权限、账号状态或服务商访问限制",
        404 => "接口、模型或上游资源未找到",
        429 => "请求过多或额度不足，请稍后重试",
        300..=399 => "API 返回重定向，请直接填写最终服务地址",
        _ => "AI 服务返回错误，请稍后重试",
    };
    let mut result = format!("{}（{}）", hint, status);
    // Only expose a structured error message, never HTML, an entire response,
    // credential headers or a raw request dump. Diagnostic logs omit this text.
    if let Ok(body) = serde_json::from_slice::<Value>(bytes) {
        let message = body["error"]["message"]
            .as_str()
            .or_else(|| body["message"].as_str());
        if let Some(message) = message {
            let scrubbed = redact_provider_message(message, key);
            if !scrubbed.is_empty() {
                result.push_str(&format!("。服务商：{}", scrubbed));
            }
        }
    }
    result
}

fn redact_provider_message(message: &str, key: &str) -> String {
    let message = if key.is_empty() {
        message.to_string()
    } else {
        message.replace(key, "[密钥已隐藏]")
    };
    let mut hide_next = false;
    let words: Vec<String> = message
        .split_whitespace()
        .map(|word| {
            let lower = word.to_ascii_lowercase();
            if hide_next {
                hide_next = false;
                return "[凭据已隐藏]".into();
            }
            if lower.contains("bearer") || lower.contains("authorization") {
                hide_next = true;
                return "[认证信息已隐藏]".into();
            }
            if lower.contains("http://") || lower.contains("https://") {
                return "[链接已隐藏]".into();
            }
            if lower.contains("sk-")
                || word
                    .split(|c: char| !c.is_ascii_alphanumeric() && !"_-".contains(c))
                    .any(|part| part.len() >= 24)
            {
                return "[标识已隐藏]".into();
            }
            word.chars()
                .filter(|c| !c.is_control() && !matches!(*c, '<' | '>'))
                .collect()
        })
        .collect();
    words.join(" ").chars().take(400).collect()
}

fn transport_failure_message(error: &reqwest::Error, reading: bool, research: bool) -> String {
    if error.is_timeout() {
        if research {
            format!("AI 联网检索超时（{RESEARCH_TIMEOUT_SECONDS} 秒），请稍后重试")
        } else {
            format!("AI 服务响应超时（{ANALYSIS_TIMEOUT_SECONDS} 秒），请稍后重试")
        }
    } else if reading {
        "AI 响应传输中断，请检查网络或稍后重试".into()
    } else {
        "无法连接 AI 服务，请检查网络与 API 地址".into()
    }
}

fn research_response(
    bytes: &[u8],
    protocol: Protocol,
) -> Result<crate::ai_research::ResearchBatch, String> {
    let completed = completed_body(bytes);
    let mut reason = None;
    let body = match completed {
        Ok(body) => body,
        Err(error) => {
            reason = Some(error);
            // Preserve only complete native source objects, never truncated JSON.
            if let Ok(body) = serde_json::from_slice::<Value>(bytes) {
                body
            } else {
                let mut output = Vec::new();
                if let Ok(stream) = std::str::from_utf8(bytes) {
                    for line in stream.lines().filter_map(|s| s.strip_prefix("data:")) {
                        if let Ok(event) = serde_json::from_str::<Value>(line.trim()) {
                            if event["type"] == "response.output_item.done"
                                && event["item"]["type"] == "web_search_call"
                                && event["item"]["status"] == "completed"
                            {
                                output.push(event["item"].clone());
                            }
                        }
                    }
                }
                json!({"output":output})
            }
        }
    };
    let text = match completion_text(bytes, protocol) {
        Ok(text) => text,
        Err(error) => {
            reason = Some(error);
            String::new()
        }
    };
    let mut batch = crate::ai_research::parse_batch(&body, &text, chrono::Utc::now());
    if let Some(error) = reason {
        if batch.items.is_empty() {
            return Err(error);
        }
        batch.status = "sources_only".into();
        batch
            .warnings
            .push("检索正文未完整结束；仅保留接口实际返回的完整来源对象，未使用半截正文。".into());
    }
    Ok(batch)
}

async fn completion(
    app: &AppHandle,
    settings: &Settings,
    key: &str,
    messages: Value,
    max_tokens: u32,
    research: bool,
    run_id: Option<&str>,
) -> Result<String, String> {
    let client = reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(if research {
            RESEARCH_TIMEOUT_SECONDS
        } else {
            ANALYSIS_TIMEOUT_SECONDS
        }))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| "无法创建 AI 连接")?;
    let (url, mut payload) = completion_request(settings, messages, max_tokens);
    if research {
        super::ai_research::configure(
            &settings.base_url,
            &settings.model,
            settings.protocol,
            &mut payload,
        )?;
    }
    let started = std::time::Instant::now();
    let transport_failure = |error: reqwest::Error, reading: bool, received_bytes: usize| {
        let _ = super::append_client_log_entry(
            app,
            "warn",
            "ai",
            "request_transport_failed",
            "AI request transport failed",
            Some(json!({
                "phase": if reading { "read_response" } else { "send_request" },
                "research": research,
                "timeout": error.is_timeout(),
                "elapsedMs": started.elapsed().as_millis(),
                "receivedBytes": received_bytes,
                "protocol": settings.protocol,
            })),
        );
        transport_failure_message(&error, reading, research)
    };
    let mut response = client
        .post(url)
        .bearer_auth(key)
        .json(&payload)
        .send()
        .await
        .map_err(|error| transport_failure(error, false, 0))?;
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let mut error_bytes = Vec::new();
        while let Ok(Some(chunk)) = response.chunk().await {
            if error_bytes.len() + chunk.len() > 65536 {
                break;
            }
            error_bytes.extend_from_slice(&chunk);
        }
        return Err(provider_error(status, &error_bytes, key));
    }
    let mut bytes = Vec::new();
    loop {
        let chunk = match response.chunk().await {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break,
            Err(error) => {
                let message = transport_failure(error, true, bytes.len());
                if research {
                    if let Ok(mut batch) = research_response(&bytes, settings.protocol) {
                        if !batch.items.is_empty() {
                            batch.warnings.push(
                                "响应传输未正常结束，已保留收到的完整原生来源，不使用半截正文。"
                                    .into(),
                            );
                            return serde_json::to_string(&batch)
                                .map_err(|_| "检索结果格式无效".into());
                        }
                    }
                } else if let Ok(text) = completion_text(&bytes, settings.protocol) {
                    // A complete provider response can precede an interrupted EOF.
                    return Ok(text);
                }
                return Err(message);
            }
        };
        if bytes.len() + chunk.len() > 1024 * 1024 {
            return Err("AI 响应过大，已停止读取".into());
        }
        if bytes.is_empty() {
            if let Some(run_id) = run_id {
                use tauri::Emitter;
                let _ = app.emit_to("manager", "ai-transport-progress", json!({"runId":run_id,"phase":"receiving","research":research,"elapsedMs":started.elapsed().as_millis()}));
            }
        }
        bytes.extend_from_slice(&chunk);
    }
    if research {
        let batch = research_response(&bytes, settings.protocol)?;
        let _ = super::append_client_log_entry(
            app,
            "info",
            "ai",
            "research_filtered",
            "Research evidence filtered",
            Some(json!({
                "elapsedMs": started.elapsed().as_millis(), "receivedBytes": bytes.len(), "protocol": settings.protocol,
                "counts": batch.counts, "status": batch.status,
            })),
        );
        return serde_json::to_string(&batch).map_err(|_| "检索结果格式无效".into());
    }
    completion_text(&bytes, settings.protocol)
}

async fn guarded_completion(
    app: &AppHandle,
    state: &AiState,
    id: String,
    messages: Value,
    max_tokens: u32,
) -> Result<(String, String), String> {
    guarded_request(app, state, id, messages, max_tokens, false).await
}

pub(crate) async fn guarded_request(
    app: &AppHandle,
    state: &AiState,
    id: String,
    messages: Value,
    max_tokens: u32,
    research: bool,
) -> Result<(String, String), String> {
    if id.len() > 128 {
        return Err("请求标识无效".into());
    }
    let (settings, key) = {
        let _lock = state.settings_lock.lock().map_err(|_| "设置暂不可用")?;
        let mut settings = read_settings(app)?;
        settings.base_url = normalize_url(&settings.base_url)?;
        if settings.model.is_empty() {
            return Err("请先保存 API 设置".into());
        }
        let key = load_key(app, state, &settings.base_url)?.ok_or("请先填写 API 密钥")?;
        (settings, key)
    };
    let (abort, registration) = AbortHandle::new_pair();
    {
        let mut requests = state.requests.lock().map_err(|_| "AI 请求暂不可用")?;
        if let Some(index) = requests
            .cancelled
            .iter()
            .position(|cancelled| cancelled == &id)
        {
            requests.cancelled.remove(index);
            return Err("已取消生成".into());
        }
        if requests.active.is_some() {
            return Err("已有 AI 请求进行中，请等待或取消".into());
        }
        requests.active = Some((id.clone(), abort));
    }
    let result = Abortable::new(
        completion(app, &settings, &key, messages, max_tokens, research, None),
        registration,
    )
    .await
    .unwrap_or_else(|_| Err("已取消生成".into()));
    if let Ok(mut requests) = state.requests.lock() {
        if requests
            .active
            .as_ref()
            .is_some_and(|(current, _)| current == &id)
        {
            requests.active = None;
        }
    }
    result.map(|content| (content, settings.model))
}

#[tauri::command]
pub fn ai_cancel(state: State<AiState>, request_id: String) {
    if request_id.len() > 128 {
        return;
    }
    if let Ok(mut requests) = state.requests.lock() {
        if let Some((_, abort)) = requests.active.as_ref().filter(|(id, _)| id == &request_id) {
            abort.abort();
        } else {
            if requests.cancelled.len() >= 32 {
                requests.cancelled.pop_front();
            }
            requests.cancelled.push_back(request_id);
        }
    }
}

#[tauri::command]
pub async fn ai_test_connection(
    app: AppHandle,
    state: State<'_, AiState>,
    request_id: String,
) -> Result<(), String> {
    guarded_completion(
        &app,
        &state,
        request_id,
        json!([{"role":"user","content":"Reply OK."}]),
        32,
    )
    .await
    .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn response_body_timeouts_are_distinguished_from_disconnections() {
        use std::io::{Read, Write};

        for stalled in [true, false] {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let (release, wait) = std::sync::mpsc::channel();
            let server = std::thread::spawn(move || {
                let (mut socket, _) = listener.accept().unwrap();
                let mut request = [0; 4096];
                socket.read(&mut request).unwrap();
                socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nx",
                    )
                    .unwrap();
                if stalled {
                    let _ = wait.recv_timeout(Duration::from_secs(5));
                }
            });
            let mut response = reqwest::Client::builder()
                .no_proxy()
                .timeout(Duration::from_millis(500))
                .build()
                .unwrap()
                .get(format!("http://{address}"))
                .send()
                .await
                .unwrap();
            let error = loop {
                match response.chunk().await {
                    Ok(Some(_)) => (),
                    Ok(None) => panic!("incomplete response must fail"),
                    Err(error) => break error,
                }
            };
            let _ = release.send(());
            server.join().unwrap();
            assert_eq!(error.is_timeout(), stalled);
            let message = transport_failure_message(&error, true, true);
            if stalled {
                assert!(message.contains("联网检索超时"));
                assert!(message.contains("300 秒"));
                assert!(transport_failure_message(&error, true, false).contains("90 秒"));
            } else {
                assert!(message.contains("传输中断"));
                assert!(!message.contains("超时"));
            }
        }
    }

    #[test]
    fn diagnostics_preserve_provider_reason_and_redact_credentials() {
        let error = provider_error(
            404,
            br#"{"error":{"message":"The model gpt-5.5 does not exist"}}"#,
            "key",
        );
        assert!(error.contains("gpt-5.5 does not exist"));
        let error = provider_error(401, br#"{"message":"Invalid key secret123 Bearer another-secret https://example.invalid/path?token=hidden sk-abcdef012345"}"#, "secret123");
        for secret in [
            "secret123",
            "another-secret",
            "example.invalid",
            "sk-abcdef012345",
        ] {
            assert!(!error.contains(secret));
        }
        assert!(
            !provider_error(404, b"<html>proxy internal dump</html>", "key")
                .contains("internal dump")
        );
        assert!(
            !redact_provider_message("token=abcdefghijklmnopqrstuvwxyz123456", "")
                .contains("abcdefghijklmnopqrstuvwxyz")
        );
    }
    #[test]
    fn protocols_keep_old_settings_and_build_distinct_requests() {
        let old: Settings =
            serde_json::from_value(json!({"baseUrl":"https://example.invalid/v1","model":"test"}))
                .unwrap();
        assert_eq!(old.protocol, Protocol::ChatCompletions);
        let messages =
            json!([{"role":"system","content":"test"},{"role":"user","content":"hello"}]);
        let (url, body) = completion_request(&old, messages.clone(), 2500);
        assert!(url.ends_with("/chat/completions"));
        assert_eq!(body["messages"], messages);
        let settings = Settings {
            protocol: Protocol::Responses,
            ..old
        };
        let (url, body) = completion_request(&settings, messages.clone(), 2500);
        assert!(url.ends_with("/responses"));
        assert_eq!(body["input"], messages);
        assert_eq!(body["store"], false);
        assert!(body.get("messages").is_none());
        assert!(body.get("max_tokens").is_none());
        assert_eq!(
            normalize_url("https://example.invalid/v1/responses").unwrap(),
            "https://example.invalid/v1/responses"
        );
        for base in [
            "https://example.invalid",
            "https://example.invalid/responses",
            "https://example.invalid/custom/responses",
        ] {
            let settings = Settings {
                base_url: normalize_url(base).unwrap(),
                protocol: Protocol::Responses,
                model: "test".into(),
            };
            let expected = if base.ends_with("/responses") {
                base.to_string()
            } else {
                format!("{base}/responses")
            };
            assert_eq!(completion_url(&settings), expected);
        }
        assert_eq!(
            credential_scope("https://example.invalid/v1/responses"),
            credential_scope("https://example.invalid/v1")
        );
    }
    #[test]
    fn responses_only_accept_complete_assistant_output() {
        let body = json!({"status":"completed","output":[{"type":"reasoning","summary":[]},{"type":"message","role":"assistant","content":[{"type":"output_text","text":"part1"},{"type":"output_text","text":"part2"}]}]});
        assert_eq!(
            completion_text(&serde_json::to_vec(&body).unwrap(), Protocol::Responses).unwrap(),
            "part1part2"
        );
        let stream = format!(
            "event: response.completed\r\ndata: {}\r\n\r\ndata: [DONE]\n\n",
            json!({"type":"response.completed","response":body})
        );
        assert_eq!(
            completion_text(stream.as_bytes(), Protocol::Responses).unwrap(),
            "part1part2"
        );
        assert!(completion_text(
            b"data: {\"type\":\"response.output_text.delta\",\"delta\":\"partial\"}\n\n",
            Protocol::Responses
        )
        .is_err());
        assert!(response_text(&json!({"status":"incomplete","output":[]})).is_err());
        let incomplete = json!({"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[]});
        assert!(response_text(&incomplete).unwrap_err().contains("长度上限"));
        let stream = format!(
            "data: {}\n\n",
            json!({"type":"response.incomplete","response":incomplete})
        );
        assert!(completed_body(stream.as_bytes())
            .unwrap_err()
            .contains("长度上限"));
        assert!(completion_text(stream.as_bytes(), Protocol::Responses)
            .unwrap_err()
            .contains("长度上限"));
        assert!(completion_text(
            b"data: {\"type\":\"response.failed\"}\n\n",
            Protocol::Responses
        )
        .is_err());
    }
    #[test]
    fn endpoint_normalizes_and_rejects_embedded_credentials() {
        assert_eq!(
            normalize_url("https://example.invalid/v1/chat/completions/").unwrap(),
            "https://example.invalid/v1/chat/completions"
        );
        assert_eq!(
            normalize_url("http://127.0.0.1:8888").unwrap(),
            "http://127.0.0.1:8888"
        );
        for url in [
            "http://example.invalid/v1",
            "https://key@example.invalid/v1",
            "https://example.invalid?key=secret",
            "file:///tmp/test",
        ] {
            assert!(normalize_url(url).is_err());
        }
    }
    #[test]
    fn model_catalog_keeps_custom_base_paths_and_strips_completion_suffixes() {
        for base in [
            "https://example.invalid/compatible-mode/v1",
            "https://example.invalid/compatible-mode/v1/chat/completions/",
            "https://example.invalid/compatible-mode/v1/responses",
        ] {
            assert_eq!(
                models_url(base).unwrap(),
                "https://example.invalid/compatible-mode/v1/models"
            );
        }
        assert_eq!(
            models_url("http://127.0.0.1:18816").unwrap(),
            "http://127.0.0.1:18816/models"
        );
        assert!(models_url("https://example.invalid/v1?key=secret").is_err());
    }
    #[test]
    fn model_catalog_deduplicates_ids_and_rejects_invalid_or_non_catalog_responses() {
        let body = json!({"data":[{"id":"qwen-plus"},{"id":"deepseek-chat"},{"id":"qwen-plus"},{"id":""},{"id":"bad\nmodel"},{"id":"x".repeat(161)},{"name":"wrong"}]});
        assert_eq!(
            parse_models(&serde_json::to_vec(&body).unwrap()).unwrap(),
            vec!["deepseek-chat", "qwen-plus"]
        );
        for body in [
            b"<html>error</html>".as_slice(),
            br#"{"error":"denied"}"#,
            br#"{"data":[]}"#,
        ] {
            assert!(parse_models(body).is_err());
        }
    }
    #[test]
    fn empty_research_prose_preserves_complete_native_metadata() {
        let body = json!({"status":"completed","output":[{"type":"web_search_call","status":"completed","action":{"sources":[{"url":"https://example.com/a","title":"黄金来源"}]}}]});
        let b =
            research_response(&serde_json::to_vec(&body).unwrap(), Protocol::Responses).unwrap();
        assert_eq!(b.items.len(), 1);
        assert_eq!(b.status, "sources_only");
    }
    #[test]
    fn truncated_research_keeps_sources_but_never_partial_text() {
        let body = json!({"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[{"type":"web_search_call","status":"completed","action":{"sources":[{"url":"https://example.com/a","title":"黄金来源"}]}},{"type":"message","role":"assistant","content":[{"type":"output_text","text":"{partial"}]}]});
        let b =
            research_response(&serde_json::to_vec(&body).unwrap(), Protocol::Responses).unwrap();
        assert_eq!(b.items.len(), 1);
        assert!(b.items[0].content.is_empty());
    }
    #[test]
    fn complete_sse_source_object_survives_missing_final_response() {
        let event = json!({"type":"response.output_item.done","item":{"type":"web_search_call","status":"completed","action":{"sources":[{"url":"https://example.com/a","title":"来源"}]}}});
        let stream = format!("data: {event}\n\ndata: {{truncated");
        let b = research_response(stream.as_bytes(), Protocol::Responses).unwrap();
        assert_eq!(b.items.len(), 1);
        assert_eq!(b.status, "sources_only");
    }
    #[test]
    fn chat_length_and_refusal_are_not_valid_report_text() {
        for reason in ["length", "content_filter"] {
            let body = json!({"choices":[{"finish_reason":reason,"message":{"content":"{}"}}]});
            assert!(completion_text(
                &serde_json::to_vec(&body).unwrap(),
                Protocol::ChatCompletions
            )
            .is_err());
        }
    }
}
