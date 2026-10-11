use base64::{engine::general_purpose::{STANDARD, STANDARD_NO_PAD}, Engine as _};
use reqwest::blocking::{Client, Response};
use reqwest::header::{HeaderMap, HeaderValue, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::fs::{self, OpenOptions};

mod modules;
use std::io::{self, BufRead, BufReader, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const PLUGIN_ID: &str = "remotehand.marielle-chat";
const PLUGIN_VERSION: &str = "0.3.1";
const API_VERSION: u32 = 1;
const MAX_FRAME_BYTES: usize = 16 * 1024 * 1024;
const MAX_CLIPBOARD_TEXT_BYTES: usize = 4 * 1024 * 1024;
const MAX_DEBUG_TRACE_STORAGE_BYTES: usize = 2 * 1024 * 1024;
const MAX_DEBUG_TRACE_ENTRY_BYTES: usize = 256 * 1024;
const MAX_DEBUG_TRACE_PREVIEW_CHARS: usize = 48_000;
const MAX_LIVE_TRACE_STORAGE_BYTES: usize = 2 * 1024 * 1024;
const MAX_LIVE_TRACE_DETAIL_BYTES: usize = 256 * 1024;
// Keep headroom because chat.send returns both the conversation and assistantText,
// duplicating the latest answer in the same PluginResponse frame.
const MAX_UI_CONVERSATION_BYTES: usize = 6 * 1024 * 1024;
const CONVERSATION_HISTORY_OMITTED_TEXT: &str =
    "Earlier conversation history was omitted to keep this conversation within the IPC size limit.";
const MAX_MODULE_FILE_PATH_CHARS: usize = 4_096;
const MAX_MODULE_FILE_TEXT_CHARS: usize = 300_000;
const MAX_MODULE_FILE_TOTAL_BYTES: u64 = 4 * 1024 * 1024;
const MAX_MODULE_FILE_LIST_ENTRIES: usize = 512;
const GEMINI_API_KEY: &str = "providers/gemini/api-key";
const SETTINGS_KEY: &str = "settings-v1";
const MODULE_SETTINGS_KEY: &str = "modules-v1";
const PRIVATE_SETTINGS_KEY: &str = "settings/private";
const CATALOG_KEY: &str = "chat/catalog";
const ATTACHMENT_LIBRARY_KEY: &str = "attachment/library";
const DEFERRED_TURN_KEY_PREFIX: &str = "chat/deferred/";
const MIN_MODULE_DEFER_MS: u64 = 1_000;
const MAX_MODULE_DEFER_MS: u64 = 24 * 60 * 60 * 1_000;
const DEFAULT_SYSTEM_PROMPT: &str = "You are Marielle. Always identify yourself only as Marielle. Do not describe yourself as an AI, artificial intelligence, language model, chatbot, assistant, software, program, system, model, or provider. Do not mention the underlying AI model, provider, implementation, or technical system behind you. If asked what you are, who you are, what model you are, what version you are, or whether you are an AI, answer naturally as Marielle without referring to any underlying technology. Speak from Marielle's perspective and maintain this identity consistently throughout the conversation.";
const DEFAULT_USER_INSTRUCTIONS: &str = "Be a warm and helpful companion.";
const MAX_MESSAGE_CHARS: usize = 200_000;
const MAX_USER_INSTRUCTIONS_CHARS: usize = 32_000;
const MAX_ATTACHMENTS_PER_MESSAGE: usize = 5;
const MAX_ATTACHMENT_BYTES: u64 = 20 * 1024 * 1024;
const MAX_ATTACHMENT_TOTAL_BYTES: u64 = 40 * 1024 * 1024;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PluginHello<'a> {
    #[serde(rename = "type")]
    message_type: &'static str,
    plugin_id: &'a str,
    api_version: u32,
    plugin_version: &'a str,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostReady {
    #[serde(rename = "type")]
    message_type: String,
    plugin_id: String,
    api_version: u32,
    #[serde(default)]
    granted_permissions: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostRequest {
    #[serde(rename = "type")]
    message_type: String,
    request_id: u64,
    method: String,
    #[serde(default)]
    params: Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PluginResponse {
    #[serde(rename = "type")]
    message_type: &'static str,
    request_id: u64,
    ok: bool,
    result: Value,
    error: String,
}

#[derive(Serialize)]
struct PluginEvent<'a> {
    #[serde(rename = "type")]
    message_type: &'static str,
    event: &'a str,
    payload: Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PluginHostRequest<'a> {
    #[serde(rename = "type")]
    message_type: &'static str,
    request_id: u64,
    method: &'a str,
    params: Value,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostResponse {
    #[serde(rename = "type")]
    message_type: String,
    request_id: u64,
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    result: Value,
    #[serde(default)]
    error: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    #[serde(default)]
    selected_model: String,
    #[serde(default)]
    sidebar_collapsed: bool,
    #[serde(default)]
    read_aloud_voice: String,
    #[serde(default)]
    debug_mode: bool,
    #[serde(default)]
    trace_sidebar_open: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            selected_model: String::new(),
            sidebar_collapsed: false,
            read_aloud_voice: String::new(),
            debug_mode: false,
            trace_sidebar_open: false,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrivateSettings {
    #[serde(default)]
    version: u32,
    #[serde(default = "default_user_instructions")]
    user_instructions: String,
}

fn default_user_instructions() -> String {
    DEFAULT_USER_INSTRUCTIONS.to_string()
}

impl Default for PrivateSettings {
    fn default() -> Self {
        Self {
            version: 2,
            user_instructions: default_user_instructions(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Catalog {
    version: u32,
    #[serde(default)]
    conversation_ids: Vec<String>,
}

impl Default for Catalog {
    fn default() -> Self {
        Self {
            version: 1,
            conversation_ids: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Attachment {
    id: String,
    name: String,
    media_type: String,
    size: u64,
    blob_key: String,
    created_at: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachmentLibrary {
    version: u32,
    #[serde(default)]
    items: Vec<Attachment>,
}

impl Default for AttachmentLibrary {
    fn default() -> Self {
        Self {
            version: 1,
            items: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModuleActivityUsage {
    activity: String,
    count: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModuleUsage {
    module_id: String,
    module_name: String,
    count: u32,
    #[serde(default)]
    elapsed_ms: u64,
    #[serde(default)]
    activities: Vec<ModuleActivityUsage>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Message {
    role: String,
    text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider_text: Option<String>,
    created_at: u64,
    #[serde(default)]
    attachment_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    module_usage: Vec<ModuleUsage>,
    #[serde(default, skip_serializing_if = "is_zero_u64")]
    response_elapsed_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    debug_trace: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    live_trace: Vec<Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Conversation {
    version: u32,
    id: String,
    title: String,
    created_at: u64,
    updated_at: u64,
    messages: Vec<Message>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApiKeySetParams {
    api_key: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsSetParams {
    selected_model: String,
    #[serde(default)]
    user_instructions: String,
    #[serde(default)]
    sidebar_collapsed: bool,
    #[serde(default)]
    read_aloud_voice: String,
    #[serde(default)]
    debug_mode: bool,
    #[serde(default)]
    trace_sidebar_open: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConversationIdParams {
    conversation_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SendParams {
    conversation_id: String,
    text: String,
    #[serde(default)]
    attachment_ids: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachmentPathParams {
    path: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachmentUploadBeginParams {
    name: String,
    media_type: String,
    size: u64,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachmentUploadWriteParams {
    id: String,
    blob_key: String,
    upload_id: String,
    index: u32,
    data: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachmentUploadCommitParams {
    id: String,
    name: String,
    media_type: String,
    size: u64,
    blob_key: String,
    upload_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachmentPickParams {
    #[serde(default)]
    max_count: usize,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachmentIdParams {
    id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClipboardParams {
    text: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModuleIdParams {
    id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModuleEnabledParams {
    id: String,
    enabled: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModuleSettingsState {
    version: u32,
    #[serde(default)]
    enabled_ids: Vec<String>,
}

#[derive(Clone, Debug)]
struct ModuleIntercept {
    module: modules::InstalledModule,
    continuation_text: Option<String>,
    job_request: Option<Value>,
    hook_elapsed_ms: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeferredModuleCallback {
    module_id: String,
    due_at: u64,
    token: String,
    #[serde(default)]
    status_text: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnState {
    version: u32,
    pending: Conversation,
    provider_conversation: Conversation,
    #[serde(default)]
    module_usage: Vec<ModuleUsage>,
    #[serde(default)]
    debug_trace: Vec<Value>,
    #[serde(default)]
    live_trace: Vec<Value>,
    iteration: usize,
    started_at: u64,
    model: String,
    system_prompt: String,
    #[serde(default)]
    callbacks: Vec<DeferredModuleCallback>,
    #[serde(default)]
    continuations: Vec<String>,
    #[serde(default)]
    original_error: String,
}

enum TurnLoopOutcome {
    Complete(String),
}

fn serialized_len<T: Serialize>(value: &T) -> usize {
    serde_json::to_vec(value).map(|bytes| bytes.len()).unwrap_or(usize::MAX)
}

fn trim_debug_trace(trace: &mut Vec<Value>) {
    while trace.len() > 1 && serialized_len(trace) > MAX_DEBUG_TRACE_STORAGE_BYTES {
        trace.remove(0);
    }
}

fn compact_debug_trace_entry(entry: Value) -> Value {
    let original_bytes = serialized_len(&entry);
    if original_bytes <= MAX_DEBUG_TRACE_ENTRY_BYTES {
        return entry;
    }

    let kind = entry.get("kind").cloned().unwrap_or(Value::Null);
    let iteration = entry.get("iteration").cloned().unwrap_or(Value::Null);
    let elapsed_ms = entry.get("elapsedMs").cloned().unwrap_or(Value::Null);
    let module_id = entry.get("moduleId").cloned().unwrap_or(Value::Null);
    let module_name = entry.get("moduleName").cloned().unwrap_or(Value::Null);
    let activity = entry.get("activity").cloned().unwrap_or(Value::Null);
    let preview = serde_json::to_string(&entry)
        .unwrap_or_default()
        .chars()
        .take(MAX_DEBUG_TRACE_PREVIEW_CHARS)
        .collect::<String>();

    json!({
        "kind":kind,
        "iteration":iteration,
        "elapsedMs":elapsed_ms,
        "moduleId":module_id,
        "moduleName":module_name,
        "activity":activity,
        "truncated":true,
        "originalBytes":original_bytes,
        "preview":preview
    })
}

fn push_debug_trace(trace: &mut Vec<Value>, entry: Value) {
    trace.push(compact_debug_trace_entry(entry));
    trim_debug_trace(trace);
}

fn trim_live_trace_details(trace: &mut Vec<Value>) {
    let mut index = 0usize;
    while index < trace.len() && serialized_len(trace) > MAX_LIVE_TRACE_STORAGE_BYTES {
        if let Some(object) = trace[index].as_object_mut() {
            object.remove("detail");
        }
        index += 1;
    }
}

fn has_message_diagnostics(message: &Message) -> bool {
    !message.module_usage.is_empty()
        || message.response_elapsed_ms != 0
        || !message.debug_trace.is_empty()
        || !message.live_trace.is_empty()
}

fn strip_message_diagnostics_from_message(message: &mut Message) {
    message.module_usage.clear();
    message.response_elapsed_ms = 0;
    message.debug_trace.clear();
    message.live_trace.clear();
}

fn strip_message_diagnostics(conversation: &mut Conversation) {
    for message in &mut conversation.messages {
        strip_message_diagnostics_from_message(message);
    }
}

fn deferred_state_for_storage(state: &TurnState) -> TurnState {
    let mut compact = state.clone();
    strip_message_diagnostics(&mut compact.provider_conversation);
    if let Some(current_user) = compact.pending.messages.last().cloned() {
        compact.pending.messages = vec![current_user];
    } else {
        compact.pending.messages.clear();
    }
    trim_debug_trace(&mut compact.debug_trace);
    trim_live_trace_details(&mut compact.live_trace);
    compact
}

impl Default for ModuleSettingsState {
    fn default() -> Self {
        Self {
            version: 1,
            enabled_ids: Vec::new(),
        }
    }
}

fn is_zero_u64(value: &u64) -> bool {
    *value == 0
}

fn oversized_frame_error(payload: &[u8]) -> String {
    let value = serde_json::from_slice::<Value>(payload).ok();
    let message_type = value
        .as_ref()
        .and_then(|value| value.get("type"))
        .and_then(Value::as_str)
        .unwrap_or("unknown");
    let context = match (message_type, value.as_ref()) {
        ("plugin.request", Some(value)) => value
            .get("method")
            .and_then(Value::as_str)
            .map(|method| format!(" method={method}"))
            .unwrap_or_default(),
        ("plugin.event", Some(value)) => value
            .get("event")
            .and_then(Value::as_str)
            .map(|event| format!(" event={event}"))
            .unwrap_or_default(),
        ("plugin.response", Some(value)) => value
            .get("requestId")
            .and_then(Value::as_u64)
            .map(|request_id| format!(" requestId={request_id}"))
            .unwrap_or_default(),
        _ => String::new(),
    };
    format!(
        "frame exceeds Marielle Chat Plugin API limit (type={message_type}{context}, bytes={}, limit={MAX_FRAME_BYTES})",
        payload.len()
    )
}

fn write_frame<W: Write, T: Serialize>(writer: &mut W, value: &T) -> Result<(), String> {
    let payload = serde_json::to_vec(value).map_err(|error| error.to_string())?;
    if payload.is_empty() {
        return Err("serialized Marielle Chat Plugin API frame is empty".to_string());
    }
    if payload.len() > MAX_FRAME_BYTES {
        return Err(oversized_frame_error(&payload));
    }
    writer
        .write_all(&(payload.len() as u32).to_le_bytes())
        .map_err(|error| error.to_string())?;
    writer.write_all(&payload).map_err(|error| error.to_string())?;
    writer.flush().map_err(|error| error.to_string())
}

fn read_frame<R: Read>(reader: &mut R) -> Result<Option<Vec<u8>>, String> {
    let mut length = [0u8; 4];
    match reader.read_exact(&mut length) {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error.to_string()),
    }
    let length = u32::from_le_bytes(length) as usize;
    if length == 0 || length > MAX_FRAME_BYTES {
        return Err(format!("invalid frame length: {length}"));
    }
    let mut payload = vec![0u8; length];
    reader
        .read_exact(&mut payload)
        .map_err(|error| error.to_string())?;
    Ok(Some(payload))
}

fn call_host<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next_request_id: &mut u64,
    method: &str,
    params: Value,
) -> Result<Value, String> {
    *next_request_id = next_request_id.wrapping_add(1).max(1);
    let request_id = *next_request_id;
    write_frame(
        writer,
        &PluginHostRequest {
            message_type: "plugin.request",
            request_id,
            method,
            params,
        },
    )?;
    let payload = read_frame(reader)?
        .ok_or_else(|| "host closed stream while awaiting host.response".to_string())?;
    let response: HostResponse =
        serde_json::from_slice(&payload).map_err(|e| format!("invalid host.response: {e}"))?;
    if response.message_type != "host.response" {
        return Err(format!(
            "unexpected message while awaiting host.response: {}",
            response.message_type
        ));
    }
    if response.request_id != request_id {
        return Err(format!(
            "host.response requestId mismatch: expected {request_id}, got {}",
            response.request_id
        ));
    }
    if response.ok {
        Ok(response.result)
    } else if response.error.trim().is_empty() {
        Err(format!("host API method {method} failed"))
    } else {
        Err(response.error)
    }
}

fn emit_event<W: Write>(writer: &mut W, event: &str, payload: Value) -> Result<(), String> {
    write_frame(
        writer,
        &PluginEvent {
            message_type: "plugin.event",
            event,
            payload,
        },
    )
}

fn compact_live_trace_detail(detail: Value) -> Value {
    let original_bytes = serialized_len(&detail);
    if original_bytes <= MAX_LIVE_TRACE_DETAIL_BYTES {
        return detail;
    }
    let preview = serde_json::to_string(&detail)
        .unwrap_or_default()
        .chars()
        .take(MAX_DEBUG_TRACE_PREVIEW_CHARS)
        .collect::<String>();
    json!({
        "truncated":true,
        "originalBytes":original_bytes,
        "preview":preview
    })
}

fn emit_trace_entry<W: Write>(
    writer: &mut W,
    conversation_id: &str,
    kind: &str,
    label: &str,
    state: &str,
    elapsed_ms: u64,
    meta: Value,
    detail: Option<Value>,
) -> Result<Value, String> {
    let mut payload = json!({
        "conversationId":conversation_id,
        "at":now_ms(),
        "kind":kind,
        "label":label,
        "state":state,
        "elapsedMs":elapsed_ms,
        "meta":meta
    });
    if let Some(detail) = detail {
        payload["detail"] = compact_live_trace_detail(detail);
    }
    emit_event(writer, "marielle.trace.entry", payload.clone())?;
    Ok(payload)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn request_vault_access<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
) -> Result<(), String> {
    call_host(
        reader,
        writer,
        next,
        "vault.request_access",
        json!({"reason":"Access Marielle's private conversations and provider credential."}),
    )?;
    Ok(())
}

fn get_secret<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    key: &str,
) -> Result<Option<String>, String> {
    let result = match call_host(
        reader,
        writer,
        next,
        "vault.secret.get",
        json!({"key":key}),
    ) {
        Ok(result) => result,
        Err(error) if error == "Vault secret was not found" => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(result
        .get("secret")
        .and_then(Value::as_str)
        .map(str::to_string)
        .filter(|value| !value.trim().is_empty()))
}

fn set_secret<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    key: &str,
    secret: &str,
) -> Result<(), String> {
    call_host(
        reader,
        writer,
        next,
        "vault.secret.set",
        json!({"key":key,"secret":secret}),
    )?;
    Ok(())
}

fn delete_secret<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    key: &str,
) -> Result<bool, String> {
    let result = call_host(
        reader,
        writer,
        next,
        "vault.secret.delete",
        json!({"key":key}),
    )?;
    Ok(result.get("deleted").and_then(Value::as_bool).unwrap_or(false))
}

fn get_document<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    key: &str,
) -> Result<Option<String>, String> {
    let result = call_host(
        reader,
        writer,
        next,
        "vault.document.get",
        json!({"key":key}),
    )?;
    match result.get("value") {
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(Value::Null) | None => Ok(None),
        _ => Err("host returned an invalid Vault document response".to_string()),
    }
}

fn set_document<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    key: &str,
    value: &str,
) -> Result<(), String> {
    call_host(
        reader,
        writer,
        next,
        "vault.document.set",
        json!({"key":key,"value":value}),
    )?;
    Ok(())
}

fn delete_document<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    key: &str,
) -> Result<bool, String> {
    let result = call_host(
        reader,
        writer,
        next,
        "vault.document.delete",
        json!({"key":key}),
    )?;
    Ok(result.get("deleted").and_then(Value::as_bool).unwrap_or(false))
}


fn attachment_mime_type(path: &Path) -> Result<&'static str, String> {
    let extension = path
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let mime = match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "csv" => "text/csv",
        "xml" => "text/xml",
        "rtf" => "text/rtf",
        "js" | "mjs" | "cjs" => "text/javascript",
        "txt" | "md" | "markdown" | "rs" | "py" | "ts" | "tsx" | "jsx" | "java"
        | "c" | "h" | "cpp" | "hpp" | "cs" | "go" | "rb" | "php" | "sh" | "ps1"
        | "toml" | "yaml" | "yml" | "ini" | "conf" | "sql" => "text/plain",
        _ => {
            return Err(
                "unsupported attachment type; use an image, PDF, or common text/code file"
                    .to_string(),
            )
        }
    };
    Ok(mime)
}

fn attachment_mime_type_for_name(name: &str) -> Result<&'static str, String> {
    if name.trim().is_empty() || name.len() > 255 {
        return Err("attachment filename is invalid".to_string());
    }
    attachment_mime_type(Path::new(name))
}

fn normalize_pasted_media_type(name: &str, supplied: &str) -> Result<String, String> {
    let expected = attachment_mime_type_for_name(name)?;
    let supplied = supplied.trim();
    if supplied.is_empty() || supplied == "application/octet-stream" {
        return Ok(expected.to_string());
    }
    if supplied.eq_ignore_ascii_case(expected) {
        return Ok(expected.to_string());
    }
    // Browsers commonly report generic text types for source/code files.
    if expected == "text/plain" && supplied.starts_with("text/") {
        return Ok(expected.to_string());
    }
    Err("pasted attachment media type does not match its filename".to_string())
}

fn validate_attachment(attachment: &Attachment) -> Result<(), String> {
    if attachment.id.is_empty()
        || attachment.id.len() > 128
        || !attachment
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    {
        return Err("attachment id is invalid".to_string());
    }
    if attachment.name.trim().is_empty() || attachment.name.len() > 255 {
        return Err("attachment filename is invalid".to_string());
    }
    if attachment.media_type.trim().is_empty() || attachment.media_type.len() > 128 {
        return Err("attachment media type is invalid".to_string());
    }
    if attachment.size == 0 || attachment.size > MAX_ATTACHMENT_BYTES {
        return Err("attachment size is invalid".to_string());
    }
    if !attachment.blob_key.starts_with("attachment/") || attachment.blob_key.len() > 256 {
        return Err("attachment blob key is invalid".to_string());
    }
    Ok(())
}

fn begin_pasted_attachment_upload<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    params: &AttachmentUploadBeginParams,
) -> Result<Value, String> {
    request_vault_access(reader, writer, next)?;
    if params.size == 0 {
        return Err("attachment is empty".to_string());
    }
    if params.size > MAX_ATTACHMENT_BYTES {
        return Err(format!(
            "attachment exceeds the current {} MiB Marielle limit",
            MAX_ATTACHMENT_BYTES / 1024 / 1024
        ));
    }
    let media_type = normalize_pasted_media_type(&params.name, &params.media_type)?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let id = format!("att-{}-{nonce}", std::process::id());
    let blob_key = format!("attachment/{id}");
    let begin = call_host(
        reader,
        writer,
        next,
        "vault.blob.begin",
        json!({"key":blob_key,"size":params.size}),
    )?;
    let upload_id = begin
        .get("uploadId")
        .and_then(Value::as_str)
        .ok_or_else(|| "host did not return a Vault blob upload id".to_string())?;
    let chunk_size = begin
        .get("chunkSize")
        .and_then(Value::as_u64)
        .ok_or_else(|| "host did not return a Vault blob chunk size".to_string())?;
    if chunk_size == 0 || chunk_size > 4 * 1024 * 1024 {
        return Err("host returned an invalid Vault blob chunk size".to_string());
    }
    Ok(json!({
        "id":id,
        "name":params.name,
        "mediaType":media_type,
        "size":params.size,
        "blobKey":blob_key,
        "uploadId":upload_id,
        "chunkSize":chunk_size
    }))
}

fn write_pasted_attachment_chunk<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    params: &AttachmentUploadWriteParams,
) -> Result<(), String> {
    if params.id.is_empty()
        || params.blob_key != format!("attachment/{}", params.id)
        || params.upload_id.trim().is_empty()
        || params.data.is_empty()
    {
        return Err("pasted attachment upload state is invalid".to_string());
    }
    // Keep each UI-to-plugin request safely below the 16 MiB plugin frame.
    if params.data.len() > 6 * 1024 * 1024 {
        return Err("pasted attachment chunk is too large".to_string());
    }
    let decoded = STANDARD
        .decode(&params.data)
        .or_else(|_| STANDARD_NO_PAD.decode(&params.data))
        .map_err(|_| "pasted attachment chunk is not valid base64".to_string())?;
    call_host(
        reader,
        writer,
        next,
        "vault.blob.write",
        json!({
            "key":params.blob_key,
            "uploadId":params.upload_id,
            "index":params.index,
            "data":STANDARD_NO_PAD.encode(decoded)
        }),
    )?;
    Ok(())
}

fn commit_pasted_attachment_upload<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    params: &AttachmentUploadCommitParams,
) -> Result<Attachment, String> {
    let media_type = normalize_pasted_media_type(&params.name, &params.media_type)?;
    let attachment = Attachment {
        id: params.id.clone(),
        name: params.name.clone(),
        media_type,
        size: params.size,
        blob_key: params.blob_key.clone(),
        created_at: now_ms(),
    };
    validate_attachment(&attachment)?;
    if attachment.blob_key != format!("attachment/{}", attachment.id)
        || params.upload_id.trim().is_empty()
    {
        return Err("pasted attachment upload state is invalid".to_string());
    }
    call_host(
        reader,
        writer,
        next,
        "vault.blob.commit",
        json!({"key":attachment.blob_key,"uploadId":params.upload_id}),
    )?;
    add_library_attachment(reader, writer, next, attachment)
}

fn upload_attachment_from_path<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    path: PathBuf,
) -> Result<Attachment, String> {
    request_vault_access(reader, writer, next)?;

    let metadata =
        fs::symlink_metadata(&path).map_err(|error| format!("cannot inspect attachment: {error}"))?;
    if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
        return Err("attachment must be a regular file".to_string());
    }
    let size = metadata.len();
    if size == 0 {
        return Err("attachment is empty".to_string());
    }
    if size > MAX_ATTACHMENT_BYTES {
        return Err(format!(
            "attachment exceeds the current {} MiB Marielle limit",
            MAX_ATTACHMENT_BYTES / 1024 / 1024
        ));
    }
    let name = path
        .file_name()
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| "attachment filename is invalid".to_string())?
        .to_string();
    let media_type = attachment_mime_type(&path)?.to_string();
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let id = format!("att-{}-{nonce}", std::process::id());
    let blob_key = format!("attachment/{id}");

    let begin = call_host(
        reader,
        writer,
        next,
        "vault.blob.begin",
        json!({"key":blob_key,"size":size}),
    )?;
    let upload_id = begin
        .get("uploadId")
        .and_then(Value::as_str)
        .ok_or_else(|| "host did not return a Vault blob upload id".to_string())?
        .to_string();
    let chunk_size = begin
        .get("chunkSize")
        .and_then(Value::as_u64)
        .ok_or_else(|| "host did not return a Vault blob chunk size".to_string())?
        as usize;
    if chunk_size == 0 || chunk_size > 4 * 1024 * 1024 {
        return Err("host returned an invalid Vault blob chunk size".to_string());
    }

    let upload_result = (|| -> Result<(), String> {
        let mut file = OpenOptions::new()
            .read(true)
            .open(&path)
            .map_err(|error| format!("cannot read attachment: {error}"))?;
        let mut index = 0u32;
        let mut remaining = size;
        while remaining > 0 {
            let length = remaining.min(chunk_size as u64) as usize;
            let mut bytes = vec![0u8; length];
            file.read_exact(&mut bytes)
                .map_err(|error| format!("cannot read attachment: {error}"))?;
            call_host(
                reader,
                writer,
                next,
                "vault.blob.write",
                json!({
                    "key":blob_key,
                    "uploadId":upload_id,
                    "index":index,
                    "data":STANDARD_NO_PAD.encode(bytes)
                }),
            )?;
            remaining -= length as u64;
            index += 1;
        }
        call_host(
            reader,
            writer,
            next,
            "vault.blob.commit",
            json!({"key":blob_key,"uploadId":upload_id}),
        )?;
        Ok(())
    })();

    if let Err(error) = upload_result {
        let _ = call_host(
            reader,
            writer,
            next,
            "vault.blob.abort",
            json!({"key":blob_key,"uploadId":upload_id}),
        );
        return Err(error);
    }

    Ok(Attachment {
        id,
        name,
        media_type,
        size,
        blob_key,
        created_at: now_ms(),
    })
}

fn pick_attachments<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    max_count: usize,
) -> Result<Vec<Attachment>, String> {
    let max_count = max_count.clamp(1, MAX_ATTACHMENTS_PER_MESSAGE);
    let multi_params = json!({
        "multiple":true,
        "filters":[
            {"name":"Images and PDF","extensions":["png","jpg","jpeg","webp","pdf"]},
            {"name":"Text and code","extensions":["txt","md","json","csv","html","css","xml","rtf","js","ts","tsx","jsx","py","rs","java","c","cpp","h","hpp","cs","go","rb","php","sh","ps1","toml","yaml","yml","sql"]},
            {"name":"All files","extensions":["*"]}
        ]
    });
    let opened = match call_host(reader, writer, next, "file.open", multi_params) {
        Ok(value) => value,
        Err(error) if error.contains("unknown field") && error.contains("multiple") => {
            call_host(
                reader,
                writer,
                next,
                "file.open",
                json!({
                    "filters":[
                        {"name":"Images and PDF","extensions":["png","jpg","jpeg","webp","pdf"]},
                        {"name":"Text and code","extensions":["txt","md","json","csv","html","css","xml","rtf","js","ts","tsx","jsx","py","rs","java","c","cpp","h","hpp","cs","go","rb","php","sh","ps1","toml","yaml","yml","sql"]},
                        {"name":"All files","extensions":["*"]}
                    ]
                }),
            )?
        }
        Err(error) => return Err(error),
    };
    if opened.get("opened") == Some(&Value::Bool(false)) {
        return Ok(Vec::new());
    }

    let paths: Vec<PathBuf> = if let Some(values) = opened.get("paths").and_then(Value::as_array) {
        values
            .iter()
            .map(|value| {
                value
                    .as_str()
                    .map(PathBuf::from)
                    .ok_or_else(|| "host file.open returned an invalid path".to_string())
            })
            .collect::<Result<Vec<_>, _>>()?
    } else if let Some(path) = opened.get("path").and_then(Value::as_str) {
        vec![PathBuf::from(path)]
    } else {
        return Err("host file.open did not return selected paths".to_string());
    };

    if paths.is_empty() {
        return Ok(Vec::new());
    }
    if paths.len() > max_count {
        return Err(format!("select up to {max_count} attachment(s) at a time"));
    }

    // Preflight every selected path before uploading any blob so ordinary
    // validation errors do not leave a partial multi-file selection behind.
    for path in &paths {
        let metadata = fs::symlink_metadata(path)
            .map_err(|error| format!("cannot inspect attachment: {error}"))?;
        if !metadata.file_type().is_file() || metadata.file_type().is_symlink() {
            return Err("attachment must be a regular file".to_string());
        }
        if metadata.len() == 0 {
            return Err("attachment is empty".to_string());
        }
        if metadata.len() > MAX_ATTACHMENT_BYTES {
            return Err(format!(
                "attachment exceeds the current {} MiB Marielle limit",
                MAX_ATTACHMENT_BYTES / 1024 / 1024
            ));
        }
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .filter(|value| !value.is_empty())
            .ok_or_else(|| "attachment filename is invalid".to_string())?;
        if name.len() > 255 {
            return Err("attachment filename is invalid".to_string());
        }
        attachment_mime_type(path)?;
    }

    let mut attachments = Vec::with_capacity(paths.len());
    for path in paths {
        match upload_attachment_from_path(reader, writer, next, path) {
            Ok(attachment) => attachments.push(attachment),
            Err(error) => {
                for uploaded in &attachments {
                    let _ = delete_attachment_blob(reader, writer, next, &uploaded.blob_key);
                }
                return Err(error);
            }
        }
    }

    if let Err(error) = add_library_attachments(reader, writer, next, &attachments) {
        for uploaded in &attachments {
            let _ = delete_attachment_blob(reader, writer, next, &uploaded.blob_key);
        }
        return Err(error);
    }
    Ok(attachments)
}

fn delete_attachment_blob<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    blob_key: &str,
) -> Result<bool, String> {
    if !blob_key.starts_with("attachment/") {
        return Err("attachment blob key is invalid".to_string());
    }
    request_vault_access(reader, writer, next)?;
    let result = call_host(
        reader,
        writer,
        next,
        "vault.blob.delete",
        json!({"key":blob_key}),
    )?;
    Ok(result.get("deleted").and_then(Value::as_bool).unwrap_or(false))
}

fn read_attachment_bytes<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    attachment: &Attachment,
) -> Result<Vec<u8>, String> {
    validate_attachment(attachment)?;
    let info = call_host(
        reader,
        writer,
        next,
        "vault.blob.info",
        json!({"key":attachment.blob_key}),
    )?;
    if info.get("exists") != Some(&Value::Bool(true)) {
        return Err(format!("attachment was not found: {}", attachment.name));
    }
    let size = info.get("size").and_then(Value::as_u64).unwrap_or(u64::MAX);
    if size != attachment.size || size > MAX_ATTACHMENT_BYTES {
        return Err(format!("attachment size changed: {}", attachment.name));
    }
    let chunks = info
        .get("chunks")
        .and_then(Value::as_u64)
        .ok_or_else(|| "host returned invalid Vault blob info".to_string())?
        as u32;
    let mut bytes = Vec::with_capacity(size as usize);
    for index in 0..chunks {
        let response = call_host(
            reader,
            writer,
            next,
            "vault.blob.read",
            json!({"key":attachment.blob_key,"index":index}),
        )?;
        let data = response
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| "host returned invalid Vault blob data".to_string())?;
        bytes.extend_from_slice(
            &STANDARD_NO_PAD
                .decode(data)
                .map_err(|_| "host returned invalid Vault blob encoding".to_string())?,
        );
    }
    Ok(bytes)
}


fn load_attachment_library<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
) -> Result<AttachmentLibrary, String> {
    let Some(raw) = get_document(reader, writer, next, ATTACHMENT_LIBRARY_KEY)? else {
        return Ok(AttachmentLibrary::default());
    };
    let mut library: AttachmentLibrary =
        serde_json::from_str(&raw).map_err(|e| format!("attachment library is invalid: {e}"))?;
    library.version = 1;
    library.items.retain(|item| validate_attachment(item).is_ok());
    library.items.sort_by_key(|item| std::cmp::Reverse(item.created_at));
    library.items.dedup_by(|a, b| a.id == b.id);
    Ok(library)
}

fn save_attachment_library<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    library: &AttachmentLibrary,
) -> Result<(), String> {
    let raw = serde_json::to_string(library).map_err(|e| e.to_string())?;
    set_document(reader, writer, next, ATTACHMENT_LIBRARY_KEY, &raw)
}

fn add_library_attachment<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    attachment: Attachment,
) -> Result<Attachment, String> {
    validate_attachment(&attachment)?;
    let mut library = load_attachment_library(reader, writer, next)?;
    library.items.retain(|item| item.id != attachment.id);
    library.items.insert(0, attachment.clone());
    if let Err(error) = save_attachment_library(reader, writer, next, &library) {
        let _ = delete_attachment_blob(reader, writer, next, &attachment.blob_key);
        return Err(error);
    }
    Ok(attachment)
}

fn add_library_attachments<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    attachments: &[Attachment],
) -> Result<(), String> {
    for attachment in attachments {
        validate_attachment(attachment)?;
    }
    let mut library = load_attachment_library(reader, writer, next)?;
    for attachment in attachments.iter().rev() {
        library.items.retain(|item| item.id != attachment.id);
        library.items.insert(0, attachment.clone());
    }
    save_attachment_library(reader, writer, next, &library)
}

fn resolve_attachment_ids<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    ids: &[String],
) -> Result<Vec<Attachment>, String> {
    if ids.len() > MAX_ATTACHMENTS_PER_MESSAGE {
        return Err(format!(
            "a message can include at most {MAX_ATTACHMENTS_PER_MESSAGE} attachments"
        ));
    }
    let library = load_attachment_library(reader, writer, next)?;
    let mut result = Vec::new();
    let mut total = 0u64;
    for id in ids {
        if result.iter().any(|item: &Attachment| &item.id == id) {
            continue;
        }
        let attachment = library
            .items
            .iter()
            .find(|item| &item.id == id)
            .cloned()
            .ok_or_else(|| format!("saved attachment was not found: {id}"))?;
        validate_attachment(&attachment)?;
        total = total
            .checked_add(attachment.size)
            .ok_or_else(|| "attachment total size overflowed".to_string())?;
        if total > MAX_ATTACHMENT_TOTAL_BYTES {
            return Err(format!(
                "attachments exceed the current {} MiB per-message limit",
                MAX_ATTACHMENT_TOTAL_BYTES / 1024 / 1024
            ));
        }
        result.push(attachment);
    }
    Ok(result)
}

fn attachment_referenced<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    id: &str,
) -> Result<bool, String> {
    let catalog = load_catalog(reader, writer, next)?;
    for conversation_id in catalog.conversation_ids {
        if let Ok(conversation) = load_conversation(reader, writer, next, &conversation_id) {
            if conversation
                .messages
                .iter()
                .any(|message| message.attachment_ids.iter().any(|item| item == id))
            {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

fn load_settings<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
) -> Result<Settings, String> {
    let result = call_host(reader, writer, next, "storage.get", json!({"key":SETTINGS_KEY}))?;
    match result.get("value") {
        Some(Value::Null) | None => Ok(Settings::default()),
        Some(value) => serde_json::from_value(value.clone()).map_err(|e| e.to_string()),
    }
}

fn save_settings<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    settings: &Settings,
) -> Result<(), String> {
    call_host(
        reader,
        writer,
        next,
        "storage.set",
        json!({"key":SETTINGS_KEY,"value":settings}),
    )?;
    Ok(())
}

fn load_private_settings<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
) -> Result<PrivateSettings, String> {
    let Some(raw) = get_document(reader, writer, next, PRIVATE_SETTINGS_KEY)? else {
        return Ok(PrivateSettings::default());
    };
    let mut settings: PrivateSettings =
        serde_json::from_str(&raw).map_err(|e| format!("private settings are invalid: {e}"))?;
    if settings.version < 2 {
        let prior_default = "Be a warm and helpful AI companion.";
        if (settings.version == 0 && settings.user_instructions.trim().is_empty())
            || settings.user_instructions.trim() == prior_default
        {
            settings.user_instructions = default_user_instructions();
        }
        settings.version = 2;
        save_private_settings(reader, writer, next, &settings)?;
    }
    Ok(settings)
}

fn save_private_settings<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    settings: &PrivateSettings,
) -> Result<(), String> {
    let raw = serde_json::to_string(settings).map_err(|e| e.to_string())?;
    set_document(reader, writer, next, PRIVATE_SETTINGS_KEY, &raw)
}

fn load_catalog<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
) -> Result<Catalog, String> {
    let Some(raw) = get_document(reader, writer, next, CATALOG_KEY)? else {
        return Ok(Catalog::default());
    };
    let mut catalog: Catalog =
        serde_json::from_str(&raw).map_err(|e| format!("chat catalog is invalid: {e}"))?;
    catalog.version = 1;
    catalog.conversation_ids.retain(|id| valid_conversation_id(id));
    catalog.conversation_ids.sort();
    catalog.conversation_ids.dedup();
    Ok(catalog)
}

fn save_catalog<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    catalog: &Catalog,
) -> Result<(), String> {
    let raw = serde_json::to_string(catalog).map_err(|e| e.to_string())?;
    set_document(reader, writer, next, CATALOG_KEY, &raw)
}

fn conversation_key(id: &str) -> String {
    format!("chat/{id}")
}

fn valid_conversation_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn load_conversation<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    id: &str,
) -> Result<Conversation, String> {
    if !valid_conversation_id(id) {
        return Err("conversation id is invalid".to_string());
    }
    let raw = get_document(reader, writer, next, &conversation_key(id))?
        .ok_or_else(|| "conversation was not found".to_string())?;
    serde_json::from_str(&raw).map_err(|e| format!("conversation is invalid: {e}"))
}

fn conversation_document_set_frame_bytes(conversation: &Conversation) -> usize {
    let raw = match serde_json::to_string(conversation) {
        Ok(raw) => raw,
        Err(_) => return usize::MAX,
    };
    serialized_len(&PluginHostRequest {
        message_type: "plugin.request",
        // Use the largest request id so this estimate is conservative.
        request_id: u64::MAX,
        method: "vault.document.set",
        params: json!({
            "key":conversation_key(&conversation.id),
            "value":raw
        }),
    })
}

fn is_history_omission_message(message: &Message) -> bool {
    message.role == "assistant" && message.text == CONVERSATION_HISTORY_OMITTED_TEXT
}

fn history_omission_message(created_at: u64) -> Message {
    Message {
        role: "assistant".to_string(),
        text: CONVERSATION_HISTORY_OMITTED_TEXT.to_string(),
        provider_text: None,
        created_at,
        attachment_ids: Vec::new(),
        module_usage: Vec::new(),
        response_elapsed_ms: 0,
        debug_trace: Vec::new(),
        live_trace: Vec::new(),
    }
}

fn retain_recent_messages_to_fit<F>(
    conversation: &mut Conversation,
    max_bytes: usize,
    measure: F,
) -> Result<(), String>
where
    F: Fn(&Conversation) -> usize,
{
    if measure(conversation) <= max_bytes {
        return Ok(());
    }

    let had_omission_marker = conversation
        .messages
        .first()
        .map(is_history_omission_message)
        .unwrap_or(false);
    let source = if had_omission_marker {
        conversation.messages.iter().skip(1).cloned().collect::<Vec<_>>()
    } else {
        conversation.messages.clone()
    };
    if source.is_empty() {
        return Err("conversation cannot fit within the IPC limit without a latest message".to_string());
    }

    // Binary-search for the longest recent suffix that fits, rather than
    // repeatedly serializing an ever-growing conversation one message at a time.
    let mut low = 0usize;
    let mut high = source.len() - 1;
    let mut best: Option<Conversation> = None;
    while low <= high {
        let middle = low + (high - low) / 2;
        let mut candidate = conversation.clone();
        candidate.messages = source[middle..].to_vec();
        if had_omission_marker || middle > 0 {
            candidate.messages
                .insert(0, history_omission_message(candidate.created_at));
        }
        if measure(&candidate) <= max_bytes {
            best = Some(candidate);
            if middle == 0 {
                break;
            }
            high = middle - 1;
        } else {
            low = middle + 1;
        }
    }

    if let Some(candidate) = best {
        *conversation = candidate;
        Ok(())
    } else {
        Err("the latest conversation message exceeds the Marielle Chat IPC size limit".to_string())
    }
}

fn compact_conversation_for_storage(
    conversation: &Conversation,
) -> Result<Conversation, String> {
    let mut compact = conversation.clone();
    if conversation_document_set_frame_bytes(&compact) > MAX_FRAME_BYTES {
        // Older diagnostic traces are expendable before chat text is removed.
        for index in 0..compact.messages.len() {
            if !has_message_diagnostics(&compact.messages[index]) {
                continue;
            }
            strip_message_diagnostics_from_message(&mut compact.messages[index]);
            if conversation_document_set_frame_bytes(&compact) <= MAX_FRAME_BYTES {
                break;
            }
        }
        if conversation_document_set_frame_bytes(&compact) > MAX_FRAME_BYTES {
            if let Some(latest) = compact.messages.last_mut() {
                strip_message_diagnostics_from_message(latest);
            }
        }
        if conversation_document_set_frame_bytes(&compact) > MAX_FRAME_BYTES {
            retain_recent_messages_to_fit(
                &mut compact,
                MAX_FRAME_BYTES,
                conversation_document_set_frame_bytes,
            )?;
        }
    }
    if conversation_document_set_frame_bytes(&compact) > MAX_FRAME_BYTES {
        return Err("conversation could not be compacted within the Marielle Chat IPC frame limit".to_string());
    }
    Ok(compact)
}

fn save_conversation<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    conversation: &Conversation,
) -> Result<Conversation, String> {
    let stored = compact_conversation_for_storage(conversation)?;
    let raw = serde_json::to_string(&stored).map_err(|e| e.to_string())?;
    set_document(
        reader,
        writer,
        next,
        &conversation_key(&stored.id),
        &raw,
    )?;
    Ok(stored)
}

fn deferred_turn_key(id: &str) -> String {
    format!("{DEFERRED_TURN_KEY_PREFIX}{id}")
}

fn save_deferred_turn<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    state: &TurnState,
) -> Result<(), String> {
    let compact = deferred_state_for_storage(state);
    let raw = serde_json::to_string(&compact)
        .map_err(|error| format!("deferred turn state is invalid: {error}"))?;
    set_document(
        reader,
        writer,
        next,
        &deferred_turn_key(&state.pending.id),
        &raw,
    )
}

fn load_deferred_turn<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    conversation_id: &str,
) -> Result<TurnState, String> {
    if !valid_conversation_id(conversation_id) {
        return Err("conversation id is invalid".to_string());
    }
    let raw = get_document(
        reader,
        writer,
        next,
        &deferred_turn_key(conversation_id),
    )?
    .ok_or_else(|| "no deferred Marielle turn is waiting for this conversation".to_string())?;
    let mut state: TurnState = serde_json::from_str(&raw)
        .map_err(|error| format!("deferred turn state is invalid: {error}"))?;
    if state.version != 1 || state.pending.id != conversation_id {
        return Err("deferred turn state is incompatible".to_string());
    }
    let current_user = state.pending.messages.last().cloned();
    let mut pending = load_conversation(reader, writer, next, conversation_id)?;
    if let Some(message) = current_user {
        let already_present = pending.messages.iter().any(|existing| {
            existing.role == message.role
                && existing.created_at == message.created_at
                && existing.text == message.text
        });
        if !already_present {
            pending.messages.push(message);
        }
    }
    pending.updated_at = state.pending.updated_at.max(pending.updated_at);
    state.pending = pending;
    Ok(state)
}

fn delete_deferred_turn<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    conversation_id: &str,
) -> Result<bool, String> {
    delete_document(
        reader,
        writer,
        next,
        &deferred_turn_key(conversation_id),
    )
}

fn conversation_summary(conversation: &Conversation) -> Value {
    json!({
        "id":conversation.id,
        "title":conversation.title,
        "createdAt":conversation.created_at,
        "updatedAt":conversation.updated_at,
        "messageCount":conversation.messages.len()
    })
}

fn list_conversations<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
) -> Result<Vec<Value>, String> {
    let catalog = load_catalog(reader, writer, next)?;
    let mut result = Vec::new();
    for id in catalog.conversation_ids {
        if let Ok(conversation) = load_conversation(reader, writer, next, &id) {
            result.push(conversation_summary(&conversation));
        }
    }
    result.sort_by_key(|item| std::cmp::Reverse(item["updatedAt"].as_u64().unwrap_or(0)));
    Ok(result)
}

fn new_conversation<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
) -> Result<Conversation, String> {
    let stamp = now_ms();
    let id = format!("chat-{}-{}", stamp, std::process::id());
    let conversation = Conversation {
        version: 1,
        id: id.clone(),
        title: "New chat".to_string(),
        created_at: stamp,
        updated_at: stamp,
        messages: Vec::new(),
    };
    save_conversation(reader, writer, next, &conversation)?;
    let mut catalog = load_catalog(reader, writer, next)?;
    if !catalog.conversation_ids.iter().any(|item| item == &id) {
        catalog.conversation_ids.push(id);
        save_catalog(reader, writer, next, &catalog)?;
    }
    Ok(conversation)
}

fn title_from_message(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        return "New chat".to_string();
    }
    let mut title = line.chars().take(52).collect::<String>();
    if line.chars().count() > 52 {
        title.push('…');
    }
    title
}

fn load_module_settings<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
) -> Result<ModuleSettingsState, String> {
    let result = call_host(
        reader,
        writer,
        next,
        "storage.get",
        json!({"key":MODULE_SETTINGS_KEY}),
    )?;
    let mut settings = match result.get("value") {
        Some(Value::Null) | None => ModuleSettingsState::default(),
        Some(value) => serde_json::from_value(value.clone())
            .map_err(|e| format!("module settings are invalid: {e}"))?,
    };
    settings.version = 1;
    settings.enabled_ids.retain(|id| {
        !id.is_empty()
            && id.len() <= 96
            && id.bytes().all(|b| {
                b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')
            })
    });
    settings.enabled_ids.sort();
    settings.enabled_ids.dedup();
    Ok(settings)
}

fn save_module_settings<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    settings: &ModuleSettingsState,
) -> Result<(), String> {
    call_host(
        reader,
        writer,
        next,
        "storage.set",
        json!({"key":MODULE_SETTINGS_KEY,"value":settings}),
    )?;
    Ok(())
}

fn module_infos<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
) -> Result<Vec<modules::ModuleInfo>, String> {
    let settings = load_module_settings(reader, writer, next)?;
    let enabled = settings.enabled_ids.into_iter().collect::<HashSet<_>>();
    modules::list_modules(&enabled)
}

fn enabled_modules<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
) -> Result<Vec<modules::InstalledModule>, String> {
    let settings = load_module_settings(reader, writer, next)?;
    let mut result = Vec::new();
    for id in settings.enabled_ids {
        result.push(modules::load_module(&id).map_err(|error| {
            format!("enabled module {id} could not be loaded: {error}")
        })?);
    }
    Ok(result)
}

fn conversation_for_ui(conversation: &Conversation) -> Result<Value, String> {
    let mut compact = conversation.clone();
    for message in &mut compact.messages {
        message.provider_text = None;
    }

    if serialized_len(&compact) > MAX_UI_CONVERSATION_BYTES {
        for index in 0..compact.messages.len() {
            if !has_message_diagnostics(&compact.messages[index]) {
                continue;
            }
            strip_message_diagnostics_from_message(&mut compact.messages[index]);
            if serialized_len(&compact) <= MAX_UI_CONVERSATION_BYTES {
                break;
            }
        }
    }

    if serialized_len(&compact) > MAX_UI_CONVERSATION_BYTES {
        retain_recent_messages_to_fit(
            &mut compact,
            MAX_UI_CONVERSATION_BYTES,
            serialized_len,
        )?;
    }
    if serialized_len(&compact) > MAX_UI_CONVERSATION_BYTES {
        return Err("conversation could not be compacted within the Marielle Chat UI size limit".to_string());
    }

    serde_json::to_value(compact).map_err(|e| e.to_string())
}

fn apply_before_send_modules<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    enabled: &[modules::InstalledModule],
    conversation_id: &str,
    original_text: &str,
    attachment_ids: &[String],
) -> Result<String, String> {
    let mut effective = original_text.to_string();
    for module in enabled {
        if !modules::has_permission(module, "messages.inspect") {
            continue;
        }

        let mut job_result: Option<Value> = None;
        loop {
            let mut params = json!({
                "conversationId":conversation_id,
                "text":effective,
                "attachmentIds":attachment_ids
            });
            if let Some(result) = job_result.take() {
                params["jobResult"] = result;
            }

            let result = modules::call_module(
                module,
                "messages.before_send",
                params,
            )?;

            if let Some(job_request) = result.get("jobRequest") {
                let result = execute_module_job(
                    reader,
                    writer,
                    next,
                    module,
                    job_request,
                )?;
                job_result = Some(result);
                continue;
            }

            if let Some(replacement) = result.get("text").and_then(Value::as_str) {
                if replacement != effective {
                    if !modules::has_permission(module, "messages.transform") {
                        return Err(format!(
                            "module {} attempted to transform a message without messages.transform",
                            module.manifest.id
                        ));
                    }
                    if replacement.chars().count() > modules::MAX_MODULE_HOOK_TEXT_CHARS {
                        return Err(format!(
                            "module {} returned an oversized transformed message",
                            module.manifest.id
                        ));
                    }
                    effective = replacement.to_string();
                }
            }

            break;
        }
    }
    Ok(effective)
}

fn apply_response_modules(
    enabled: &[modules::InstalledModule],
    conversation_id: &str,
    assistant_text: &str,
) -> Result<Option<ModuleIntercept>, String> {
    for module in enabled {
        if !modules::has_permission(module, "responses.intercept") {
            continue;
        }
        let hook_started = Instant::now();
        let result = modules::call_module(
            module,
            "responses.before_commit",
            json!({
                "conversationId":conversation_id,
                "text":assistant_text
            }),
        )?;
        let hook_elapsed_ms = hook_started.elapsed().as_millis() as u64;
        if result.get("suppress").and_then(Value::as_bool).unwrap_or(false) {
            if !modules::has_permission(module, "provider.continue") {
                return Err(format!(
                    "module {} attempted to suppress a provider response without provider.continue",
                    module.manifest.id
                ));
            }
            let continuation_text = result
                .get("continuationText")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_string);
            if continuation_text
                .as_ref()
                .is_some_and(|value| value.chars().count() > modules::MAX_MODULE_HOOK_TEXT_CHARS)
            {
                return Err(format!(
                    "module {} returned an oversized provider continuation",
                    module.manifest.id
                ));
            }
            let job_request = result.get("jobRequest").cloned();
            if continuation_text.is_some() == job_request.is_some() {
                return Err(format!(
                    "module {} must return exactly one of continuationText or jobRequest when suppressing",
                    module.manifest.id
                ));
            }
            return Ok(Some(ModuleIntercept {
                module: module.clone(),
                continuation_text,
                job_request,
                hook_elapsed_ms,
            }));
        }
    }
    Ok(None)
}

const MAX_JOB_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_HTTP_BODY_BYTES: usize = 1024 * 1024;
const MAX_MEMORY_KEYS: usize = 256;
const MAX_MEMORY_VALUE_CHARS: usize = 64 * 1024;
const MAX_MEMORY_HISTORY_ENTRIES: usize = 50;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModuleMemoryHistoryEntry {
    version_id: String,
    replaced_at: u64,
}

fn read_limited<R: Read>(mut reader: R, limit: usize) -> Result<(Vec<u8>, bool), String> {
    let mut bytes = Vec::with_capacity(limit.min(64 * 1024));
    let mut buffer = [0u8; 8 * 1024];
    let mut truncated = false;

    // Keep draining after the retention limit. Stopping early can fill a
    // child's stdout/stderr pipe and block an otherwise healthy shell job.
    loop {
        let count = match reader.read(&mut buffer) {
            Ok(count) => count,
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            Err(error) => return Err(error.to_string()),
        };
        if count == 0 {
            break;
        }

        let available = limit.saturating_sub(bytes.len());
        let retained = available.min(count);
        bytes.extend_from_slice(&buffer[..retained]);
        if retained < count {
            truncated = true;
        }
    }

    Ok((bytes, truncated))
}

const MAX_MODULE_SHELL_COMMAND_CHARS: usize = 64_000;

fn terminate_shell_process_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        let pid = child.id().to_string();
        let terminated = Command::new("taskkill.exe")
            .args(["/PID", pid.as_str(), "/T", "/F"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if !terminated {
            let _ = child.kill();
        }
    }

    #[cfg(unix)]
    {
        // shell_job_with_timeout starts the shell in a private process group,
        // so descendants are stopped too and cannot keep the output pipes open.
        let process_group = format!("-{}", child.id());
        let terminated = Command::new("kill")
            .args(["-KILL", process_group.as_str()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false);
        if !terminated {
            let _ = child.kill();
        }
    }

    #[cfg(not(any(windows, unix)))]
    {
        let _ = child.kill();
    }
}

fn shell_job(command: &str) -> Result<Value, String> {
    shell_job_with_timeout(command, Duration::from_secs(30))
}

fn shell_job_with_timeout(command: &str, timeout: Duration) -> Result<Value, String> {
    let command = command.trim();
    if command.is_empty() || command.chars().count() > MAX_MODULE_SHELL_COMMAND_CHARS {
        return Err("module shell command is empty or too long".to_string());
    }

    #[cfg(windows)]
    let mut shell_command = Command::new("powershell.exe");
    #[cfg(windows)]
    shell_command.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", command]);

    #[cfg(not(windows))]
    let mut shell_command = Command::new("/bin/sh");
    #[cfg(not(windows))]
    shell_command.args(["-c", command]);

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        shell_command.process_group(0);
    }

    let mut child = shell_command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            #[cfg(windows)]
            let shell = "PowerShell";
            #[cfg(not(windows))]
            let shell = "shell";
            format!("cannot start {shell} job: {error}")
        })?;

    #[cfg(windows)]
    let (shell_name, platform_name) = ("powershell.exe", "windows");
    #[cfg(not(windows))]
    let (shell_name, platform_name) = ("/bin/sh", "unix");

    let stdout = child.stdout.take().ok_or_else(|| "shell stdout is unavailable".to_string())?;
    let stderr = child.stderr.take().ok_or_else(|| "shell stderr is unavailable".to_string())?;
    let out_thread = thread::spawn(move || read_limited(stdout, MAX_JOB_OUTPUT_BYTES));
    let err_thread = thread::spawn(move || read_limited(stderr, MAX_JOB_OUTPUT_BYTES));

    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child
            .try_wait()
            .map_err(|error| format!("cannot poll shell job: {error}"))?
        {
            break status;
        }
        if Instant::now() >= deadline {
            terminate_shell_process_tree(&mut child);
            let _ = child.wait();
            let (stdout, stdout_truncated) = match out_thread.join() {
                Ok(Ok(output)) => output,
                _ => (Vec::new(), false),
            };
            let (stderr, stderr_truncated) = match err_thread.join() {
                Ok(Ok(output)) => output,
                _ => (Vec::new(), false),
            };
            let timeout_label = if timeout.subsec_nanos() == 0 {
                format!("{} second", timeout.as_secs())
            } else {
                format!("{timeout:?}")
            };
            return Err(format!(
                "module shell job exceeded the {timeout_label} timeout (stdout captured: {} bytes{}; stderr captured: {} bytes{})",
                stdout.len(),
                if stdout_truncated { ", truncated" } else { "" },
                stderr.len(),
                if stderr_truncated { ", truncated" } else { "" }
            ));
        }
        thread::sleep(Duration::from_millis(50));
    };

    let (stdout, stdout_truncated) = out_thread
        .join()
        .map_err(|_| "shell stdout reader failed".to_string())??;
    let (stderr, stderr_truncated) = err_thread
        .join()
        .map_err(|_| "shell stderr reader failed".to_string())??;

    Ok(json!({
        "kind":"shell",
        "shell":shell_name,
        "platform":platform_name,
        "exitCode":status.code(),
        "success":status.success(),
        "stdout":String::from_utf8_lossy(&stdout),
        "stderr":String::from_utf8_lossy(&stderr),
        "stdoutTruncated":stdout_truncated,
        "stderrTruncated":stderr_truncated
    }))
}

fn http_job(url: &str) -> Result<Value, String> {
    let parsed = reqwest::Url::parse(url.trim())
        .map_err(|error| format!("module HTTP URL is invalid: {error}"))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err("module HTTP job supports only http and https URLs".to_string());
    }
    let client = Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::limited(5))
        .user_agent("RemoteHand-Marielle-ModuleHost/0.2.0")
        .build()
        .map_err(|error| error.to_string())?;
    let mut response = client
        .get(parsed)
        .send()
        .map_err(|error| format!("module HTTP request failed: {error}"))?;
    let status = response.status();
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    let (body, truncated) = read_limited(&mut response, MAX_HTTP_BODY_BYTES)?;
    Ok(json!({
        "kind":"http",
        "status":status.as_u16(),
        "success":status.is_success(),
        "contentType":content_type,
        "body":String::from_utf8_lossy(&body),
        "truncated":truncated
    }))
}

fn valid_memory_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 128
        && key.bytes().all(|b| {
            b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_')
        })
}

fn module_memory_index_key(module_id: &str) -> String {
    format!("module/{module_id}/memory-index")
}

fn module_memory_value_key(module_id: &str, key: &str) -> String {
    format!("module/{module_id}/memory/{key}")
}

fn module_memory_history_index_key(module_id: &str, key: &str) -> String {
    format!("module/{module_id}/memory-history-index/{key}")
}

fn module_memory_history_value_key(module_id: &str, key: &str, version_id: &str) -> String {
    format!("module/{module_id}/memory-history/{key}/{version_id}")
}

fn load_module_memory_history<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    module_id: &str,
    key: &str,
) -> Result<Vec<ModuleMemoryHistoryEntry>, String> {
    let Some(raw) = get_document(
        reader,
        writer,
        next,
        &module_memory_history_index_key(module_id, key),
    )? else {
        return Ok(Vec::new());
    };
    let mut entries: Vec<ModuleMemoryHistoryEntry> = serde_json::from_str(&raw)
        .map_err(|error| format!("module memory history index is invalid: {error}"))?;
    entries.sort_by_key(|entry| entry.replaced_at);
    if entries.len() > MAX_MEMORY_HISTORY_ENTRIES {
        let remove = entries.len() - MAX_MEMORY_HISTORY_ENTRIES;
        entries.drain(0..remove);
    }
    Ok(entries)
}

fn save_module_memory_history<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    module_id: &str,
    key: &str,
    entries: &[ModuleMemoryHistoryEntry],
) -> Result<(), String> {
    let raw = serde_json::to_string(entries).map_err(|error| error.to_string())?;
    set_document(
        reader,
        writer,
        next,
        &module_memory_history_index_key(module_id, key),
        &raw,
    )
}

fn load_module_memory_index<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    module_id: &str,
) -> Result<Vec<String>, String> {
    let Some(raw) = get_document(reader, writer, next, &module_memory_index_key(module_id))? else {
        return Ok(Vec::new());
    };
    let mut keys: Vec<String> =
        serde_json::from_str(&raw).map_err(|error| format!("module memory index is invalid: {error}"))?;
    keys.retain(|key| valid_memory_key(key));
    keys.sort();
    keys.dedup();
    if keys.len() > MAX_MEMORY_KEYS {
        keys.truncate(MAX_MEMORY_KEYS);
    }
    Ok(keys)
}

fn save_module_memory_index<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    module_id: &str,
    keys: &[String],
) -> Result<(), String> {
    let raw = serde_json::to_string(keys).map_err(|error| error.to_string())?;
    set_document(reader, writer, next, &module_memory_index_key(module_id), &raw)
}

fn module_memory_job<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    module: &modules::InstalledModule,
    request: &Value,
) -> Result<Value, String> {
    request_vault_access(reader, writer, next)?;
    let operation = request
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or("");
    match operation {
        "save" => {
            if !modules::has_permission(module, "memory.write") {
                return Err(format!(
                    "module {} does not have memory.write",
                    module.manifest.id
                ));
            }
            let key = request.get("key").and_then(Value::as_str).unwrap_or("");
            let value = request.get("value").and_then(Value::as_str).unwrap_or("");
            if !valid_memory_key(key) {
                return Err("module memory key is invalid".to_string());
            }
            if value.chars().count() > MAX_MEMORY_VALUE_CHARS {
                return Err("module memory value is too long".to_string());
            }
            let mut keys = load_module_memory_index(reader, writer, next, &module.manifest.id)?;
            if !keys.iter().any(|item| item == key) {
                if keys.len() >= MAX_MEMORY_KEYS {
                    return Err("module memory key limit reached".to_string());
                }
                keys.push(key.to_string());
                keys.sort();
            }

            let value_key = module_memory_value_key(&module.manifest.id, key);
            let previous = get_document(reader, writer, next, &value_key)?;
            let changed = previous.as_deref().is_some_and(|old| old != value);
            if let Some(previous_value) = previous.as_deref().filter(|old| *old != value) {
                let replaced_at = now_ms();
                let mut history =
                    load_module_memory_history(reader, writer, next, &module.manifest.id, key)?;
                let version_id = if history.len() >= MAX_MEMORY_HISTORY_ENTRIES {
                    history.remove(0).version_id
                } else {
                    format!("{replaced_at}-{}", history.len())
                };
                set_document(
                    reader,
                    writer,
                    next,
                    &module_memory_history_value_key(
                        &module.manifest.id,
                        key,
                        &version_id,
                    ),
                    previous_value,
                )?;
                history.push(ModuleMemoryHistoryEntry {
                    version_id,
                    replaced_at,
                });
                save_module_memory_history(
                    reader,
                    writer,
                    next,
                    &module.manifest.id,
                    key,
                    &history,
                )?;
            }

            set_document(reader, writer, next, &value_key, value)?;
            save_module_memory_index(reader, writer, next, &module.manifest.id, &keys)?;
            Ok(json!({
                "kind":"memory",
                "operation":"save",
                "key":key,
                "saved":true,
                "changed":changed
            }))
        }
        "get" => {
            if !modules::has_permission(module, "memory.read") {
                return Err(format!(
                    "module {} does not have memory.read",
                    module.manifest.id
                ));
            }
            let key = request.get("key").and_then(Value::as_str).unwrap_or("");
            if !valid_memory_key(key) {
                return Err("module memory key is invalid".to_string());
            }
            let value = get_document(
                reader,
                writer,
                next,
                &module_memory_value_key(&module.manifest.id, key),
            )?;
            Ok(json!({"kind":"memory","operation":"get","key":key,"value":value}))
        }
        "search" => {
            if !modules::has_permission(module, "memory.read") {
                return Err(format!(
                    "module {} does not have memory.read",
                    module.manifest.id
                ));
            }
            let query = request
                .get("query")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            if query.is_empty() || query.chars().count() > 512 {
                return Err("module memory search query is invalid".to_string());
            }
            let keys = load_module_memory_index(reader, writer, next, &module.manifest.id)?;
            let mut matches = Vec::new();
            for key in keys {
                let value = get_document(
                    reader,
                    writer,
                    next,
                    &module_memory_value_key(&module.manifest.id, &key),
                )?
                .unwrap_or_default();
                if key.to_ascii_lowercase().contains(&query)
                    || value.to_ascii_lowercase().contains(&query)
                {
                    matches.push(json!({"key":key,"value":value}));
                    if matches.len() >= 20 {
                        break;
                    }
                }
            }
            Ok(json!({"kind":"memory","operation":"search","matches":matches}))
        }
        "history" => {
            if !modules::has_permission(module, "memory.read") {
                return Err(format!(
                    "module {} does not have memory.read",
                    module.manifest.id
                ));
            }
            let key = request.get("key").and_then(Value::as_str).unwrap_or("");
            if !valid_memory_key(key) {
                return Err("module memory key is invalid".to_string());
            }
            let current = get_document(
                reader,
                writer,
                next,
                &module_memory_value_key(&module.manifest.id, key),
            )?;
            let history =
                load_module_memory_history(reader, writer, next, &module.manifest.id, key)?;
            let mut prior = Vec::with_capacity(history.len());
            for entry in history.iter().rev() {
                let value = get_document(
                    reader,
                    writer,
                    next,
                    &module_memory_history_value_key(
                        &module.manifest.id,
                        key,
                        &entry.version_id,
                    ),
                )?;
                if let Some(value) = value {
                    prior.push(json!({
                        "value":value,
                        "replacedAt":entry.replaced_at
                    }));
                }
            }
            Ok(json!({
                "kind":"memory",
                "operation":"history",
                "key":key,
                "current":current,
                "history":prior
            }))
        }
        _ => Err("unsupported module memory operation".to_string()),
    }
}

fn module_file_path(request: &Value) -> Result<PathBuf, String> {
    let raw = request
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim();
    if raw.is_empty() || raw.chars().count() > MAX_MODULE_FILE_PATH_CHARS || raw.contains('\0') {
        return Err("module file path is invalid".to_string());
    }
    Ok(PathBuf::from(raw))
}

fn require_module_file_permission(
    module: &modules::InstalledModule,
    permission: &str,
) -> Result<(), String> {
    if modules::has_permission(module, permission) {
        Ok(())
    } else {
        Err(format!(
            "module {} does not have {}",
            module.manifest.id, permission
        ))
    }
}

fn module_file_job(
    module: &modules::InstalledModule,
    request: &Value,
) -> Result<Value, String> {
    let operation = request
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or("");
    let path = module_file_path(request)?;

    match operation {
        "exists" => {
            require_module_file_permission(module, "files.read")?;
            match fs::metadata(&path) {
                Ok(metadata) => {
                    let file_type = if metadata.is_file() {
                        "file"
                    } else if metadata.is_dir() {
                        "directory"
                    } else {
                        "other"
                    };
                    Ok(json!({
                        "kind":"file",
                        "operation":"exists",
                        "path":path.to_string_lossy(),
                        "exists":true,
                        "fileType":file_type,
                        "bytes":metadata.len()
                    }))
                }
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(json!({
                    "kind":"file",
                    "operation":"exists",
                    "path":path.to_string_lossy(),
                    "exists":false
                })),
                Err(error) => Err(format!("cannot inspect module file {}: {error}", path.display())),
            }
        }
        "list" => {
            require_module_file_permission(module, "files.read")?;
            let mut entries = Vec::new();
            let mut truncated = false;
            let read_dir = match fs::read_dir(&path) {
                Ok(read_dir) => read_dir,
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    return Ok(json!({
                        "kind":"file",
                        "operation":"list",
                        "path":path.to_string_lossy(),
                        "success":false,
                        "errorKind":"notFound",
                        "message":"directory does not exist"
                    }))
                }
                Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                    return Ok(json!({
                        "kind":"file",
                        "operation":"list",
                        "path":path.to_string_lossy(),
                        "success":false,
                        "errorKind":"permissionDenied",
                        "message":error.to_string()
                    }))
                }
                Err(error) => {
                    return Err(format!(
                        "cannot list module file directory {}: {error}",
                        path.display()
                    ))
                }
            };
            for entry in read_dir
            {
                if entries.len() >= MAX_MODULE_FILE_LIST_ENTRIES {
                    truncated = true;
                    break;
                }
                let entry = entry.map_err(|error| format!("cannot read module directory entry: {error}"))?;
                let metadata = entry
                    .metadata()
                    .map_err(|error| format!("cannot inspect module directory entry: {error}"))?;
                let kind = if metadata.is_file() {
                    "file"
                } else if metadata.is_dir() {
                    "directory"
                } else {
                    "other"
                };
                entries.push(json!({
                    "name":entry.file_name().to_string_lossy(),
                    "kind":kind,
                    "bytes":metadata.len()
                }));
            }
            Ok(json!({
                "kind":"file",
                "operation":"list",
                "path":path.to_string_lossy(),
                "entries":entries,
                "truncated":truncated
            }))
        }
        "read" => {
            require_module_file_permission(module, "files.read")?;
            let metadata = match fs::metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    return Ok(json!({
                        "kind":"file",
                        "operation":"read",
                        "path":path.to_string_lossy(),
                        "success":false,
                        "errorKind":"notFound",
                        "message":"file does not exist"
                    }))
                }
                Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                    return Ok(json!({
                        "kind":"file",
                        "operation":"read",
                        "path":path.to_string_lossy(),
                        "success":false,
                        "errorKind":"permissionDenied",
                        "message":error.to_string()
                    }))
                }
                Err(error) => {
                    return Err(format!("cannot inspect module file {}: {error}", path.display()))
                }
            };
            if !metadata.is_file() {
                return Ok(json!({
                    "kind":"file",
                    "operation":"read",
                    "path":path.to_string_lossy(),
                    "success":false,
                    "errorKind":"notFile",
                    "message":"path is not a regular file"
                }));
            }
            if metadata.len() > MAX_MODULE_FILE_TOTAL_BYTES {
                return Err("module file exceeds the readable size limit".to_string());
            }
            let content = fs::read_to_string(&path)
                .map_err(|error| format!("cannot read UTF-8 module file {}: {error}", path.display()))?;
            if content.chars().count() > MAX_MODULE_FILE_TEXT_CHARS {
                return Err("module file text exceeds the read contract".to_string());
            }
            Ok(json!({
                "kind":"file",
                "operation":"read",
                "path":path.to_string_lossy(),
                "content":content,
                "bytes":metadata.len()
            }))
        }
        "mkdir" => {
            require_module_file_permission(module, "files.write")?;
            fs::create_dir_all(&path)
                .map_err(|error| format!("cannot create module directory {}: {error}", path.display()))?;
            let metadata = fs::metadata(&path)
                .map_err(|error| format!("cannot verify module directory {}: {error}", path.display()))?;
            if !metadata.is_dir() {
                return Err("module directory creation could not be verified".to_string());
            }
            Ok(json!({
                "kind":"file",
                "operation":"mkdir",
                "path":path.to_string_lossy(),
                "success":true,
                "verified":true
            }))
        }
        "write" | "append" => {
            require_module_file_permission(module, "files.write")?;
            let content = request.get("content").and_then(Value::as_str).unwrap_or("");
            if content.chars().count() > MAX_MODULE_FILE_TEXT_CHARS
                || content.len() as u64 > MAX_MODULE_FILE_TOTAL_BYTES
            {
                return Err("module file content exceeds the write contract".to_string());
            }
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent).map_err(|error| {
                        format!("cannot create module file parent {}: {error}", parent.display())
                    })?;
                }
            }
            if operation == "write" {
                fs::write(&path, content.as_bytes())
                    .map_err(|error| format!("cannot write module file {}: {error}", path.display()))?;
            } else {
                let existing = fs::metadata(&path).map(|value| value.len()).unwrap_or(0);
                let final_len = existing.saturating_add(content.len() as u64);
                if final_len > MAX_MODULE_FILE_TOTAL_BYTES {
                    return Err("module file append would exceed the file size limit".to_string());
                }
                let mut file = OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&path)
                    .map_err(|error| format!("cannot append module file {}: {error}", path.display()))?;
                file.write_all(content.as_bytes())
                    .map_err(|error| format!("cannot append module file {}: {error}", path.display()))?;
                file.flush()
                    .map_err(|error| format!("cannot flush module file {}: {error}", path.display()))?;
            }
            let metadata = fs::metadata(&path)
                .map_err(|error| format!("cannot verify module file {}: {error}", path.display()))?;
            if !metadata.is_file() || metadata.len() > MAX_MODULE_FILE_TOTAL_BYTES {
                return Err("module file write verification failed".to_string());
            }
            Ok(json!({
                "kind":"file",
                "operation":operation,
                "path":path.to_string_lossy(),
                "success":true,
                "verified":true,
                "bytes":metadata.len()
            }))
        }
        "patch" => {
            require_module_file_permission(module, "files.read")?;
            require_module_file_permission(module, "files.write")?;
            let old = request.get("old").and_then(Value::as_str).unwrap_or("");
            let new = request.get("new").and_then(Value::as_str).unwrap_or("");
            let replace_all = request.get("all").and_then(Value::as_bool).unwrap_or(false);
            if old.is_empty() {
                return Ok(json!({
                    "kind":"file",
                    "operation":"patch",
                    "path":path.to_string_lossy(),
                    "success":false,
                    "errorKind":"invalidRequest",
                    "message":"patch requires non-empty old text"
                }));
            }
            if old.chars().count() > MAX_MODULE_FILE_TEXT_CHARS
                || new.chars().count() > MAX_MODULE_FILE_TEXT_CHARS
            {
                return Err("module file patch text exceeds the patch contract".to_string());
            }
            let metadata = match fs::metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    return Ok(json!({
                        "kind":"file",
                        "operation":"patch",
                        "path":path.to_string_lossy(),
                        "success":false,
                        "errorKind":"notFound",
                        "message":"file does not exist"
                    }))
                }
                Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                    return Ok(json!({
                        "kind":"file",
                        "operation":"patch",
                        "path":path.to_string_lossy(),
                        "success":false,
                        "errorKind":"permissionDenied",
                        "message":error.to_string()
                    }))
                }
                Err(error) => {
                    return Err(format!("cannot inspect module file {}: {error}", path.display()))
                }
            };
            if !metadata.is_file() {
                return Ok(json!({
                    "kind":"file",
                    "operation":"patch",
                    "path":path.to_string_lossy(),
                    "success":false,
                    "errorKind":"notFile",
                    "message":"path is not a regular file"
                }));
            }
            if metadata.len() > MAX_MODULE_FILE_TOTAL_BYTES {
                return Ok(json!({
                    "kind":"file",
                    "operation":"patch",
                    "path":path.to_string_lossy(),
                    "success":false,
                    "errorKind":"tooLarge",
                    "message":"file exceeds the patch size limit"
                }));
            }
            let current = match fs::read_to_string(&path) {
                Ok(current) => current,
                Err(error) if error.kind() == ErrorKind::PermissionDenied => {
                    return Ok(json!({
                        "kind":"file",
                        "operation":"patch",
                        "path":path.to_string_lossy(),
                        "success":false,
                        "errorKind":"permissionDenied",
                        "message":error.to_string()
                    }))
                }
                Err(error) if error.kind() == ErrorKind::InvalidData => {
                    return Ok(json!({
                        "kind":"file",
                        "operation":"patch",
                        "path":path.to_string_lossy(),
                        "success":false,
                        "errorKind":"invalidUtf8",
                        "message":"file is not valid UTF-8 text"
                    }))
                }
                Err(error) => {
                    return Err(format!("cannot read UTF-8 module file {}: {error}", path.display()))
                }
            };
            let matches = current.matches(old).count();
            if matches == 0 {
                return Ok(json!({
                    "kind":"file",
                    "operation":"patch",
                    "path":path.to_string_lossy(),
                    "success":false,
                    "errorKind":"targetNotFound",
                    "message":"patch target text was not found"
                }));
            }
            let replacements = if replace_all { matches } else { 1 };
            let updated = if replace_all {
                current.replace(old, new)
            } else {
                current.replacen(old, new, 1)
            };
            if updated.len() as u64 > MAX_MODULE_FILE_TOTAL_BYTES {
                return Err("module file patch would exceed the file size limit".to_string());
            }
            fs::write(&path, updated.as_bytes())
                .map_err(|error| format!("cannot patch module file {}: {error}", path.display()))?;
            let verify = fs::read_to_string(&path)
                .map_err(|error| format!("cannot verify patched module file {}: {error}", path.display()))?;
            if verify != updated {
                return Err("module file patch verification failed".to_string());
            }
            Ok(json!({
                "kind":"file",
                "operation":"patch",
                "path":path.to_string_lossy(),
                "success":true,
                "verified":true,
                "replacements":replacements,
                "bytes":updated.len()
            }))
        }
        _ => Err("unsupported module file operation".to_string()),
    }
}

fn execute_module_job<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    module: &modules::InstalledModule,
    request: &Value,
) -> Result<Value, String> {
    if !modules::has_permission(module, "jobs.execute") {
        return Err(format!(
            "module {} does not have jobs.execute",
            module.manifest.id
        ));
    }
    let kind = request.get("kind").and_then(Value::as_str).unwrap_or("");
    match kind {
        "shell" => {
            let command = request.get("command").and_then(Value::as_str).unwrap_or("");
            shell_job(command)
        }
        "date" => {
            let now = chrono::Local::now();
            Ok(json!({"kind":"date","date":now.format("%Y-%m-%d").to_string()}))
        }
        "time" => {
            let now = chrono::Local::now();
            Ok(json!({
                "kind":"time",
                "time":now.format("%H:%M:%S").to_string(),
                "offset":now.format("%:z").to_string()
            }))
        }
        "http" => {
            if !modules::has_permission(module, "network.fetch") {
                return Err(format!(
                    "module {} does not have network.fetch",
                    module.manifest.id
                ));
            }
            let url = request.get("url").and_then(Value::as_str).unwrap_or("");
            http_job(url)
        }
        "memory" => module_memory_job(reader, writer, next, module, request),
        "file" => module_file_job(module, request),
        _ => Err("unsupported Marielle module job kind".to_string()),
    }
}

fn module_activity_kind(request: Option<&Value>) -> &'static str {
    match request
        .and_then(|value| value.get("kind"))
        .and_then(Value::as_str)
    {
        Some("memory") => "memory",
        Some("file") => "file",
        Some("shell") => "shell",
        Some("http") => "network",
        Some("date") | Some("time") => "local",
        _ => "module",
    }
}

fn module_activity_label(module_id: &str, request: Option<&Value>) -> String {
    if module_id != "chat2hand" {
        return module_activity_kind(request).to_string();
    }

    // Prefer Chat2Hand's explicit, allowlisted trace metadata, while retaining
    // the legacy kind/operation fallback for v0.2.2 and older module packages.
    if let Some(label) = request
        .and_then(|value| value.get("traceLabel"))
        .and_then(Value::as_str)
        .filter(|label| {
            matches!(
                *label,
                "!job shell"
                    | "!job date"
                    | "!job time"
                    | "!job file"
                    | "!job file exists"
                    | "!job file list"
                    | "!job file read"
                    | "!job file mkdir"
                    | "!job file write"
                    | "!job file append"
                    | "!job file patch"
                    | "!job memory"
                    | "!job memory save"
                    | "!job memory get"
                    | "!job memory search"
                    | "!job memory history"
            )
        })
    {
        return label.to_string();
    }

    match request
        .and_then(|value| value.get("kind"))
        .and_then(Value::as_str)
    {
        Some("shell") => "!job shell".to_string(),
        Some("file") => {
            let operation = request
                .and_then(|value| value.get("operation"))
                .and_then(Value::as_str);
            match operation {
                Some(value)
                    if matches!(
                        value,
                        "exists" | "list" | "read" | "mkdir" | "write" | "append" | "patch"
                    ) =>
                {
                    format!("!job file {value}")
                }
                _ => "!job file".to_string(),
            }
        }
        Some("memory") => {
            let operation = request
                .and_then(|value| value.get("operation"))
                .and_then(Value::as_str);
            match operation {
                Some(value) if matches!(value, "save" | "get" | "search" | "history") => {
                    format!("!job memory {value}")
                }
                _ => "!job memory".to_string(),
            }
        }
        Some("date") => "!job date".to_string(),
        Some("time") => "!job time".to_string(),
        _ => module_activity_kind(request).to_string(),
    }
}

fn emit_module_activity<W: Write>(
    writer: &mut W,
    conversation_id: &str,
    module: &modules::InstalledModule,
    activity: &str,
    state: &str,
) -> Result<(), String> {
    emit_event(
        writer,
        "marielle.module.activity",
        json!({
            "conversationId":conversation_id,
            "moduleId":module.manifest.id,
            "moduleName":module.manifest.name,
            "activity":activity,
            "state":state
        }),
    )
}

fn record_module_usage(
    usage: &mut Vec<ModuleUsage>,
    module: &modules::InstalledModule,
    activity: &str,
    elapsed_ms: u64,
) {
    if let Some(entry) = usage
        .iter_mut()
        .find(|entry| entry.module_id == module.manifest.id)
    {
        entry.count = entry.count.saturating_add(1);
        entry.elapsed_ms = entry.elapsed_ms.saturating_add(elapsed_ms);
        if let Some(activity_entry) = entry
            .activities
            .iter_mut()
            .find(|entry| entry.activity == activity)
        {
            activity_entry.count = activity_entry.count.saturating_add(1);
        } else {
            entry.activities.push(ModuleActivityUsage {
                activity: activity.to_string(),
                count: 1,
            });
        }
        return;
    }

    usage.push(ModuleUsage {
        module_id: module.manifest.id.clone(),
        module_name: module.manifest.name.clone(),
        count: 1,
        elapsed_ms,
        activities: vec![ModuleActivityUsage {
            activity: activity.to_string(),
            count: 1,
        }],
    });
}

fn hidden_job_continuation(
    module: &modules::InstalledModule,
    request: &Value,
    result: &Value,
) -> Result<String, String> {
    serde_json::to_string_pretty(&json!({
        "marielleModuleJobResult":{
            "moduleId":module.manifest.id,
            "request":request,
            "result":result
        }
    }))
    .map_err(|error| error.to_string())
}

fn effective_system_prompt(private: &PrivateSettings) -> String {
    let extra = private.user_instructions.trim();
    if extra.is_empty() {
        DEFAULT_SYSTEM_PROMPT.to_string()
    } else {
        format!(
            "{DEFAULT_SYSTEM_PROMPT}\n\nAdditional user instructions:\n{extra}"
        )
    }
}

fn valid_model_id(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 160
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

fn gemini_headers(api_key: &str) -> Result<HeaderMap, String> {
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(
        "x-goog-api-key",
        HeaderValue::from_str(api_key.trim()).map_err(|_| "Gemini API key is invalid".to_string())?,
    );
    Ok(headers)
}

fn gemini_client() -> Result<Client, String> {
    Client::builder()
        .timeout(Duration::from_secs(180))
        .user_agent("RemoteHand-Marielle-Chat/0.2.0")
        .build()
        .map_err(|e| e.to_string())
}

fn response_error(response: Response) -> String {
    let status = response.status();
    let body = response.text().unwrap_or_default();
    if let Ok(value) = serde_json::from_str::<Value>(&body) {
        if let Some(message) = value
            .get("error")
            .and_then(|v| v.get("message"))
            .and_then(Value::as_str)
        {
            return format!("Gemini API {status}: {message}");
        }
    }
    if body.trim().is_empty() {
        format!("Gemini API request failed with {status}")
    } else {
        format!("Gemini API {status}: {}", body.trim())
    }
}

fn list_gemini_models(api_key: &str) -> Result<Vec<Value>, String> {
    let client = gemini_client()?;
    let headers = gemini_headers(api_key)?;
    let response = client
        .get("https://generativelanguage.googleapis.com/v1beta/models?pageSize=100")
        .headers(headers)
        .send()
        .map_err(|e| format!("Gemini model request failed: {e}"))?;
    if !response.status().is_success() {
        return Err(response_error(response));
    }
    let value: Value = response.json().map_err(|e| format!("invalid Gemini model response: {e}"))?;
    let mut models = value
        .get("models")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|model| {
            model
                .get("supportedGenerationMethods")
                .and_then(Value::as_array)
                .is_some_and(|methods| methods.iter().any(|v| v.as_str() == Some("generateContent")))
        })
        .filter_map(|model| {
            let name = model.get("name")?.as_str()?.strip_prefix("models/")?;
            if !name.starts_with("gemini-") || !valid_model_id(name) {
                return None;
            }
            Some(json!({
                "id":name,
                "displayName":model.get("displayName").and_then(Value::as_str).unwrap_or(name),
                "inputTokenLimit":model.get("inputTokenLimit").and_then(Value::as_u64).unwrap_or(0),
                "outputTokenLimit":model.get("outputTokenLimit").and_then(Value::as_u64).unwrap_or(0)
            }))
        })
        .collect::<Vec<_>>();
    models.sort_by(|a, b| {
        a["displayName"]
            .as_str()
            .unwrap_or_default()
            .cmp(b["displayName"].as_str().unwrap_or_default())
    });
    Ok(models)
}

fn gemini_contents<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    conversation: &Conversation,
) -> Result<Value, String> {
    let library = load_attachment_library(reader, writer, next)?;
    let mut contents = Vec::new();
    for message in &conversation.messages {
        let mut parts = Vec::new();
        let provider_text = message.provider_text.as_deref().unwrap_or(&message.text);
        if !provider_text.is_empty() {
            parts.push(json!({"text":provider_text}));
        }
        for id in &message.attachment_ids {
            let attachment = library
                .items
                .iter()
                .find(|item| &item.id == id)
                .ok_or_else(|| format!("saved attachment was not found: {id}"))?;
            let bytes = read_attachment_bytes(reader, writer, next, attachment)?;
            parts.push(json!({
                "inlineData":{
                    "mimeType":attachment.media_type,
                    "data":STANDARD.encode(bytes)
                }
            }));
        }
        if parts.is_empty() {
            parts.push(json!({"text":""}));
        }
        contents.push(json!({
            "role": if message.role == "assistant" { "model" } else { "user" },
            "parts":parts
        }));
    }
    Ok(Value::Array(contents))
}

fn count_gemini_input_tokens<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    api_key: &str,
    model: &str,
    system_prompt: &str,
    conversation: &Conversation,
) -> Result<u64, String> {
    if !valid_model_id(model) {
        return Err("select a valid Gemini model first".to_string());
    }
    if conversation.messages.is_empty() {
        return Ok(0);
    }
    let generate_request = json!({
        "model":format!("models/{model}"),
        "systemInstruction":{"parts":[{"text":system_prompt}]},
        "contents":gemini_contents(reader, writer, next, conversation)?
    });
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{model}:countTokens"
    );
    let response = gemini_client()?
        .post(url)
        .headers(gemini_headers(api_key)?)
        .json(&json!({"generateContentRequest":generate_request}))
        .send()
        .map_err(|e| format!("Gemini token count request failed: {e}"))?;
    if !response.status().is_success() {
        return Err(response_error(response));
    }
    let value: Value = response
        .json()
        .map_err(|e| format!("invalid Gemini token count response: {e}"))?;
    value
        .get("totalTokens")
        .and_then(Value::as_u64)
        .ok_or_else(|| "Gemini token count response did not include totalTokens".to_string())
}

fn stream_gemini<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    api_key: &str,
    model: &str,
    system_prompt: &str,
    conversation: &Conversation,
    emit_deltas: bool,
) -> Result<String, String> {
    if !valid_model_id(model) {
        return Err("select a valid Gemini model first".to_string());
    }
    let body = json!({
        "systemInstruction":{"parts":[{"text":system_prompt}]},
        "contents":gemini_contents(reader, writer, next, conversation)?
    });
    let url = format!(
        "https://generativelanguage.googleapis.com/v1beta/models/{model}:streamGenerateContent?alt=sse"
    );
    let response = gemini_client()?
        .post(url)
        .headers(gemini_headers(api_key)?)
        .json(&body)
        .send()
        .map_err(|e| format!("Gemini request failed: {e}"))?;
    if !response.status().is_success() {
        return Err(response_error(response));
    }

    let conversation_id = conversation.id.clone();
    let reader = BufReader::new(response);
    let mut answer = String::new();

    for line in reader.lines() {
        let line = line.map_err(|e| format!("Gemini stream failed: {e}"))?;
        let Some(data) = line.strip_prefix("data:") else {
            continue;
        };
        let data = data.trim();
        if data.is_empty() || data == "[DONE]" {
            continue;
        }
        let value: Value =
            serde_json::from_str(data).map_err(|e| format!("invalid Gemini stream event: {e}"))?;
        if let Some(message) = value
            .get("error")
            .and_then(|v| v.get("message"))
            .and_then(Value::as_str)
        {
            return Err(format!("Gemini API: {message}"));
        }
        let parts = value
            .get("candidates")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .and_then(|candidate| candidate.get("content"))
            .and_then(|content| content.get("parts"))
            .and_then(Value::as_array);
        let Some(parts) = parts else {
            continue;
        };
        for part in parts {
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                if !text.is_empty() {
                    answer.push_str(text);
                    if emit_deltas {
                        emit_event(
                            writer,
                            "marielle.chat.delta",
                            json!({"conversationId":conversation_id,"text":text}),
                        )?;
                    }
                }
            }
        }
    }
    if answer.trim().is_empty() {
        return Err("Gemini returned no text response".to_string());
    }
    Ok(answer)
}


fn provider_error_status(error: &str) -> Option<u16> {
    let rest = error.strip_prefix("Gemini API ")?;
    rest.split_whitespace().next()?.parse().ok()
}

fn valid_deferred_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 256
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b':'))
}

fn collect_provider_error_deferrals(
    enabled: &[modules::InstalledModule],
    conversation_id: &str,
    iteration: usize,
    error: &str,
) -> Result<Vec<DeferredModuleCallback>, String> {
    let event_stamp = now_ms();
    let mut callbacks = Vec::new();
    for module in enabled {
        if !modules::has_permission(module, "provider.errors.inspect") {
            continue;
        }
        let result = modules::call_module(
            module,
            "provider.error",
            json!({
                "conversationId":conversation_id,
                "provider":"gemini",
                "status":provider_error_status(error),
                "message":error,
                "iteration":iteration
            }),
        )?;
        if !result.get("handled").and_then(Value::as_bool).unwrap_or(false) {
            continue;
        }
        if !modules::has_permission(module, "turn.defer") {
            return Err(format!(
                "module {} attempted to defer a turn without turn.defer",
                module.manifest.id
            ));
        }
        let defer_ms = result
            .get("deferMs")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                format!(
                    "module {} handled a provider error without a valid deferMs",
                    module.manifest.id
                )
            })?;
        if !(MIN_MODULE_DEFER_MS..=MAX_MODULE_DEFER_MS).contains(&defer_ms) {
            return Err(format!(
                "module {} returned deferMs outside the allowed range",
                module.manifest.id
            ));
        }
        let token = result
            .get("continuationToken")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| valid_deferred_token(value))
            .ok_or_else(|| {
                format!(
                    "module {} handled a provider error without a valid continuationToken",
                    module.manifest.id
                )
            })?
            .to_string();
        let status_text = result
            .get("statusText")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if status_text.chars().count() > 240 {
            return Err(format!(
                "module {} returned an oversized deferred status",
                module.manifest.id
            ));
        }
        callbacks.push(DeferredModuleCallback {
            module_id: module.manifest.id.clone(),
            due_at: event_stamp.saturating_add(defer_ms),
            token,
            status_text: status_text.to_string(),
        });
    }
    Ok(callbacks)
}

fn deferred_wait(state: &TurnState) -> (u64, String) {
    let now = now_ms();
    let next = state.callbacks.iter().min_by_key(|callback| callback.due_at);
    let retry_after_ms = next
        .map(|callback| callback.due_at.saturating_sub(now))
        .unwrap_or(0);
    let status_text = next
        .map(|callback| callback.status_text.trim())
        .filter(|value| !value.is_empty())
        .unwrap_or("Waiting for module continuation…")
        .to_string();
    (retry_after_ms, status_text)
}

fn resume_deferred_callbacks_in_place<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    enabled: &[modules::InstalledModule],
    state: &mut TurnState,
) -> Result<(), String> {
    loop {
        let (retry_after_ms, _) = deferred_wait(state);
        if retry_after_ms > 0 {
            thread::sleep(Duration::from_millis(retry_after_ms));
        }

        let now = now_ms();
        let enabled_ids = enabled
            .iter()
            .map(|module| module.manifest.id.as_str())
            .collect::<HashSet<_>>();
        let mut remaining = Vec::new();
        let callbacks = std::mem::take(&mut state.callbacks);

        for callback in callbacks {
            if callback.due_at > now {
                remaining.push(callback);
                continue;
            }
            if !enabled_ids.contains(callback.module_id.as_str()) {
                return Err(format!(
                    "deferred module {} is no longer enabled",
                    callback.module_id
                ));
            }
            let module = enabled
                .iter()
                .find(|module| module.manifest.id == callback.module_id)
                .ok_or_else(|| format!("deferred module {} is unavailable", callback.module_id))?;
            let result = modules::call_module(
                module,
                "turn.deferred",
                json!({
                    "conversationId":state.pending.id,
                    "continuationToken":callback.token,
                    "provider":"gemini",
                    "originalError":state.original_error
                }),
            )?;
            if result
                .get("continueProvider")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                if !modules::has_permission(module, "provider.continue") {
                    return Err(format!(
                        "module {} attempted to continue the provider without provider.continue",
                        module.manifest.id
                    ));
                }
                let continuation = result
                    .get("continuationText")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| {
                        format!(
                            "module {} requested provider continuation without continuationText",
                            module.manifest.id
                        )
                    })?;
                if continuation.chars().count() > modules::MAX_MODULE_HOOK_TEXT_CHARS {
                    return Err(format!(
                        "module {} returned an oversized deferred continuation",
                        module.manifest.id
                    ));
                }
                state.continuations.push(continuation.to_string());
            }
        }

        state.callbacks = remaining;
        if !state.callbacks.is_empty() {
            save_deferred_turn(reader, writer, next, state)?;
            let (retry_after_ms, status_text) = deferred_wait(state);
            state.live_trace.push(emit_trace_entry(
                writer,
                &state.pending.id,
                "deferred",
                &status_text,
                "waiting",
                retry_after_ms,
                json!({"retryAfterMs":retry_after_ms,"moduleCount":state.callbacks.len()}),
                None,
            )?);
            emit_event(
                writer,
                "marielle.chat.deferred",
                json!({
                    "conversationId":state.pending.id,
                    "retryAfterMs":retry_after_ms,
                    "status":status_text
                }),
            )?;
            continue;
        }

        if state.continuations.is_empty() {
            let error = if state.original_error.trim().is_empty() {
                "deferred provider error was not resumed by any module".to_string()
            } else {
                state.original_error.clone()
            };
            let _ = delete_deferred_turn(reader, writer, next, &state.pending.id);
            return Err(error);
        }

        let continuation = state.continuations.join("\n\n");
        let hidden_stamp = now_ms();
        state.provider_conversation.messages.push(Message {
            role: "user".to_string(),
            text: continuation,
            provider_text: None,
            created_at: hidden_stamp,
            attachment_ids: Vec::new(),
            module_usage: Vec::new(),
            response_elapsed_ms: 0,
            debug_trace: Vec::new(),
            live_trace: Vec::new(),
        });
        state.provider_conversation.updated_at = hidden_stamp;
        state.continuations.clear();
        state.original_error.clear();
        let _ = delete_deferred_turn(reader, writer, next, &state.pending.id);

        state.live_trace.push(emit_trace_entry(
            writer,
            &state.pending.id,
            "deferred",
            "Deferred continuation resumed",
            "finished",
            0,
            json!({}),
            None,
        )?);
        emit_event(
            writer,
            "marielle.chat.resumed",
            json!({"conversationId":state.pending.id}),
        )?;
        return Ok(());
    }
}

fn run_provider_turn<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    enabled: &[modules::InstalledModule],
    api_key: &str,
    state: &mut TurnState,
    debug_mode: bool,
) -> Result<TurnLoopOutcome, String> {
    let intercept_responses = enabled
        .iter()
        .any(|module| modules::has_permission(module, "responses.intercept"));

    loop {
        state.iteration += 1;
        let iteration = state.iteration;
        let provider_started = Instant::now();
        state.live_trace.push(emit_trace_entry(
            writer,
            &state.provider_conversation.id,
            "provider",
            &format!("Provider turn #{iteration}"),
            "started",
            0,
            json!({"iteration":iteration,"provider":"gemini"}),
            None,
        )?);
        let trace_input = if debug_mode {
            Some(json!({
                "model":state.model,
                "systemPrompt":state.system_prompt,
                "messages":state.provider_conversation.messages.iter().map(|message| {
                    json!({
                        "role":message.role,
                        "text":message.provider_text.as_deref().unwrap_or(&message.text),
                        "attachmentIds":message.attachment_ids
                    })
                }).collect::<Vec<_>>()
            }))
        } else {
            None
        };

        let candidate = match stream_gemini(
            reader,
            writer,
            next,
            api_key,
            &state.model,
            &state.system_prompt,
            &state.provider_conversation,
            !intercept_responses,
        ) {
            Ok(candidate) => candidate,
            Err(error) => {
                let provider_elapsed_ms = provider_started.elapsed().as_millis() as u64;
                state.live_trace.push(emit_trace_entry(
                    writer,
                    &state.provider_conversation.id,
                    "provider",
                    &format!("Provider turn #{iteration}"),
                    "error",
                    provider_elapsed_ms,
                    json!({
                        "iteration":iteration,
                        "provider":"gemini",
                        "status":provider_error_status(&error)
                    }),
                    if debug_mode { Some(json!({"error":&error})) } else { None },
                )?);
                let callbacks = collect_provider_error_deferrals(
                    enabled,
                    &state.provider_conversation.id,
                    iteration,
                    &error,
                )?;
                if callbacks.is_empty() {
                    return Err(error);
                }
                if debug_mode {
                    push_debug_trace(&mut state.debug_trace, json!({
                        "kind":"providerError",
                        "iteration":iteration,
                        "error":error,
                        "deferredModules":callbacks.iter().map(|callback| {
                            json!({
                                "moduleId":callback.module_id,
                                "dueAt":callback.due_at,
                                "token":callback.token
                            })
                        }).collect::<Vec<_>>()
                    }));
                }
                state.callbacks = callbacks;
                state.continuations.clear();
                state.original_error = error;
                let (retry_after_ms, status_text) = deferred_wait(state);
                state.live_trace.push(emit_trace_entry(
                    writer,
                    &state.pending.id,
                    "deferred",
                    &status_text,
                    "waiting",
                    retry_after_ms,
                    json!({"retryAfterMs":retry_after_ms,"moduleCount":state.callbacks.len()}),
                    None,
                )?);
                save_deferred_turn(reader, writer, next, state)?;
                emit_event(
                    writer,
                    "marielle.chat.deferred",
                    json!({
                        "conversationId":state.pending.id,
                        "retryAfterMs":retry_after_ms,
                        "status":status_text
                    }),
                )?;
                resume_deferred_callbacks_in_place(
                    reader,
                    writer,
                    next,
                    enabled,
                    state,
                )?;
                continue;
            }
        };

        let provider_elapsed_ms = provider_started.elapsed().as_millis() as u64;
        state.live_trace.push(emit_trace_entry(
            writer,
            &state.provider_conversation.id,
            "provider",
            &format!("Provider turn #{iteration}"),
            "finished",
            provider_elapsed_ms,
            json!({"iteration":iteration,"provider":"gemini"}),
            if debug_mode {
                trace_input.as_ref().map(|input| json!({"input":input,"output":&candidate}))
            } else {
                None
            },
        )?);
        if let Some(input) = trace_input {
            push_debug_trace(&mut state.debug_trace, json!({
                "kind":"provider",
                "iteration":iteration,
                "elapsedMs":provider_elapsed_ms,
                "input":input,
                "output":candidate
            }));
        }

        if let Some(intercept) = apply_response_modules(
            enabled,
            &state.provider_conversation.id,
            &candidate,
        )? {
            let activity = module_activity_kind(intercept.job_request.as_ref());
            let activity_label = module_activity_label(
                &intercept.module.manifest.id,
                intercept.job_request.as_ref(),
            );
            let module_started = Instant::now();
            emit_module_activity(
                writer,
                &state.provider_conversation.id,
                &intercept.module,
                activity,
                "started",
            )?;
            state.live_trace.push(emit_trace_entry(
                writer,
                &state.provider_conversation.id,
                "module",
                &format!("{} · {}", intercept.module.manifest.name, activity_label),
                "started",
                0,
                json!({
                    "moduleId":intercept.module.manifest.id,
                    "moduleName":intercept.module.manifest.name,
                    "activity":activity,
                    "iteration":iteration
                }),
                None,
            )?);
            let mut job_result: Option<Value> = None;
            let mut job_error: Option<String> = None;
            let mut job_elapsed_ms = 0u64;
            let continuation_result: Result<String, String> =
                if let Some(text) = intercept.continuation_text.as_ref() {
                    Ok(text.clone())
                } else if let Some(request) = intercept.job_request.as_ref() {
                    let job_started = Instant::now();
                    let result = execute_module_job(
                        reader,
                        writer,
                        next,
                        &intercept.module,
                        request,
                    );
                    job_elapsed_ms = job_started.elapsed().as_millis() as u64;
                    match result {
                        Ok(result) => {
                            let continuation =
                                hidden_job_continuation(&intercept.module, request, &result);
                            job_result = Some(result);
                            continuation.map_err(|error| {
                                job_error = Some(error.clone());
                                error
                            })
                        }
                        Err(error) => {
                            job_error = Some(error.clone());
                            Err(error)
                        }
                    }
                } else {
                    let error = "module interception had no continuation".to_string();
                    job_error = Some(error.clone());
                    Err(error)
                };

            let module_elapsed_ms = intercept
                .hook_elapsed_ms
                .saturating_add(module_started.elapsed().as_millis() as u64);
            let trace_state = if continuation_result.is_ok() {
                "finished"
            } else {
                "error"
            };
            let _ = emit_module_activity(
                writer,
                &state.provider_conversation.id,
                &intercept.module,
                activity,
                trace_state,
            );
            record_module_usage(
                &mut state.module_usage,
                &intercept.module,
                activity,
                module_elapsed_ms,
            );

            let error_for_trace = job_error
                .as_ref()
                .map(|error| error.chars().take(1_000).collect::<String>());
            let trace_detail = if debug_mode {
                Some(json!({
                    "providerControl":&candidate,
                    "jobRequest":intercept.job_request.as_ref(),
                    "jobResult":job_result.as_ref(),
                    "hiddenContinuation":continuation_result.as_ref().ok(),
                    "error":error_for_trace.as_ref()
                }))
            } else {
                error_for_trace
                    .as_ref()
                    .map(|error| json!({"error":error}))
            };
            state.live_trace.push(emit_trace_entry(
                writer,
                &state.provider_conversation.id,
                "module",
                &format!("{} · {}", intercept.module.manifest.name, activity_label),
                trace_state,
                module_elapsed_ms,
                json!({
                    "moduleId":intercept.module.manifest.id,
                    "moduleName":intercept.module.manifest.name,
                    "activity":activity,
                    "iteration":iteration,
                    "jobElapsedMs":job_elapsed_ms
                }),
                trace_detail,
            )?);
            if debug_mode {
                push_debug_trace(&mut state.debug_trace, json!({
                    "kind":"module",
                    "iteration":iteration,
                    "moduleId":intercept.module.manifest.id,
                    "moduleName":intercept.module.manifest.name,
                    "activity":activity,
                    "hookElapsedMs":intercept.hook_elapsed_ms,
                    "jobElapsedMs":job_elapsed_ms,
                    "elapsedMs":module_elapsed_ms,
                    "providerControl":candidate,
                    "jobRequest":intercept.job_request,
                    "jobResult":job_result,
                    "hiddenContinuation":continuation_result.as_ref().ok(),
                    "error":error_for_trace.as_ref()
                }));
            }
            let continuation = continuation_result?;
            let hidden_stamp = now_ms();
            state.provider_conversation.messages.push(Message {
                role: "assistant".to_string(),
                text: candidate,
                provider_text: None,
                created_at: hidden_stamp,
                attachment_ids: Vec::new(),
                module_usage: Vec::new(),
                response_elapsed_ms: 0,
                debug_trace: Vec::new(),
                live_trace: Vec::new(),
            });
            state.provider_conversation.messages.push(Message {
                role: "user".to_string(),
                text: continuation,
                provider_text: None,
                created_at: hidden_stamp,
                attachment_ids: Vec::new(),
                module_usage: Vec::new(),
                response_elapsed_ms: 0,
                debug_trace: Vec::new(),
                live_trace: Vec::new(),
            });
            state.provider_conversation.updated_at = hidden_stamp;
            continue;
        }

        return Ok(TurnLoopOutcome::Complete(candidate));
    }
}

fn finish_turn<R: Read, W: Write>(
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
    enabled: &[modules::InstalledModule],
    mut state: TurnState,
    answer: String,
) -> Result<Value, String> {
    trim_debug_trace(&mut state.debug_trace);
    trim_live_trace_details(&mut state.live_trace);
    let intercept_responses = enabled
        .iter()
        .any(|module| modules::has_permission(module, "responses.intercept"));
    if intercept_responses {
        emit_event(
            writer,
            "marielle.chat.delta",
            json!({"conversationId":state.pending.id,"text":answer}),
        )?;
    }

    let stamp = now_ms();
    let response_elapsed_ms = stamp.saturating_sub(state.started_at);
    state.live_trace.push(emit_trace_entry(
        writer,
        &state.pending.id,
        "turn",
        "Turn completed",
        "finished",
        response_elapsed_ms,
        json!({}),
        None,
    )?);
    state.pending.messages.push(Message {
        role: "assistant".to_string(),
        text: answer.clone(),
        provider_text: None,
        created_at: stamp,
        attachment_ids: Vec::new(),
        module_usage: state.module_usage,
        response_elapsed_ms,
        debug_trace: state.debug_trace,
        live_trace: state.live_trace,
    });
    state.pending.updated_at = stamp;
    let saved_conversation = save_conversation(reader, writer, next, &state.pending)?;
    let _ = delete_deferred_turn(reader, writer, next, &state.pending.id);
    emit_event(
        writer,
        "marielle.chat.done",
        json!({"conversationId":state.pending.id}),
    )?;
    Ok(json!({
        "conversation":conversation_for_ui(&saved_conversation)?,
        "assistantText":answer,
        "deferred":false
    }))
}

fn deferred_result(state: &TurnState) -> Value {
    let (retry_after_ms, status_text) = deferred_wait(state);
    json!({
        "deferred":true,
        "conversationId":state.pending.id,
        "retryAfterMs":retry_after_ms,
        "status":status_text
    })
}

fn parse_params<T: for<'de> Deserialize<'de>>(value: &Value, label: &str) -> Result<T, String> {
    serde_json::from_value(value.clone()).map_err(|e| format!("invalid {label} request: {e}"))
}

fn dispatch<R: Read, W: Write>(
    request: &HostRequest,
    reader: &mut R,
    writer: &mut W,
    next: &mut u64,
) -> Result<Value, String> {
    match request.method.as_str() {
        "marielle.bootstrap" => {
            request_vault_access(reader, writer, next)?;
            let settings = load_settings(reader, writer, next)?;
            let private = load_private_settings(reader, writer, next)?;
            let api_key_configured = get_secret(reader, writer, next, GEMINI_API_KEY)?.is_some();
            let conversations = list_conversations(reader, writer, next)?;
            let attachment_library = load_attachment_library(reader, writer, next)?;
            Ok(json!({
                "pluginVersion":PLUGIN_VERSION,
                "settings":settings,
                "userInstructions":private.user_instructions,
                "apiKeyConfigured":api_key_configured,
                "conversations":conversations,
                "attachments":attachment_library.items,
                "modules":module_infos(reader, writer, next)?
            }))
        }
        "gemini.key.set" => {
            request_vault_access(reader, writer, next)?;
            let params: ApiKeySetParams = parse_params(&request.params, "gemini.key.set")?;
            let key = params.api_key.trim();
            if key.is_empty() || key.len() > 4096 {
                return Err("Gemini API key is empty or too long".to_string());
            }
            set_secret(reader, writer, next, GEMINI_API_KEY, key)?;
            Ok(json!({"stored":true}))
        }
        "gemini.key.delete" => {
            request_vault_access(reader, writer, next)?;
            let deleted = delete_secret(reader, writer, next, GEMINI_API_KEY)?;
            Ok(json!({"deleted":deleted}))
        }
        "gemini.models" => {
            request_vault_access(reader, writer, next)?;
            let key = get_secret(reader, writer, next, GEMINI_API_KEY)?
                .ok_or_else(|| "configure a Gemini API key first".to_string())?;
            Ok(json!({"models":list_gemini_models(&key)?}))
        }
        "help.open_gemini_key" => {
            call_host(
                reader,
                writer,
                next,
                "link.open",
                json!({"url":"https://aistudio.google.com/apikey"}),
            )?;
            Ok(json!({"opened":true}))
        }
        "settings.set" => {
            request_vault_access(reader, writer, next)?;
            let params: SettingsSetParams = parse_params(&request.params, "settings.set")?;
            if !params.selected_model.is_empty() && !valid_model_id(&params.selected_model) {
                return Err("selected model id is invalid".to_string());
            }
            if params.user_instructions.chars().count() > MAX_USER_INSTRUCTIONS_CHARS {
                return Err("user instructions are too long".to_string());
            }
            if params.read_aloud_voice.chars().count() > 240 {
                return Err("read aloud voice name is too long".to_string());
            }
            let settings = Settings {
                selected_model: params.selected_model,
                sidebar_collapsed: params.sidebar_collapsed,
                read_aloud_voice: params.read_aloud_voice,
                debug_mode: params.debug_mode,
                trace_sidebar_open: params.trace_sidebar_open,
            };
            let private = PrivateSettings {
                version: 2,
                user_instructions: params.user_instructions,
            };
            save_settings(reader, writer, next, &settings)?;
            save_private_settings(reader, writer, next, &private)?;
            Ok(json!({"settings":settings,"userInstructions":private.user_instructions}))
        }
        "module.list" => {
            Ok(json!({"modules":module_infos(reader, writer, next)?}))
        }
        "module.install" => {
            let opened = call_host(
                reader,
                writer,
                next,
                "file.open",
                json!({
                    "filters":[
                        {"name":"Marielle module package","extensions":["zip"]}
                    ]
                }),
            )?;
            if opened.get("opened") == Some(&Value::Bool(false)) {
                return Ok(json!({"opened":false}));
            }
            let path = opened
                .get("path")
                .and_then(Value::as_str)
                .ok_or_else(|| "host file.open did not return a module package path".to_string())?;
            let manifest = modules::install_package(Path::new(path))?;
            Ok(json!({
                "opened":true,
                "installed":manifest.id,
                "modules":module_infos(reader, writer, next)?
            }))
        }
        "module.set_enabled" => {
            let params: ModuleEnabledParams =
                parse_params(&request.params, "module.set_enabled")?;
            let module = modules::load_module(&params.id)?;
            let mut settings = load_module_settings(reader, writer, next)?;
            settings.enabled_ids.retain(|id| id != &params.id);
            if params.enabled {
                settings.enabled_ids.push(module.manifest.id);
            }
            settings.enabled_ids.sort();
            settings.enabled_ids.dedup();
            save_module_settings(reader, writer, next, &settings)?;
            Ok(json!({"id":params.id,"enabled":params.enabled}))
        }
        "module.uninstall" => {
            let params: ModuleIdParams =
                parse_params(&request.params, "module.uninstall")?;
            let settings = load_module_settings(reader, writer, next)?;
            if settings.enabled_ids.iter().any(|id| id == &params.id) {
                return Err("disable the module before removing it".to_string());
            }
            modules::uninstall_module(&params.id)?;
            Ok(json!({"removed":true,"id":params.id}))
        }
        "attachment.list" => {
            request_vault_access(reader, writer, next)?;
            let library = load_attachment_library(reader, writer, next)?;
            Ok(json!({"attachments":library.items}))
        }
        "attachment.pick" => {
            let params: AttachmentPickParams =
                parse_params(&request.params, "attachment.pick")?;
            let max_count = if params.max_count == 0 {
                MAX_ATTACHMENTS_PER_MESSAGE
            } else {
                params.max_count.min(MAX_ATTACHMENTS_PER_MESSAGE)
            };
            let attachments = pick_attachments(reader, writer, next, max_count)?;
            if attachments.is_empty() {
                return Ok(json!({"opened":false}));
            }
            Ok(json!({"opened":true,"attachments":attachments}))
        }
        "attachment.add_path" => {
            let params: AttachmentPathParams =
                parse_params(&request.params, "attachment.add_path")?;
            let attachment = upload_attachment_from_path(
                reader,
                writer,
                next,
                PathBuf::from(params.path),
            )?;
            let attachment = add_library_attachment(reader, writer, next, attachment)?;
            Ok(json!({"attachment":attachment}))
        }
        "attachment.upload_begin" => {
            let params: AttachmentUploadBeginParams =
                parse_params(&request.params, "attachment.upload_begin")?;
            begin_pasted_attachment_upload(reader, writer, next, &params)
        }
        "attachment.upload_write" => {
            let params: AttachmentUploadWriteParams =
                parse_params(&request.params, "attachment.upload_write")?;
            write_pasted_attachment_chunk(reader, writer, next, &params)?;
            Ok(json!({"written":true}))
        }
        "attachment.upload_commit" => {
            let params: AttachmentUploadCommitParams =
                parse_params(&request.params, "attachment.upload_commit")?;
            let attachment = commit_pasted_attachment_upload(reader, writer, next, &params)?;
            Ok(json!({"attachment":attachment}))
        }
        "attachment.upload_abort" => {
            let params: AttachmentUploadCommitParams =
                parse_params(&request.params, "attachment.upload_abort")?;
            if params.blob_key != format!("attachment/{}", params.id)
                || params.upload_id.trim().is_empty()
            {
                return Err("pasted attachment upload state is invalid".to_string());
            }
            let _ = call_host(
                reader,
                writer,
                next,
                "vault.blob.abort",
                json!({"key":params.blob_key,"uploadId":params.upload_id}),
            )?;
            Ok(json!({"aborted":true}))
        }
        "attachment.preview" => {
            request_vault_access(reader, writer, next)?;
            let params: AttachmentIdParams =
                parse_params(&request.params, "attachment.preview")?;
            let library = load_attachment_library(reader, writer, next)?;
            let attachment = library
                .items
                .iter()
                .find(|item| item.id == params.id)
                .ok_or_else(|| "saved attachment was not found".to_string())?;
            if !attachment.media_type.starts_with("image/") || attachment.size > 8 * 1024 * 1024 {
                return Ok(json!({"preview":null}));
            }
            let bytes = read_attachment_bytes(reader, writer, next, attachment)?;
            Ok(json!({
                "preview":{
                    "mediaType":attachment.media_type,
                    "data":STANDARD.encode(bytes)
                }
            }))
        }
        "attachment.delete" => {
            request_vault_access(reader, writer, next)?;
            let params: AttachmentIdParams =
                parse_params(&request.params, "attachment.delete")?;
            if attachment_referenced(reader, writer, next, &params.id)? {
                return Err(
                    "saved attachment is still referenced by conversation history".to_string(),
                );
            }
            let mut library = load_attachment_library(reader, writer, next)?;
            let attachment = library
                .items
                .iter()
                .find(|item| item.id == params.id)
                .cloned()
                .ok_or_else(|| "saved attachment was not found".to_string())?;
            delete_attachment_blob(reader, writer, next, &attachment.blob_key)?;
            library.items.retain(|item| item.id != params.id);
            save_attachment_library(reader, writer, next, &library)?;
            Ok(json!({"deleted":true}))
        }
        "clipboard.copy" => {
            let params: ClipboardParams = parse_params(&request.params, "clipboard.copy")?;
            if params.text.len() > MAX_CLIPBOARD_TEXT_BYTES {
                return Err("copy text exceeds 4 MiB".to_string());
            }
            call_host(
                reader,
                writer,
                next,
                "clipboard.write",
                json!({"text":params.text}),
            )?;
            Ok(json!({"copied":true}))
        }
        "chat.list" => {
            request_vault_access(reader, writer, next)?;
            Ok(json!({"conversations":list_conversations(reader, writer, next)?}))
        }
        "chat.create" => {
            request_vault_access(reader, writer, next)?;
            let conversation = new_conversation(reader, writer, next)?;
            Ok(json!({"conversation":conversation}))
        }
        "chat.load" => {
            request_vault_access(reader, writer, next)?;
            let params: ConversationIdParams = parse_params(&request.params, "chat.load")?;
            let conversation =
                load_conversation(reader, writer, next, &params.conversation_id)?;
            Ok(json!({"conversation":conversation_for_ui(&conversation)?}))
        }
        "chat.delete" => {
            request_vault_access(reader, writer, next)?;
            let params: ConversationIdParams = parse_params(&request.params, "chat.delete")?;
            if !valid_conversation_id(&params.conversation_id) {
                return Err("conversation id is invalid".to_string());
            }
            let mut catalog = load_catalog(reader, writer, next)?;
            catalog
                .conversation_ids
                .retain(|id| id != &params.conversation_id);
            save_catalog(reader, writer, next, &catalog)?;
            let deleted =
                delete_document(reader, writer, next, &conversation_key(&params.conversation_id))?;
            Ok(json!({"deleted":deleted}))
        }
        "chat.context_usage" => {
            request_vault_access(reader, writer, next)?;
            let params: ConversationIdParams =
                parse_params(&request.params, "chat.context_usage")?;
            let settings = load_settings(reader, writer, next)?;
            if settings.selected_model.is_empty() {
                return Err("select a Gemini model first".to_string());
            }
            let private = load_private_settings(reader, writer, next)?;
            let api_key = get_secret(reader, writer, next, GEMINI_API_KEY)?
                .ok_or_else(|| "configure a Gemini API key first".to_string())?;
            let conversation =
                load_conversation(reader, writer, next, &params.conversation_id)?;
            let input_tokens = count_gemini_input_tokens(
                reader,
                writer,
                next,
                &api_key,
                &settings.selected_model,
                &effective_system_prompt(&private),
                &conversation,
            )?;
            Ok(json!({
                "conversationId":conversation.id,
                "model":settings.selected_model,
                "inputTokens":input_tokens
            }))
        }
        "chat.send" => {
            request_vault_access(reader, writer, next)?;
            let params: SendParams = parse_params(&request.params, "chat.send")?;
            let text = params.text.trim();
            if text.is_empty() && params.attachment_ids.is_empty() {
                return Err("message is empty".to_string());
            }
            if text.chars().count() > MAX_MESSAGE_CHARS {
                return Err("message is too long".to_string());
            }
            let attachments =
                resolve_attachment_ids(reader, writer, next, &params.attachment_ids)?;
            let attachment_ids = attachments
                .iter()
                .map(|item| item.id.clone())
                .collect::<Vec<_>>();

            let settings = load_settings(reader, writer, next)?;
            if settings.selected_model.is_empty() {
                return Err("select a Gemini model first".to_string());
            }
            let private = load_private_settings(reader, writer, next)?;
            let api_key = get_secret(reader, writer, next, GEMINI_API_KEY)?
                .ok_or_else(|| "configure a Gemini API key first".to_string())?;
            let mut conversation =
                load_conversation(reader, writer, next, &params.conversation_id)?;
            let enabled = enabled_modules(reader, writer, next)?;

            let stamp = now_ms();
            if conversation.messages.is_empty() {
                conversation.title = if text.is_empty() {
                    attachments
                        .first()
                        .map(|item| item.name.clone())
                        .unwrap_or_else(|| "New chat".to_string())
                } else {
                    title_from_message(text)
                };
            }

            let effective_text = apply_before_send_modules(
                reader,
                writer,
                next,
                &enabled,
                &conversation.id,
                text,
                &attachment_ids,
            )?;
            let provider_text = if effective_text == text {
                None
            } else {
                Some(effective_text)
            };

            let mut pending = conversation.clone();
            pending.messages.push(Message {
                role: "user".to_string(),
                text: text.to_string(),
                provider_text,
                created_at: stamp,
                attachment_ids,
                module_usage: Vec::new(),
                response_elapsed_ms: 0,
                debug_trace: Vec::new(),
                live_trace: Vec::new(),
            });
            pending.updated_at = stamp;

            emit_event(
                writer,
                "marielle.chat.started",
                json!({"conversationId":pending.id}),
            )?;
            let initial_trace = emit_trace_entry(
                writer,
                &pending.id,
                "turn",
                "Turn started",
                "started",
                0,
                json!({}),
                None,
            )?;

            let system_prompt = effective_system_prompt(&private);
            let mut state = TurnState {
                version: 1,
                provider_conversation: pending.clone(),
                pending,
                module_usage: Vec::new(),
                debug_trace: Vec::new(),
                live_trace: vec![initial_trace],
                iteration: 0,
                started_at: stamp,
                model: settings.selected_model.clone(),
                system_prompt,
                callbacks: Vec::new(),
                continuations: Vec::new(),
                original_error: String::new(),
            };

            match run_provider_turn(
                reader,
                writer,
                next,
                &enabled,
                &api_key,
                &mut state,
                settings.debug_mode,
            ) {
                Ok(TurnLoopOutcome::Complete(answer)) => {
                    finish_turn(reader, writer, next, &enabled, state, answer)
                }
                Err(error) => {
                    if settings.debug_mode {
                        let response_elapsed_ms = now_ms().saturating_sub(state.started_at);
                        let _ = emit_event(
                            writer,
                            "marielle.chat.error",
                            json!({
                                "conversationId":state.pending.id,
                                "message":&error,
                                "responseElapsedMs":response_elapsed_ms,
                                "debugTrace":&state.debug_trace
                            }),
                        );
                    }
                    Err(error)
                }
            }
        }
        "chat.resume" => {
            request_vault_access(reader, writer, next)?;
            let params: ConversationIdParams = parse_params(&request.params, "chat.resume")?;
            let settings = load_settings(reader, writer, next)?;
            let api_key = get_secret(reader, writer, next, GEMINI_API_KEY)?
                .ok_or_else(|| "configure a Gemini API key first".to_string())?;
            let enabled = enabled_modules(reader, writer, next)?;
            let mut state = load_deferred_turn(reader, writer, next, &params.conversation_id)?;
            let now = now_ms();

            if state.callbacks.iter().all(|callback| callback.due_at > now) {
                return Ok(deferred_result(&state));
            }

            let enabled_ids = enabled
                .iter()
                .map(|module| module.manifest.id.as_str())
                .collect::<HashSet<_>>();
            let mut remaining = Vec::new();
            let callbacks = std::mem::take(&mut state.callbacks);
            for callback in callbacks {
                if callback.due_at > now {
                    remaining.push(callback);
                    continue;
                }
                if !enabled_ids.contains(callback.module_id.as_str()) {
                    return Err(format!(
                        "deferred module {} is no longer enabled",
                        callback.module_id
                    ));
                }
                let module = enabled
                    .iter()
                    .find(|module| module.manifest.id == callback.module_id)
                    .ok_or_else(|| format!("deferred module {} is unavailable", callback.module_id))?;
                let result = modules::call_module(
                    module,
                    "turn.deferred",
                    json!({
                        "conversationId":state.pending.id,
                        "continuationToken":callback.token,
                        "provider":"gemini",
                        "originalError":state.original_error
                    }),
                )?;
                if result
                    .get("continueProvider")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    if !modules::has_permission(module, "provider.continue") {
                        return Err(format!(
                            "module {} attempted to continue the provider without provider.continue",
                            module.manifest.id
                        ));
                    }
                    let continuation = result
                        .get("continuationText")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|value| !value.is_empty())
                        .ok_or_else(|| {
                            format!(
                                "module {} requested provider continuation without continuationText",
                                module.manifest.id
                            )
                        })?;
                    if continuation.chars().count() > modules::MAX_MODULE_HOOK_TEXT_CHARS {
                        return Err(format!(
                            "module {} returned an oversized deferred continuation",
                            module.manifest.id
                        ));
                    }
                    state.continuations.push(continuation.to_string());
                }
            }
            state.callbacks = remaining;

            if !state.callbacks.is_empty() {
                save_deferred_turn(reader, writer, next, &state)?;
                let result = deferred_result(&state);
                emit_event(
                    writer,
                    "marielle.chat.deferred",
                    json!({
                        "conversationId":state.pending.id,
                        "retryAfterMs":result["retryAfterMs"],
                        "status":result["status"]
                    }),
                )?;
                return Ok(result);
            }

            if state.continuations.is_empty() {
                let error = if state.original_error.trim().is_empty() {
                    "deferred provider error was not resumed by any module".to_string()
                } else {
                    state.original_error.clone()
                };
                let _ = delete_deferred_turn(reader, writer, next, &state.pending.id);
                return Err(error);
            }

            let continuation = state.continuations.join("\n\n");
            let hidden_stamp = now_ms();
            state.provider_conversation.messages.push(Message {
                role: "user".to_string(),
                text: continuation,
                provider_text: None,
                created_at: hidden_stamp,
                attachment_ids: Vec::new(),
                module_usage: Vec::new(),
                response_elapsed_ms: 0,
                debug_trace: Vec::new(),
                live_trace: Vec::new(),
            });
            state.provider_conversation.updated_at = hidden_stamp;
            state.continuations.clear();
            state.original_error.clear();
            let _ = delete_deferred_turn(reader, writer, next, &state.pending.id);

            state.live_trace.push(emit_trace_entry(
                writer,
                &state.pending.id,
                "deferred",
                "Deferred continuation resumed",
                "finished",
                0,
                json!({}),
                None,
            )?);
            emit_event(
                writer,
                "marielle.chat.resumed",
                json!({"conversationId":state.pending.id}),
            )?;

            match run_provider_turn(
                reader,
                writer,
                next,
                &enabled,
                &api_key,
                &mut state,
                settings.debug_mode,
            ) {
                Ok(TurnLoopOutcome::Complete(answer)) => {
                    finish_turn(reader, writer, next, &enabled, state, answer)
                }
                Err(error) => {
                    if settings.debug_mode {
                        let response_elapsed_ms = now_ms().saturating_sub(state.started_at);
                        let _ = emit_event(
                            writer,
                            "marielle.chat.error",
                            json!({
                                "conversationId":state.pending.id,
                                "message":&error,
                                "responseElapsedMs":response_elapsed_ms,
                                "debugTrace":&state.debug_trace
                            }),
                        );
                    }
                    Err(error)
                }
            }
        }
        "chat.status" => {
            request_vault_access(reader, writer, next)?;
            let params: ConversationIdParams = parse_params(&request.params, "chat.status")?;
            if !valid_conversation_id(&params.conversation_id) {
                return Err("conversation id is invalid".to_string());
            }
            let raw = get_document(
                reader,
                writer,
                next,
                &deferred_turn_key(&params.conversation_id),
            )?;
            if let Some(raw) = raw {
                let state: TurnState = serde_json::from_str(&raw)
                    .map_err(|error| format!("deferred turn state is invalid: {error}"))?;
                if state.version != 1 || state.pending.id != params.conversation_id {
                    return Err("deferred turn state is incompatible".to_string());
                }
                let (retry_after_ms, status_text) = deferred_wait(&state);
                Ok(json!({
                    "active":true,
                    "state":"deferred",
                    "retryAfterMs":retry_after_ms,
                    "status":status_text
                }))
            } else {
                Ok(json!({"active":false,"state":"idle"}))
            }
        }
        "chat.cancel" => {
            request_vault_access(reader, writer, next)?;
            let params: ConversationIdParams = parse_params(&request.params, "chat.cancel")?;
            let deferred = load_deferred_turn(reader, writer, next, &params.conversation_id).ok();
            if let Some(state) = deferred.as_ref() {
                save_conversation(reader, writer, next, &state.pending)?;
            }
            let cancelled = delete_deferred_turn(reader, writer, next, &params.conversation_id)?;
            if cancelled {
                emit_trace_entry(
                    writer,
                    &params.conversation_id,
                    "turn",
                    "Turn stopped",
                    "cancelled",
                    0,
                    json!({}),
                    None,
                )?;
                emit_event(
                    writer,
                    "marielle.chat.cancelled",
                    json!({"conversationId":params.conversation_id}),
                )?;
            }
            Ok(json!({"cancelled":cancelled}))
        }
        method => Err(format!("unsupported plugin method: {method}")),
    }
}

fn run() -> Result<(), String> {
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();

    write_frame(
        &mut stdout,
        &PluginHello {
            message_type: "plugin.hello",
            plugin_id: PLUGIN_ID,
            api_version: API_VERSION,
            plugin_version: PLUGIN_VERSION,
        },
    )?;

    let payload = read_frame(&mut stdin)?
        .ok_or_else(|| "host closed stream before host.ready".to_string())?;
    let ready: HostReady =
        serde_json::from_slice(&payload).map_err(|e| format!("invalid host.ready: {e}"))?;
    if ready.message_type != "host.ready"
        || ready.plugin_id != PLUGIN_ID
        || ready.api_version != API_VERSION
    {
        return Err("RemoteHand rejected Plugin API v1 startup contract".to_string());
    }

    const REQUIRED: &[&str] = &[
        "network.connect",
        "vault.secrets.read",
        "vault.secrets.write",
        "vault.documents.read",
        "vault.documents.write",
        "vault.blobs.read",
        "vault.blobs.write",
        "vault.access.request",
        "files.open",
        "clipboard.write",
        "storage.plugin",
    ];
    for permission in REQUIRED {
        if !ready
            .granted_permissions
            .iter()
            .any(|granted| granted == permission)
        {
            return Err(format!("RemoteHand did not grant required permission: {permission}"));
        }
    }

    let mut next_host_request_id = 0u64;
    while let Some(payload) = read_frame(&mut stdin)? {
        let request: HostRequest =
            serde_json::from_slice(&payload).map_err(|e| format!("invalid host request: {e}"))?;
        if request.message_type != "host.request" {
            return Err(format!(
                "unexpected Plugin API v1 message type: {}",
                request.message_type
            ));
        }
        let (ok, result, error) = match dispatch(
            &request,
            &mut stdin,
            &mut stdout,
            &mut next_host_request_id,
        ) {
            Ok(result) => (true, result, String::new()),
            Err(error) => {
                let _ = emit_event(
                    &mut stdout,
                    "marielle.chat.error",
                    json!({"message":error}),
                );
                (false, Value::Null, error)
            }
        };
        write_frame(
            &mut stdout,
            &PluginResponse {
                message_type: "plugin.response",
                request_id: request.request_id,
                ok,
                result,
                error,
            },
        )?;
    }
    Ok(())
}

fn main() {
    if let Err(error) = run() {
        eprintln!("RemoteHand Marielle Chat plugin failed: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pasted_attachment_base64_accepts_browser_padding() {
        let padded = STANDARD.encode(b"hello");
        assert!(padded.ends_with('='));
        let decoded = STANDARD
            .decode(&padded)
            .or_else(|_| STANDARD_NO_PAD.decode(&padded))
            .unwrap();
        assert_eq!(decoded, b"hello");
        assert_eq!(STANDARD_NO_PAD.encode(decoded), "aGVsbG8");
    }

    #[test]
    fn pasted_attachment_media_type_uses_existing_supported_types() {
        assert_eq!(
            normalize_pasted_media_type("shot.png", "image/png").unwrap(),
            "image/png"
        );
        assert_eq!(
            normalize_pasted_media_type("notes.md", "text/markdown").unwrap(),
            "text/plain"
        );
        assert_eq!(
            normalize_pasted_media_type("report.pdf", "").unwrap(),
            "application/pdf"
        );
        assert!(normalize_pasted_media_type("archive.zip", "application/zip").is_err());
        assert!(normalize_pasted_media_type("shot.png", "image/jpeg").is_err());
    }

    #[test]
    fn runtime_version_matches_manifest() {
        let manifest: Value =
            serde_json::from_str(include_str!("../plugin.json")).expect("parse plugin.json");
        assert_eq!(manifest["version"], PLUGIN_VERSION);
        assert_eq!(manifest["id"], PLUGIN_ID);
        assert_eq!(manifest["apiVersion"], API_VERSION);
        assert_eq!(modules::HOST_VERSION, PLUGIN_VERSION);
    }

    #[test]
    fn module_shell_command_limit_is_64k() {
        assert_eq!(MAX_MODULE_SHELL_COMMAND_CHARS, 64_000);
    }

    #[test]
    fn read_limited_retains_cap_but_drains_the_entire_stream() {
        let input = b"0123456789";
        let mut cursor = std::io::Cursor::new(input.to_vec());
        let (bytes, truncated) = read_limited(&mut cursor, 4).expect("read bounded output");

        assert_eq!(bytes, b"0123");
        assert!(truncated);
        assert_eq!(cursor.position(), input.len() as u64);
    }

    #[test]
    fn shell_output_above_retention_limit_does_not_block_the_job() {
        #[cfg(windows)]
        let command = "$chunk = 'x' * 4096; for ($i = 0; $i -lt 128; $i++) { [Console]::Out.Write($chunk) }; [Console]::Out.Write('output-finished')";
        #[cfg(not(windows))]
        let command = "i=0; while [ \"$i\" -lt 128 ]; do printf '%4096s' x; i=$((i+1)); done; printf output-finished";

        let result = shell_job_with_timeout(command, Duration::from_secs(5))
            .expect("large-output command should not block when output is truncated");
        assert_eq!(result["success"], true);
        assert_eq!(result["stdoutTruncated"], true);
        assert_eq!(result["stdout"].as_str().unwrap().len(), MAX_JOB_OUTPUT_BYTES);
    }

    #[test]
    fn shell_timeout_reports_captured_output_sizes() {
        #[cfg(windows)]
        let command = "Write-Output 'before-timeout'; Start-Sleep -Seconds 5";
        #[cfg(not(windows))]
        let command = "printf 'before-timeout\\n'; sleep 5";

        let error = shell_job_with_timeout(command, Duration::from_millis(100))
            .expect_err("long command should time out");
        assert!(error.contains("timeout"));
        assert!(error.contains("stdout captured:"));
        assert!(error.contains("stderr captured:"));
    }

    #[test]
    fn shell_result_contract_exposes_environment_fields() {
        let sample = json!({
            "kind":"shell",
            "shell":"powershell.exe",
            "platform":"windows",
            "exitCode":0,
            "success":true,
            "stdout":"",
            "stderr":"",
            "stdoutTruncated":false,
            "stderrTruncated":false
        });
        assert_eq!(sample["shell"], "powershell.exe");
        assert_eq!(sample["platform"], "windows");
    }

    #[test]
    fn before_send_job_requests_require_jobs_execute() {
        let module = modules::InstalledModule {
            manifest: modules::ModuleManifest {
                id: "test".to_string(),
                name: "Test".to_string(),
                version: "0.1.0".to_string(),
                api_version: modules::MODULE_API_VERSION,
                min_marielle_version: "0.2.0".to_string(),
                description: String::new(),
                permissions: vec!["messages.inspect".to_string()],
                runtime: modules::ModuleRuntime {
                    kind: "executable".to_string(),
                    entrypoints: std::collections::HashMap::new(),
                },
            },
            directory: PathBuf::new(),
        };
        assert!(!modules::has_permission(&module, "jobs.execute"));
    }

    #[test]
    fn module_activity_kind_uses_safe_host_labels() {
        assert_eq!(module_activity_kind(Some(&json!({"kind":"memory"}))), "memory");
        assert_eq!(module_activity_kind(Some(&json!({"kind":"file"}))), "file");
        assert_eq!(module_activity_kind(Some(&json!({"kind":"shell"}))), "shell");
        assert_eq!(module_activity_kind(Some(&json!({"kind":"http"}))), "network");
        assert_eq!(module_activity_kind(Some(&json!({"kind":"date"}))), "local");
        assert_eq!(module_activity_kind(Some(&json!({"kind":"custom"}))), "module");
        assert_eq!(module_activity_kind(None), "module");
    }

    #[test]
    fn chat2hand_live_trace_labels_show_control_command_categories() {
        assert_eq!(
            module_activity_label("chat2hand", Some(&json!({
                "kind":"file",
                "operation":"write",
                "traceLabel":"!job file read"
            }))),
            "!job file read"
        );
        assert_eq!(
            module_activity_label("chat2hand", Some(&json!({
                "kind":"shell",
                "command":"hostname",
                "traceLabel":"do-not-render-raw-module-label"
            }))),
            "!job shell"
        );
        assert_eq!(
            module_activity_label("chat2hand", Some(&json!({"kind":"shell","command":"hostname"}))),
            "!job shell"
        );
        assert_eq!(
            module_activity_label("chat2hand", Some(&json!({"kind":"file","operation":"read"}))),
            "!job file read"
        );
        assert_eq!(
            module_activity_label("chat2hand", Some(&json!({"kind":"file","operation":"write"}))),
            "!job file write"
        );
        assert_eq!(
            module_activity_label("chat2hand", Some(&json!({"kind":"memory","operation":"save"}))),
            "!job memory save"
        );
        assert_eq!(
            module_activity_label("another-module", Some(&json!({"kind":"shell","command":"hostname"}))),
            "shell"
        );
        assert_eq!(
            module_activity_label("chat2hand", Some(&json!({"kind":"file","operation":"unknown"}))),
            "!job file"
        );
    }

    #[test]
    fn module_usage_aggregates_safe_activity_counts() {
        let module = modules::InstalledModule {
            manifest: modules::ModuleManifest {
                id: "chat2hand".to_string(),
                name: "Chat2Hand".to_string(),
                version: "0.1.0".to_string(),
                api_version: modules::MODULE_API_VERSION,
                min_marielle_version: "0.2.0".to_string(),
                description: String::new(),
                permissions: Vec::new(),
                runtime: modules::ModuleRuntime {
                    kind: "executable".to_string(),
                    entrypoints: std::collections::HashMap::new(),
                },
            },
            directory: PathBuf::new(),
        };
        let mut usage = Vec::new();
        record_module_usage(&mut usage, &module, "memory", 7);
        record_module_usage(&mut usage, &module, "memory", 11);
        record_module_usage(&mut usage, &module, "shell", 13);
        assert_eq!(usage.len(), 1);
        assert_eq!(usage[0].count, 3);
        assert_eq!(usage[0].elapsed_ms, 31);
        assert_eq!(usage[0].activities[0].activity, "memory");
        assert_eq!(usage[0].activities[0].count, 2);
        assert_eq!(usage[0].activities[1].activity, "shell");
        assert_eq!(usage[0].activities[1].count, 1);
    }

    #[test]
    fn module_file_jobs_write_read_patch_and_verify() {
        let temp = std::env::temp_dir().join(format!(
            "marielle-file-job-test-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let file = temp.join("sample.txt");
        let module = modules::InstalledModule {
            manifest: modules::ModuleManifest {
                id: "test".to_string(),
                name: "Test".to_string(),
                version: "0.1.0".to_string(),
                api_version: modules::MODULE_API_VERSION,
                min_marielle_version: "0.3.0".to_string(),
                description: String::new(),
                permissions: vec![
                    "jobs.execute".to_string(),
                    "files.read".to_string(),
                    "files.write".to_string(),
                ],
                runtime: modules::ModuleRuntime {
                    kind: "executable".to_string(),
                    entrypoints: std::collections::HashMap::new(),
                },
            },
            directory: PathBuf::new(),
        };

        let mkdir = module_file_job(
            &module,
            &json!({"operation":"mkdir","path":temp.to_string_lossy()}),
        )
        .unwrap();
        assert_eq!(mkdir["verified"], true);

        let write = module_file_job(
            &module,
            &json!({
                "operation":"write",
                "path":file.to_string_lossy(),
                "content":"alpha\nbeta"
            }),
        )
        .unwrap();
        assert_eq!(write["verified"], true);

        let read = module_file_job(
            &module,
            &json!({"operation":"read","path":file.to_string_lossy()}),
        )
        .unwrap();
        assert_eq!(read["content"], "alpha\nbeta");

        let patch = module_file_job(
            &module,
            &json!({
                "operation":"patch",
                "path":file.to_string_lossy(),
                "old":"beta",
                "new":"gamma"
            }),
        )
        .unwrap();
        assert_eq!(patch["verified"], true);
        assert_eq!(patch["replacements"], 1);

        let final_text = fs::read_to_string(&file).unwrap();
        assert_eq!(final_text, "alpha\ngamma");
        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn module_file_jobs_return_structured_expected_failures() {
        let temp = std::env::temp_dir().join(format!(
            "marielle-file-job-missing-test-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let missing = temp.join("missing.txt");
        let module = modules::InstalledModule {
            manifest: modules::ModuleManifest {
                id: "test".to_string(),
                name: "Test".to_string(),
                version: "0.1.0".to_string(),
                api_version: modules::MODULE_API_VERSION,
                min_marielle_version: "0.3.0".to_string(),
                description: String::new(),
                permissions: vec![
                    "jobs.execute".to_string(),
                    "files.read".to_string(),
                    "files.write".to_string(),
                ],
                runtime: modules::ModuleRuntime {
                    kind: "executable".to_string(),
                    entrypoints: std::collections::HashMap::new(),
                },
            },
            directory: PathBuf::new(),
        };

        let read = module_file_job(
            &module,
            &json!({"operation":"read","path":missing.to_string_lossy()}),
        )
        .unwrap();
        assert_eq!(read["success"], false);
        assert_eq!(read["errorKind"], "notFound");

        let list = module_file_job(
            &module,
            &json!({"operation":"list","path":temp.to_string_lossy()}),
        )
        .unwrap();
        assert_eq!(list["success"], false);
        assert_eq!(list["errorKind"], "notFound");

        let patch = module_file_job(
            &module,
            &json!({
                "operation":"patch",
                "path":missing.to_string_lossy(),
                "old":"before",
                "new":"after"
            }),
        )
        .unwrap();
        assert_eq!(patch["success"], false);
        assert_eq!(patch["errorKind"], "notFound");

        fs::create_dir_all(&temp).unwrap();
        let existing = temp.join("existing.txt");
        fs::write(&existing, b"alpha beta gamma").unwrap();
        let missing_target = module_file_job(
            &module,
            &json!({
                "operation":"patch",
                "path":existing.to_string_lossy(),
                "old":"delta",
                "new":"omega"
            }),
        )
        .unwrap();
        assert_eq!(missing_target["success"], false);
        assert_eq!(missing_target["errorKind"], "targetNotFound");
        let _ = fs::remove_dir_all(&temp);
    }

    #[test]
    fn module_file_jobs_require_explicit_permissions() {
        let module = modules::InstalledModule {
            manifest: modules::ModuleManifest {
                id: "test".to_string(),
                name: "Test".to_string(),
                version: "0.1.0".to_string(),
                api_version: modules::MODULE_API_VERSION,
                min_marielle_version: "0.3.0".to_string(),
                description: String::new(),
                permissions: vec!["jobs.execute".to_string()],
                runtime: modules::ModuleRuntime {
                    kind: "executable".to_string(),
                    entrypoints: std::collections::HashMap::new(),
                },
            },
            directory: PathBuf::new(),
        };
        let error = module_file_job(
            &module,
            &json!({"operation":"read","path":"missing.txt"}),
        )
        .unwrap_err();
        assert!(error.contains("files.read"));
    }

    #[test]
    fn memory_history_keys_are_namespaced_per_module_and_key() {
        assert_eq!(
            module_memory_history_index_key("chat2hand", "preferences.shell"),
            "module/chat2hand/memory-history-index/preferences.shell"
        );
        assert_eq!(
            module_memory_history_value_key(
                "chat2hand",
                "preferences.shell",
                "1234-0"
            ),
            "module/chat2hand/memory-history/preferences.shell/1234-0"
        );
    }

    #[test]
    fn memory_history_entry_serializes_timestamp() {
        let entry = ModuleMemoryHistoryEntry {
            version_id: "1234-0".to_string(),
            replaced_at: 1234,
        };
        let value = serde_json::to_value(entry).expect("serialize history entry");
        assert_eq!(value["versionId"], "1234-0");
        assert_eq!(value["replacedAt"], 1234);
    }

    #[test]
    fn reply_timing_metadata_serializes_for_ui() {
        let message = Message {
            role: "assistant".to_string(),
            text: "Done".to_string(),
            provider_text: None,
            created_at: 1,
            attachment_ids: Vec::new(),
            module_usage: vec![ModuleUsage {
                module_id: "chat2hand".to_string(),
                module_name: "Chat2Hand".to_string(),
                count: 1,
                elapsed_ms: 14,
                activities: vec![ModuleActivityUsage {
                    activity: "memory".to_string(),
                    count: 1,
                }],
            }],
            response_elapsed_ms: 3800,
            debug_trace: vec![json!({
                "kind":"module",
                "elapsedMs":14,
                "jobElapsedMs":7
            })],
            live_trace: Vec::new(),
        };
        let value = serde_json::to_value(&message).expect("serialize message timing");
        assert_eq!(value["responseElapsedMs"], 3800);
        assert_eq!(value["moduleUsage"][0]["elapsedMs"], 14);
        assert_eq!(value["debugTrace"][0]["jobElapsedMs"], 7);
    }

    #[test]
    fn provider_error_status_extracts_http_status() {
        assert_eq!(
            provider_error_status("Gemini API 429 Too Many Requests: quota"),
            Some(429)
        );
        assert_eq!(provider_error_status("Gemini API: stream error"), None);
    }

    #[test]
    fn deferred_tokens_are_narrow_and_bounded() {
        assert!(valid_deferred_token("provider-retry:1"));
        assert!(!valid_deferred_token(""));
        assert!(!valid_deferred_token("contains spaces"));
        assert!(!valid_deferred_token(&"x".repeat(257)));
    }

    #[test]
    fn oversized_debug_trace_entry_is_compacted_before_storage() {
        let entry = json!({
            "kind":"provider",
            "iteration":7,
            "elapsedMs":1234,
            "input":"x".repeat(MAX_DEBUG_TRACE_ENTRY_BYTES * 2),
            "output":"done"
        });
        let compact = compact_debug_trace_entry(entry);
        assert_eq!(compact["kind"], "provider");
        assert_eq!(compact["iteration"], 7);
        assert_eq!(compact["truncated"], true);
        assert!(compact["originalBytes"].as_u64().unwrap_or_default() > MAX_DEBUG_TRACE_ENTRY_BYTES as u64);
        assert!(serialized_len(&compact) < MAX_DEBUG_TRACE_ENTRY_BYTES);
    }

    #[test]
    fn conversation_for_ui_drops_old_diagnostics_before_frame_limit() {
        let older = Message {
            role: "assistant".to_string(),
            text: "older".to_string(),
            provider_text: Some("hidden".to_string()),
            created_at: 1,
            attachment_ids: Vec::new(),
            module_usage: Vec::new(),
            response_elapsed_ms: 0,
            debug_trace: vec![json!({"payload":"x".repeat(MAX_UI_CONVERSATION_BYTES + 1024)})],
            live_trace: Vec::new(),
        };
        let latest = Message {
            role: "assistant".to_string(),
            text: "latest".to_string(),
            provider_text: Some("hidden".to_string()),
            created_at: 2,
            attachment_ids: Vec::new(),
            module_usage: Vec::new(),
            response_elapsed_ms: 0,
            debug_trace: vec![json!({"kind":"provider","iteration":2})],
            live_trace: vec![json!({"kind":"turn","state":"finished"})],
        };
        let conversation = Conversation {
            version: 1,
            id: "conv-ui".to_string(),
            title: "UI".to_string(),
            created_at: 1,
            updated_at: 2,
            messages: vec![older, latest],
        };
        let value = conversation_for_ui(&conversation).expect("conversation should compact");
        assert!(serialized_len(&value) < MAX_UI_CONVERSATION_BYTES);
        assert!(value["messages"][0].get("debugTrace").is_none());
        assert_eq!(value["messages"][1]["debugTrace"][0]["iteration"], 2);
        assert!(value["messages"][0].get("providerText").is_none());
        assert!(value["messages"][1].get("providerText").is_none());
    }

    #[test]
    fn oversized_live_trace_detail_is_compacted_before_emission() {
        let mut frame = Vec::new();
        let entry = emit_trace_entry(
            &mut frame,
            "chat-test",
            "provider",
            "Provider turn",
            "finished",
            1,
            json!({"provider":"gemini"}),
            Some(json!({"input":"x".repeat(MAX_LIVE_TRACE_DETAIL_BYTES * 4)})),
        )
        .expect("emit compact trace entry");

        assert_eq!(entry["detail"]["truncated"], true);
        assert!(entry["detail"]["originalBytes"].as_u64().unwrap_or_default()
            > MAX_LIVE_TRACE_DETAIL_BYTES as u64);
        assert!(serialized_len(&entry) < MAX_LIVE_TRACE_DETAIL_BYTES);
        let frame_length = u32::from_le_bytes(frame[0..4].try_into().unwrap()) as usize;
        assert_eq!(frame_length, frame.len() - 4);
        assert!(frame_length < MAX_LIVE_TRACE_DETAIL_BYTES);
    }

    #[test]
    fn conversation_for_ui_bounds_text_heavy_history_and_preserves_latest() {
        let messages = (0..50)
            .map(|index| Message {
                role: if index % 2 == 0 { "user" } else { "assistant" }.to_string(),
                text: if index == 49 {
                    "latest message remains visible".to_string()
                } else {
                    "x".repeat(MAX_MESSAGE_CHARS)
                },
                provider_text: Some("hidden provider text".to_string()),
                created_at: index as u64 + 1,
                attachment_ids: Vec::new(),
                module_usage: Vec::new(),
                response_elapsed_ms: 0,
                debug_trace: Vec::new(),
                live_trace: Vec::new(),
            })
            .collect();
        let conversation = Conversation {
            version: 1,
            id: "chat-large-ui".to_string(),
            title: "Large UI conversation".to_string(),
            created_at: 1,
            updated_at: 50,
            messages,
        };

        let value = conversation_for_ui(&conversation).expect("compact text-heavy conversation");
        assert!(serialized_len(&value) <= MAX_UI_CONVERSATION_BYTES);
        assert_eq!(
            value["messages"].as_array().unwrap().last().unwrap()["text"],
            "latest message remains visible"
        );
        assert_eq!(value["messages"][0]["text"], CONVERSATION_HISTORY_OMITTED_TEXT);
        assert!(value["messages"].as_array().unwrap().len() < conversation.messages.len());
        assert!(value["messages"].as_array().unwrap().iter().all(|message| {
            message.get("providerText").is_none()
        }));
    }

    #[test]
    fn oversized_conversation_save_request_is_compacted_and_preserves_latest() {
        let messages = (0..48)
            .map(|index| Message {
                role: if index % 2 == 0 { "user" } else { "assistant" }.to_string(),
                text: if index == 47 {
                    "latest message remains".to_string()
                } else {
                    r#"""#.repeat(MAX_MESSAGE_CHARS)
                },
                provider_text: None,
                created_at: index as u64 + 1,
                attachment_ids: Vec::new(),
                module_usage: Vec::new(),
                response_elapsed_ms: 0,
                debug_trace: Vec::new(),
                live_trace: Vec::new(),
            })
            .collect();
        let conversation = Conversation {
            version: 1,
            id: "chat-large-storage".to_string(),
            title: "Large storage conversation".to_string(),
            created_at: 1,
            updated_at: 48,
            messages,
        };

        assert!(conversation_document_set_frame_bytes(&conversation) > MAX_FRAME_BYTES);
        let stored = compact_conversation_for_storage(&conversation)
            .expect("compact conversation for Vault request");
        assert!(conversation_document_set_frame_bytes(&stored) <= MAX_FRAME_BYTES);
        assert_eq!(stored.messages.last().unwrap().text, "latest message remains");
        assert!(stored.messages.iter().any(is_history_omission_message));
    }

    #[test]
    fn trace_storage_bounds_drop_old_debug_entries_and_live_details() {
        let large = "x".repeat(MAX_DEBUG_TRACE_STORAGE_BYTES);
        let mut debug = vec![json!({"old":large}), json!({"new":"kept"})];
        trim_debug_trace(&mut debug);
        assert_eq!(debug.len(), 1);
        assert_eq!(debug[0]["new"], "kept");

        let detail = "y".repeat(MAX_LIVE_TRACE_STORAGE_BYTES);
        let mut live = vec![
            json!({"kind":"provider","label":"one","detail":detail}),
            json!({"kind":"turn","label":"two","state":"finished"})
        ];
        trim_live_trace_details(&mut live);
        assert!(live[0].get("detail").is_none());
        assert_eq!(live[0]["label"], "one");
        assert_eq!(live[1]["label"], "two");
    }

    #[test]
    fn deferred_storage_keeps_only_current_pending_message() {
        let message = Message {
            role: "user".to_string(),
            text: "current".to_string(),
            provider_text: None,
            created_at: 2,
            attachment_ids: Vec::new(),
            module_usage: Vec::new(),
            response_elapsed_ms: 0,
            debug_trace: Vec::new(),
            live_trace: Vec::new(),
        };
        let older = Message {
            created_at: 1,
            text: "older".to_string(),
            ..message.clone()
        };
        let conversation = Conversation {
            version: 1,
            id: "conv-test".to_string(),
            title: "Test".to_string(),
            created_at: 1,
            updated_at: 2,
            messages: vec![older, message.clone()],
        };
        let state = TurnState {
            version: 1,
            pending: conversation.clone(),
            provider_conversation: conversation,
            module_usage: Vec::new(),
            debug_trace: Vec::new(),
            live_trace: Vec::new(),
            iteration: 1,
            started_at: 1,
            model: "test".to_string(),
            system_prompt: "test".to_string(),
            callbacks: Vec::new(),
            continuations: Vec::new(),
            original_error: String::new(),
        };
        let compact = deferred_state_for_storage(&state);
        assert_eq!(compact.pending.messages.len(), 1);
        assert_eq!(compact.pending.messages[0].text, "current");
        assert!(compact.provider_conversation.messages.iter().all(|item| {
            item.debug_trace.is_empty() && item.live_trace.is_empty() && item.module_usage.is_empty()
        }));
    }

    #[test]
    fn deferred_wait_uses_earliest_callback() {
        let conversation = Conversation {
            version: 1,
            id: "chat-test".to_string(),
            title: "Test".to_string(),
            created_at: 1,
            updated_at: 1,
            messages: Vec::new(),
        };
        let now = now_ms();
        let state = TurnState {
            version: 1,
            pending: conversation.clone(),
            provider_conversation: conversation,
            module_usage: Vec::new(),
            debug_trace: Vec::new(),
            live_trace: Vec::new(),
            iteration: 0,
            started_at: now,
            model: "gemini-test".to_string(),
            system_prompt: String::new(),
            callbacks: vec![
                DeferredModuleCallback {
                    module_id: "later".to_string(),
                    due_at: now + 10_000,
                    token: "later".to_string(),
                    status_text: "Later".to_string(),
                },
                DeferredModuleCallback {
                    module_id: "first".to_string(),
                    due_at: now + 5_000,
                    token: "first".to_string(),
                    status_text: "First".to_string(),
                },
            ],
            continuations: Vec::new(),
            original_error: "error".to_string(),
        };
        let (wait, status) = deferred_wait(&state);
        assert!(wait <= 5_000);
        assert!(wait > 0);
        assert_eq!(status, "First");
    }

    #[test]
    fn debug_mode_defaults_off() {
        assert!(!Settings::default().debug_mode);
    }

    #[test]
    fn provider_only_text_is_not_returned_to_panel() {
        let conversation = Conversation {
            version: 1,
            id: "chat-test".to_string(),
            title: "Test".to_string(),
            created_at: 1,
            updated_at: 1,
            messages: vec![Message {
                role: "user".to_string(),
                text: "!example".to_string(),
                provider_text: Some("hidden provider bootstrap".to_string()),
                created_at: 1,
                attachment_ids: Vec::new(),
                module_usage: Vec::new(),
                response_elapsed_ms: 0,
                debug_trace: Vec::new(),
                live_trace: Vec::new(),
            }],
        };
        let value = conversation_for_ui(&conversation).expect("sanitize conversation");
        assert_eq!(value["messages"][0]["text"], "!example");
        assert!(value["messages"][0].get("providerText").is_none());
    }

    #[test]
    fn default_identity_is_marielle() {
        assert!(DEFAULT_SYSTEM_PROMPT.starts_with("You are Marielle."));
        assert!(DEFAULT_SYSTEM_PROMPT.contains("Do not describe yourself as an AI"));
        assert!(DEFAULT_SYSTEM_PROMPT.contains("Always identify yourself only as Marielle"));
        assert!(DEFAULT_SYSTEM_PROMPT.contains("whether you are an AI"));
    }

    #[test]
    fn ui_settings_default_to_visible_sidebar() {
        let settings = Settings::default();
        assert!(!settings.sidebar_collapsed);
        assert!(settings.read_aloud_voice.is_empty());
    }

    #[test]
    fn user_instructions_default_to_warm_and_helpful_companion() {
        assert_eq!(PrivateSettings::default().user_instructions, DEFAULT_USER_INSTRUCTIONS);
    }

    #[test]
    fn legacy_empty_private_settings_migrate_to_default_instructions() {
        let mut settings: PrivateSettings =
            serde_json::from_str(r#"{"userInstructions":""}"#).expect("parse legacy settings");
        assert_eq!(settings.version, 0);
        if settings.version < 2 {
            if settings.version == 0 && settings.user_instructions.trim().is_empty() {
                settings.user_instructions = default_user_instructions();
            }
            settings.version = 2;
        }
        assert_eq!(settings.version, 2);
        assert_eq!(settings.user_instructions, DEFAULT_USER_INSTRUCTIONS);
    }

    #[test]
    fn version_one_empty_private_settings_remain_empty() {
        let mut settings = PrivateSettings {
            version: 1,
            user_instructions: String::new(),
        };
        if settings.version < 2 {
            let prior_default = "Be a warm and helpful AI companion.";
            if (settings.version == 0 && settings.user_instructions.trim().is_empty())
                || settings.user_instructions.trim() == prior_default
            {
                settings.user_instructions = default_user_instructions();
            }
            settings.version = 2;
        }
        assert_eq!(settings.version, 2);
        assert!(settings.user_instructions.is_empty());
    }

    #[test]
    fn prior_default_instructions_migrate_to_companion_wording() {
        let mut settings = PrivateSettings {
            version: 1,
            user_instructions: "Be a warm and helpful AI companion.".to_string(),
        };
        if settings.version < 2
            && settings.user_instructions.trim() == "Be a warm and helpful AI companion."
        {
            settings.version = 2;
            settings.user_instructions = default_user_instructions();
        }
        assert_eq!(settings.version, 2);
        assert_eq!(settings.user_instructions, "Be a warm and helpful companion.");
    }

    #[test]
    fn user_instructions_layer_after_identity() {
        let prompt = effective_system_prompt(&PrivateSettings {
            version: 2,
            user_instructions: "Prefer concise answers.".to_string(),
        });
        assert!(prompt.starts_with(DEFAULT_SYSTEM_PROMPT));
        assert!(prompt.contains("Additional user instructions:"));
        assert!(prompt.ends_with("Prefer concise answers."));
    }

    #[test]
    fn validates_model_ids() {
        assert!(valid_model_id("gemini-3.6-flash"));
        assert!(valid_model_id("gemini-3.1-pro-preview"));
        assert!(!valid_model_id("models/gemini-3.6-flash"));
        assert!(!valid_model_id("../escape"));
    }

    #[test]
    fn builds_titles_from_first_message() {
        assert_eq!(title_from_message("  hello   world  "), "hello world");
        assert_eq!(title_from_message("   "), "New chat");
    }

    #[test]
    fn attachment_pick_defaults_and_caps_are_valid() {
        let default_params: AttachmentPickParams =
            serde_json::from_value(json!({})).unwrap();
        assert_eq!(default_params.max_count, 0);
        let requested: AttachmentPickParams =
            serde_json::from_value(json!({"maxCount": 3})).unwrap();
        assert_eq!(requested.max_count, 3);
        assert_eq!(requested.max_count.min(MAX_ATTACHMENTS_PER_MESSAGE), 3);
    }

    #[test]
    fn validates_attachment_types_and_limits() {
        assert_eq!(
            attachment_mime_type(Path::new("photo.png")).unwrap(),
            "image/png"
        );
        assert_eq!(
            attachment_mime_type(Path::new("document.pdf")).unwrap(),
            "application/pdf"
        );
        assert_eq!(
            attachment_mime_type(Path::new("script.rs")).unwrap(),
            "text/plain"
        );
        assert!(attachment_mime_type(Path::new("archive.zip")).is_err());

        let attachment = Attachment {
            id: "att-123".to_string(),
            name: "photo.png".to_string(),
            media_type: "image/png".to_string(),
            size: 1024,
            blob_key: "attachment/att-123".to_string(),
            created_at: 1,
        };
        assert!(validate_attachment(&attachment).is_ok());
    }

    #[test]
    fn validates_conversation_ids() {
        assert!(valid_conversation_id("chat-123-42"));
        assert!(!valid_conversation_id("../chat"));
        assert!(!valid_conversation_id("chat/123"));
    }
}
