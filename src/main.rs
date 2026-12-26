use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Multipart, Path, State},
    http::{HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    path::{Path as FsPath, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncWriteExt},
};

const MEMBERS: &[(&str, &str, &str)] = &[
    ("月縞澪", "35・課長", "閱讀、檢討組"),
    ("櫻峰爽子", "17・美術部長", "閱讀、檢討組"),
    ("獨樂川月奈", "31・國語教師", "閱讀、檢討組"),
    ("陰戶操奈子", "35・三環巫師兼文學女教師", "閱讀、檢討組"),
    ("橫浦里絵", "16・圖書委員", "閱讀、檢討組"),
    ("劉川莉央", "32・旅行作家", "編輯部"),
    ("霧島蒼", "28・輕小說作家", "編輯部"),
    ("總撰寫", "輕小說主筆", "總撰寫"),
];

/// Windows `std::fs::canonicalize` returns `\\?\C:\...` extended paths,
/// which llama.cpp's GGUF reader cannot open. Strip the prefix for external tools and UI.
fn clean_win_path(raw: &str) -> String {
    #[cfg(windows)]
    if let Some(rest) = raw.strip_prefix(r"\\?\") {
        if let Some(unc) = rest.strip_prefix("UNC\\") {
            return format!(r"\\{}", unc);
        }
        return rest.to_owned();
    }
    raw.to_owned()
}

#[derive(Clone, Default)]
struct LlamaFlags {
    extra: Vec<String>,
}

/// Different llama.cpp builds use different conversation flags:
/// older builds use `-no-cnv`, newer builds use `--single-turn` and removed `-no-cnv`.
/// Probe `--help` once per binary so generation works across versions.
fn detect_llama_flags(llama_cli: &str) -> LlamaFlags {
    let mut flags = LlamaFlags::default();
    let help = Command::new(llama_cli)
        .arg("--help")
        .output()
        .map(|output| {
            format!(
                "{}{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            )
        })
        .unwrap_or_default();
    if help.contains("--single-turn") {
        flags.extra.push("--single-turn".to_owned());
    } else if help.contains("-no-cnv") {
        flags.extra.push("-no-cnv".to_owned());
    }
    if help.contains("--no-display-prompt") {
        flags.extra.push("--no-display-prompt".to_owned());
    }
    if help.contains("--reasoning-budget") {
        flags.extra.push("--reasoning-budget".to_owned());
        flags.extra.push("0".to_owned());
    }
    flags
}

/// Strip llama.cpp CLI banners, echoed prompts, thinking blocks (`[Start thinking]...[End thinking]`
/// and `<think>...</think>`), and trailing speed stats so only story/review text is returned.
fn clean_llama_output(raw: &str) -> String {
    let mut text = raw.replace("\r\n", "\n");

    // 1. If llama-cli printed `[End thinking]` (or `</think>`), keep everything after the last one.
    for marker in ["[End thinking]", "</think>"] {
        if let Some(idx) = text.rfind(marker) {
            text = text[idx + marker.len()..].to_owned();
        }
    }

    // 2. If an unclosed `[Start thinking]` or `<think>` remains (hit n_predict mid-thought),
    // drop everything from that marker onward so English reasoning never leaks into chapters.
    for marker in ["[Start thinking]", "<think>"] {
        if let Some(idx) = text.find(marker) {
            text = text[..idx].to_owned();
        }
    }

    // 3. Remove trailing llama-cli stats / exit prompt (`[ Prompt: ... ]`, `>`, `Exiting...`).
    if let Some(idx) = text.rfind("[ Prompt:") {
        text = text[..idx].to_owned();
    }
    let lines: Vec<&str> = text.lines().collect();
    let mut end = lines.len();
    while end > 0 {
        let trimmed = lines[end - 1].trim();
        if trimmed.is_empty() || trimmed == ">" || trimmed == "Exiting..." || trimmed == "(End)" {
            end -= 1;
        } else {
            break;
        }
    }
    let mut start = 0;
    // Skip leading llama-cli banner / echoed prompt if present.
    let has_banner = lines[..end].iter().any(|l| {
        let t = l.trim();
        t.starts_with("Loading model")
            || t.starts_with("available commands:")
            || (t.starts_with("build") && t.contains(':'))
    });
    if has_banner {
        // After banner + echoed prompt, llama-cli usually prints a blank line before the answer,
        // or starts directly after `> ...` echoed prompt lines.
        if let Some(cmd_idx) = lines[..end]
            .iter()
            .position(|l| l.trim().starts_with("available commands:"))
        {
            start = cmd_idx + 1;
            while start < end && !lines[start].trim().is_empty() {
                start += 1;
            }
            while start < end && lines[start].trim().is_empty() {
                start += 1;
            }
            // Skip echoed prompt block if it begins with `> `
            if start < end && lines[start].trim_start().starts_with("> ") {
                while start < end && !lines[start].trim().is_empty() {
                    start += 1;
                }
            }
        }
    }
    let mut out = lines[start..end].join("\n").trim().to_owned();
    // Strip accidental `[輸出]` echo if present
    if let Some(idx) = out.rfind("[輸出]") {
        let after = out[idx + "[輸出]".len()..].trim();
        if !after.is_empty() {
            out = after.to_owned();
        }
    }
    out
}

fn language_spec(code: Option<&str>) -> (&'static str, &'static str) {
    match code.unwrap_or("zh-TW").trim() {
        "zh-CN" => (
            "简体中文",
            "【语言强制规定】全程只能使用简体中文输出正文或检讨意见，禁止输出英文思考过程、英文标题或英文分析。",
        ),
        "ja" => (
            "日本語",
            "【言語指定】必ず日本語のみで出力してください。英語の思考過程や説明を出力しないでください。",
        ),
        "en" => (
            "English",
            "[Language Requirement] Write the entire output strictly in natural English. Do not include internal thinking traces.",
        ),
        _ => (
            "繁體中文（台灣用語）",
            "【語言強制規定】全程必須只使用繁體中文（台灣用語）輸出正文或檢討意見，禁止輸出英文思考過程（Thinking Process）、英文標題或英文分析。",
        ),
    }
}

#[derive(Clone)]
struct AppState {
    root: PathBuf,
    settings: Arc<Mutex<Settings>>,
    cli_flags: Arc<Mutex<std::collections::HashMap<String, LlamaFlags>>>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Settings {
    model_path: Option<String>,
    vault_path: Option<String>,
    llama_cli_path: Option<String>,
    gpu_layers: Option<i32>,
    ctx_size: Option<u32>,
    temperature: Option<f32>,
    repeat_penalty: Option<f32>,
    top_p: Option<f32>,
}

#[derive(Serialize)]
struct Chapter {
    id: String,
    title: String,
    content: String,
    words: usize,
    updated: Option<u64>,
    status: String,
    order: Option<u32>,
}

#[derive(Deserialize)]
struct NewChapter {
    title: String,
    content: Option<String>,
}

#[derive(Deserialize)]
struct SaveChapter {
    title: String,
    content: String,
}

#[derive(Deserialize)]
struct SelectModel {
    path: String,
}

#[derive(Deserialize)]
struct SetVault {
    path: String,
}

#[derive(Deserialize)]
struct GenerateRequest {
    title: String,
    brief: String,
    context: Option<String>,
    skill: Option<String>,
    stage: Option<String>,
    length: Option<u32>,
    rating: Option<String>,
    language: Option<String>,
    temperature: Option<f32>,
    ctx_size: Option<u32>,
    repeat_penalty: Option<f32>,
    top_p: Option<f32>,
}

#[derive(Deserialize)]
struct VaultFile {
    path: String,
}

#[derive(Deserialize)]
struct NewSkill {
    name: String,
    content: String,
}

#[tokio::main]
async fn main() {
    let address = std::env::args()
        .skip_while(|arg| arg != "web")
        .nth(1)
        .unwrap_or_else(|| "127.0.0.1:3000".to_owned());
    let address = address
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_end_matches('/')
        .to_owned();
    let root = std::env::var_os("STUDIO_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("studio-data"));
    if let Err(error) = fs::create_dir_all(root.join("chapters")).await {
        eprintln!("無法建立工作室資料夾：{error}");
        std::process::exit(1);
    }
    let settings = match read_settings(&root).await {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("無法讀取工作室設定：{error}");
            std::process::exit(1);
        }
    };
    let state = AppState {
        root,
        settings: Arc::new(Mutex::new(settings)),
        cli_flags: Arc::new(Mutex::new(std::collections::HashMap::new())),
    };
    let app = Router::new()
        .route("/", get(index))
        .route("/api/health", get(|| async { Json(json!({"ok": true})) }))
        .route("/api/workspace", get(workspace))
        .route("/api/chapter", post(create_chapter))
        .route(
            "/api/chapter/{id}",
            put(save_chapter).delete(delete_chapter),
        )
        .route("/api/chapter/{id}/status", post(set_chapter_status))
        .route("/api/chapter/order", post(set_chapter_order))
        .route(
            "/api/model/upload",
            post(upload_model).layer(DefaultBodyLimit::disable()),
        )
        .route("/api/models", get(list_models))
        .route("/api/model/select", post(select_model))
        .route("/api/settings/runtime", post(update_runtime_settings))
        .route("/api/generate", post(generate))
        .route("/api/bible", get(get_bible).put(save_bible))
        .route("/api/vault", post(set_vault))
        .route("/api/vault/notes", get(vault_notes))
        .route("/api/vault/import", post(import_vault_note))
        .route("/api/vault/export", post(export_chapter))
        .route("/api/skills", get(skills).post(create_skill))
        .with_state(state);
    let listener = match tokio::net::TcpListener::bind(&address).await {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("無法監聽 {address}：{error}");
            std::process::exit(1);
        }
    };
    println!("Rust Writing Studio 網頁版：http://{address}");

    let browser_url = format!("http://{address}");
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", &browser_url])
        .spawn();
    #[cfg(not(target_os = "windows"))]
    let _ = std::process::Command::new("xdg-open")
        .arg(&browser_url)
        .spawn();
    if let Err(error) = axum::serve(listener, app).await {
        eprintln!("網站伺服器停止：{error}");
    }
}

async fn index() -> Html<&'static str> {
    Html(include_str!("../web/index.html"))
}

async fn read_settings(root: &FsPath) -> Result<Settings, std::io::Error> {
    let path = root.join("settings.json");
    let mut settings: Settings = match fs::read(path).await {
        Ok(contents) => serde_json::from_slice(&contents)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(error) => Err(error),
    }?;
    settings.model_path = settings.model_path.map(|v| clean_win_path(&v));
    settings.vault_path = settings.vault_path.map(|v| clean_win_path(&v));
    settings.llama_cli_path = settings.llama_cli_path.map(|v| clean_win_path(&v));
    Ok(settings)
}

async fn persist_settings(state: &AppState, settings: &Settings) -> Result<(), ApiError> {
    let bytes = serde_json::to_vec_pretty(settings).map_err(ApiError::internal)?;
    fs::write(state.root.join("settings.json"), bytes)
        .await
        .map_err(ApiError::internal)
}

fn chapter_meta_path(root: &FsPath) -> PathBuf {
    root.join("chapter_meta.json")
}

async fn read_chapter_meta(root: &FsPath) -> serde_json::Map<String, Value> {
    let path = chapter_meta_path(root);
    match fs::read(&path).await {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default(),
        Err(_) => serde_json::Map::new(),
    }
}

async fn persist_chapter_meta(root: &FsPath, meta: &serde_json::Map<String, Value>) -> Result<(), ApiError> {
    let bytes = serde_json::to_vec_pretty(meta).map_err(ApiError::internal)?;
    fs::write(chapter_meta_path(root), bytes)
        .await
        .map_err(ApiError::internal)
}

fn normalize_status(value: &str) -> String {
    match value {
        "review" => "review".to_owned(),
        "final" => "final".to_owned(),
        _ => "draft".to_owned(),
    }
}

async fn read_bible(root: &FsPath) -> String {
    fs::read_to_string(root.join("bible.md")).await.unwrap_or_default()
}

async fn workspace(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let mut entries = fs::read_dir(state.root.join("chapters"))
        .await
        .map_err(ApiError::internal)?;
    let meta = read_chapter_meta(&state.root).await;
    let mut chapters = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(ApiError::internal)? {
        if entry.path().extension().is_some_and(|ext| ext == "md") {
            let content = fs::read_to_string(entry.path())
                .await
                .map_err(ApiError::internal)?;
            let metadata = entry.metadata().await.map_err(ApiError::internal)?;
            let id = entry
                .path()
                .file_stem()
                .and_then(|stem| stem.to_str())
                .unwrap_or_default()
                .to_owned();
            let entry_meta = meta.get(&id);
            let status = entry_meta
                .and_then(|v| v.get("status"))
                .and_then(|v| v.as_str())
                .map(normalize_status)
                .unwrap_or_else(|| "draft".to_owned());
            let order = entry_meta
                .and_then(|v| v.get("order"))
                .and_then(|v| v.as_u64())
                .map(|v| v as u32);
            chapters.push(Chapter {
                title: content
                    .lines()
                    .next()
                    .unwrap_or("未命名章節")
                    .trim_start_matches('#')
                    .trim()
                    .to_owned(),
                id,
                words: content.chars().filter(|ch| !ch.is_whitespace()).count(),
                updated: metadata
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map(|duration| duration.as_secs()),
                status,
                order,
                content,
            });
        }
    }
    // Manual order first; unordered chapters keep creation order (id ascending), then modified time.
    chapters.sort_by(|left, right| {
        left.order
            .unwrap_or(u32::MAX)
            .cmp(&right.order.unwrap_or(u32::MAX))
            .then_with(|| left.id.cmp(&right.id))
            .then_with(|| right.updated.cmp(&left.updated))
    });
    let settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    let bible = read_bible(&state.root).await;
    Ok(Json(json!({
        "chapters": chapters,
        "members": MEMBERS.iter().map(|(name, role, group)| json!({
            "name": name, "role": role, "group": group
        })).collect::<Vec<_>>(),
        "settings": settings,
        "workspace": state.root.to_string_lossy(),
        "bible": bible,
    })))
}

async fn create_chapter(
    State(state): State<AppState>,
    Json(request): Json<NewChapter>,
) -> Result<Json<Chapter>, ApiError> {
    let title = request.title.trim();
    if title.is_empty() || title.chars().count() > 120 {
        return Err(ApiError::bad_request(
            "章節標題不可空白，且需在 120 字以內。",
        ));
    }
    let id = format!("chapter-{}", now_millis());
    let content = request
        .content
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| format!("# {title}\n\n"));
    let path = chapter_path(&state, &id)?;
    fs::write(&path, &content)
        .await
        .map_err(ApiError::internal)?;
    let mut meta = read_chapter_meta(&state.root).await;
    let next_order = meta
        .values()
        .filter_map(|v| v.get("order").and_then(|o| o.as_u64()))
        .max()
        .map(|m| m + 1)
        .unwrap_or(0) as u32;
    meta.insert(id.clone(), json!({"status":"draft", "order": next_order}));
    let _ = persist_chapter_meta(&state.root, &meta).await;
    Ok(Json(Chapter {
        id,
        title: title.to_owned(),
        words: content.chars().filter(|ch| !ch.is_whitespace()).count(),
        content,
        updated: Some(now_seconds()),
        status: "draft".to_owned(),
        order: Some(next_order),
    }))
}

async fn save_chapter(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<SaveChapter>,
) -> Result<Json<Value>, ApiError> {
    let title = request.title.trim();
    if title.is_empty() || title.chars().count() > 120 {
        return Err(ApiError::bad_request(
            "章節標題不可空白，且需在 120 字以內。",
        ));
    }
    let path = chapter_path(&state, &id)?;
    let content = format!(
        "# {title}\n\n{}",
        request.content.trim_start_matches('#').trim_start()
    );
    fs::write(path, &content)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({
        "ok": true,
        "words": content.chars().filter(|ch| !ch.is_whitespace()).count(),
        "updated": now_seconds()
    })))
}

#[derive(Deserialize)]
struct StatusRequest {
    status: String,
}

async fn delete_chapter(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let path = chapter_path(&state, &id)?;
    match fs::remove_file(&path).await {
        Ok(()) => {
            let mut meta = read_chapter_meta(&state.root).await;
            meta.remove(&id);
            let _ = persist_chapter_meta(&state.root, &meta).await;
            Ok(Json(json!({ "ok": true })))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(ApiError::bad_request("章節不存在或已被刪除。"))
        }
        Err(error) => Err(ApiError::internal(error)),
    }
}

async fn set_chapter_status(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<StatusRequest>,
) -> Result<Json<Value>, ApiError> {
    let _ = chapter_path(&state, &id)?;
    let status = normalize_status(request.status.trim());
    let mut meta = read_chapter_meta(&state.root).await;
    let entry = meta.entry(id.clone()).or_insert_with(|| json!({}));
    if let Some(obj) = entry.as_object_mut() {
        obj.insert("status".to_owned(), Value::String(status.clone()));
    }
    persist_chapter_meta(&state.root, &meta).await?;
    Ok(Json(json!({"ok": true, "id": id, "status": status})))
}

#[derive(Deserialize)]
struct ChapterOrderRequest {
    ids: Vec<String>,
}

async fn set_chapter_order(
    State(state): State<AppState>,
    Json(request): Json<ChapterOrderRequest>,
) -> Result<Json<Value>, ApiError> {
    let mut entries = fs::read_dir(state.root.join("chapters"))
        .await
        .map_err(ApiError::internal)?;
    let mut existing = std::collections::HashSet::new();
    while let Some(entry) = entries.next_entry().await.map_err(ApiError::internal)? {
        if entry.path().extension().is_some_and(|ext| ext == "md") {
            if let Some(id) = entry.path().file_stem().and_then(|stem| stem.to_str()) {
                existing.insert(id.to_owned());
            }
        }
    }
    let mut meta = read_chapter_meta(&state.root).await;
    for (index, id) in request.ids.iter().enumerate() {
        chapter_path(&state, id)?;
        if !existing.contains(id) {
            return Err(ApiError::bad_request(format!("找不到章節：{id}")));
        }
        let entry = meta.entry(id.clone()).or_insert_with(|| json!({}));
        if let Some(obj) = entry.as_object_mut() {
            obj.insert("order".to_owned(), json!(index));
        }
    }
    persist_chapter_meta(&state.root, &meta).await?;
    Ok(Json(json!({"ok": true, "ids": request.ids})))
}

async fn get_bible(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({"bible": read_bible(&state.root).await})))
}

#[derive(Deserialize)]
struct BibleRequest {
    bible: String,
}

async fn save_bible(
    State(state): State<AppState>,
    Json(request): Json<BibleRequest>,
) -> Result<Json<Value>, ApiError> {
    if request.bible.len() > 200_000 {
        return Err(ApiError::bad_request("故事聖經內容過長（上限 200,000 字元）。"));
    }
    fs::write(state.root.join("bible.md"), request.bible)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({"ok": true})))
}

fn chapter_path(state: &AppState, id: &str) -> Result<PathBuf, ApiError> {
    if id.is_empty() || !id.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-') {
        return Err(ApiError::bad_request("無效的章節識別碼。"));
    }
    Ok(state.root.join("chapters").join(format!("{id}.md")))
}

async fn select_model(
    State(state): State<AppState>,
    Json(request): Json<SelectModel>,
) -> Result<Json<Value>, ApiError> {
    let raw = request.path.trim();
    // Allow selecting by filename only when the file already sits in studio-data/models.
    let path = {
        let candidate = FsPath::new(raw);
        match candidate.parent() {
            None => state.root.join("models").join(raw),
            Some(parent) if parent.as_os_str().is_empty() => state.root.join("models").join(raw),
            _ => candidate.to_path_buf(),
        }
    };
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("gguf"))
    {
        return Err(ApiError::bad_request("模型檔案必須使用 .gguf 副檔名。"));
    }
    let canonical = fs::canonicalize(path)
        .await
        .map_err(|error| ApiError::bad_request(format!("找不到模型檔案：{error}")))?;
    let metadata = fs::metadata(&canonical).await.map_err(ApiError::internal)?;
    if !metadata.is_file() || metadata.len() < 10_000_000 {
        return Err(ApiError::bad_request(
            "模型檔案無效或明顯不完整（4B GGUF 通常大於 2GB）；請重新下載完整模型。",
        ));
    }
    let mut model_file = fs::File::open(&canonical)
        .await
        .map_err(ApiError::internal)?;
    let mut magic = [0; 4];
    model_file
        .read_exact(&mut magic)
        .await
        .map_err(ApiError::internal)?;
    if &magic != b"GGUF" {
        return Err(ApiError::bad_request(
            "模型檔案標頭不是 GGUF；請確認檔案完整且格式正確。",
        ));
    }
    let display_path = clean_win_path(&canonical.to_string_lossy());
    let mut settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    settings.model_path = Some(display_path.clone());
    persist_settings(&state, &settings).await?;
    *state.settings.lock().map_err(ApiError::internal)? = settings;
    Ok(Json(json!({
        "ok": true,
        "path": display_path,
        "size": metadata.len(),
        "message": "GGUF 已設定；推論時會交由 llama-cli 載入。"
    })))
}

async fn list_models(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let directory = state.root.join("models");
    let mut models = Vec::new();
    if let Ok(mut entries) = fs::read_dir(&directory).await {
        while let Ok(Some(entry)) = entries.next_entry().await {
            let path = entry.path();
            if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("gguf")) {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name.ends_with(".part") || name.starts_with('.') {
                    continue;
                }
                let metadata = entry.metadata().await.ok();
                models.push(json!({
                    "name": name,
                    "path": clean_win_path(&path.to_string_lossy()),
                    "size": metadata.as_ref().map(|m| m.len()).unwrap_or(0),
                    "updated": metadata
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map(|d| d.as_secs())
                }));
            }
        }
    }
    models.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(Json(json!({ "directory": clean_win_path(&directory.to_string_lossy()), "models": models })))
}

async fn upload_model(
    State(state): State<AppState>,
    mut multipart: Multipart,
) -> Result<Json<Value>, ApiError> {
    let mut target: Option<PathBuf> = None;
    while let Some(field) = multipart
        .next_field()
        .await
        .map_err(|error| ApiError::bad_request(error.to_string()))?
    {
        let filename = field.file_name().unwrap_or("model.gguf").to_owned();
        if !filename.to_ascii_lowercase().ends_with(".gguf") {
            return Err(ApiError::bad_request("只接受 .gguf 模型檔案。"));
        }
        let safe_name = filename
            .chars()
            .filter(|ch| ch.is_alphanumeric() || matches!(ch, '.' | '_' | '-'))
            .collect::<String>();
        if safe_name.is_empty() || safe_name == ".gguf" {
            return Err(ApiError::bad_request("模型檔名無效。"));
        }
        let directory = state.root.join("models");
        fs::create_dir_all(&directory)
            .await
            .map_err(ApiError::internal)?;
        let path = directory.join(&safe_name);
        let temp_path = directory.join(format!("{safe_name}.part"));
        let mut file = fs::File::create(&temp_path).await.map_err(ApiError::internal)?;
        let mut bytes_written = 0u64;
        let mut field = field;
        let mut failure: Option<ApiError> = None;
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|error| ApiError::bad_request(error.to_string()))?
        {
            bytes_written += chunk.len() as u64;
            if bytes_written > 20 * 1024 * 1024 * 1024 {
                failure = Some(ApiError::bad_request("模型檔案不可超過 20 GB。"));
                break;
            }
            if let Err(error) = file.write_all(&chunk).await {
                failure = Some(ApiError::internal(error));
                break;
            }
        }
        if let Err(error) = file.flush().await {
            failure = Some(ApiError::internal(error));
        }
        drop(file);
        if let Some(error) = failure {
            let _ = fs::remove_file(&temp_path).await;
            return Err(error);
        }
        if bytes_written < 10_000_000 {
            let _ = fs::remove_file(&temp_path).await;
            return Err(ApiError::bad_request(
                "上傳檔案太小或中斷，無法作為 GGUF 模型；原有的本機模型未被覆蓋。",
            ));
        }
        let mut header = [0; 4];
        let mut check = fs::File::open(&temp_path).await.map_err(ApiError::internal)?;
        check.read_exact(&mut header).await.map_err(ApiError::internal)?;
        if &header != b"GGUF" {
            let _ = fs::remove_file(&temp_path).await;
            return Err(ApiError::bad_request(
                "檔案標頭不是 GGUF；原有的本機模型未被覆蓋。",
            ));
        }
        if let Err(error) = fs::rename(&temp_path, &path).await {
            let _ = fs::remove_file(&temp_path).await;
            return Err(ApiError::internal(error));
        }
        target = Some(path);
    }
    let path = target.ok_or_else(|| ApiError::bad_request("請選擇 GGUF 檔案。"))?;
    let response = select_model(
        State(state),
        Json(SelectModel {
            path: path.to_string_lossy().into_owned(),
        }),
    )
    .await?;
    Ok(response)
}

#[derive(Deserialize)]
struct UpdateRuntimeSettings {
    llama_cli_path: Option<String>,
    gpu_layers: Option<i32>,
    ctx_size: Option<u32>,
    temperature: Option<f32>,
    repeat_penalty: Option<f32>,
    top_p: Option<f32>,
}

async fn update_runtime_settings(
    State(state): State<AppState>,
    Json(request): Json<UpdateRuntimeSettings>,
) -> Result<Json<Value>, ApiError> {
    let mut settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    if let Some(path) = request.llama_cli_path {
        let trimmed = path.trim().to_owned();
        settings.llama_cli_path = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        };
    }
    if let Some(layers) = request.gpu_layers {
        settings.gpu_layers = Some(layers.clamp(0, 999));
    }
    if let Some(v) = request.ctx_size { settings.ctx_size = Some(v.clamp(2048, 32768)); }
    if let Some(v) = request.temperature { settings.temperature = Some(v.clamp(0.1, 1.5)); }
    if let Some(v) = request.repeat_penalty { settings.repeat_penalty = Some(v.clamp(0.8, 2.0)); }
    if let Some(v) = request.top_p { settings.top_p = Some(v.clamp(0.1, 1.0)); }
    persist_settings(&state, &settings).await?;
    *state.settings.lock().map_err(ApiError::internal)? = settings.clone();
    Ok(Json(json!({
        "ok": true,
        "settings": settings
    })))
}

async fn generate(
    State(state): State<AppState>,
    Json(request): Json<GenerateRequest>,
) -> Result<Json<Value>, ApiError> {
    if request.brief.trim().is_empty() {
        return Err(ApiError::bad_request("請先輸入本次創作的核心構想。"));
    }
    let settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    let model = clean_win_path(&settings.model_path.ok_or_else(|| {
        ApiError::bad_request("尚未設定 GGUF 模型，請先到「模型與知識庫」頁面載入模型。")
    })?);
    {
        let path = FsPath::new(&model);
        let meta = fs::metadata(&path).await.map_err(|error| {
            ApiError::bad_request(format!("找不到模型檔案：{model}（{error}）"))
        })?;
        if !meta.is_file() || meta.len() < 10_000_000 {
            return Err(ApiError::bad_request(format!(
                "模型檔案明顯不完整（目前僅 {:.1} MB，4B GGUF 應大於 2GB）：{}。請重新下載完整模型後再按「設定模型路徑」。",
                meta.len() as f64 / 1_000_000.0,
                model
            )));
        }
    }
    let skill_id = request.skill.as_deref().unwrap_or("chapter");
    let skill = match skill_id {
        "chapter" | "outline" | "dialogue" | "review" | "revision" | "proofread" => {
            skill_instruction(skill_id).to_owned()
        }
        custom_id
            if custom_id
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-'))
                && custom_id.ends_with(".md") =>
        {
            fs::read_to_string(state.root.join("skills").join(custom_id))
                .await
                .map_err(|error| ApiError::bad_request(format!("無法讀取自訂 Skill：{error}")))?
        }
        _ => return Err(ApiError::bad_request("指定的 Skill 不存在或識別碼無效。")),
    };
    let safe_context = request.context.unwrap_or_default();
    let stage = request.stage.unwrap_or_else(|| "撰寫".to_owned());
    let rating = match request.rating.as_deref() {
        Some("r18") => "R18（成人向，允許明確色情描寫，角色皆為明確同意的成年人）",
        _ => "一般（不含露骨性描寫）",
    };
    let target_len = request.length.unwrap_or(1200).clamp(200, 4000);
    // 8GB GPU / 4B model: keep generation budget realistic for speed.
    let n_predict = ((target_len as f32) * 1.6).round().clamp(256.0, 2048.0) as i32;
    let ctx_size = request
        .ctx_size
        .or(settings.ctx_size)
        .unwrap_or(8192)
        .clamp(2048, 32768);
    let temperature = request
        .temperature
        .or(settings.temperature)
        .unwrap_or(0.8)
        .clamp(0.1, 1.5);
    let repeat_penalty = request
        .repeat_penalty
        .or(settings.repeat_penalty)
        .unwrap_or(1.1)
        .clamp(0.8, 2.0);
    let top_p = request.top_p.or(settings.top_p).unwrap_or(0.92).clamp(0.1, 1.0);

    let (bible_limit, context_limit) = if ctx_size <= 4096 {
        (1600, 2400)
    } else if ctx_size <= 8192 {
        (3000, 4500)
    } else {
        (4000, 6000)
    };
    let bible = read_bible(&state.root).await;
    let bible_block = if bible.trim().is_empty() {
        "（尚未設定；請遵守既有內容與使用者指示）".to_owned()
    } else {
        bible.chars().take(bible_limit).collect::<String>()
    };
    // Keep prompt compact for 8GB VRAM local models and strip any historical CLI noise.
    let cleaned_context = clean_llama_output(&safe_context);
    let context_trimmed: String = cleaned_context
        .chars()
        .rev()
        .take(context_limit)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let (lang_label, lang_rule) = language_spec(request.language.as_deref());
    let prompt = format!(
        "你是專業輕小說寫作與編輯助手。直接輸出內容，不要解釋、不要Markdown圍欄、不要重複指令。\n\
        {lang_rule}\n\
        [輸出語言]{lang_label}\n\
        [內容分級]{rating}\n\
        [任務]{skill}\n\
        [章節]{title}\n\
        [階段]{stage}\n\
        [目標字數]約{length}字（可略少但要完整）\n\
        [故事聖經/不可違背]\n{bible}\n\
        [本次指示]\n{brief}\n\
        [前文/草稿（必須延續銜接）]\n{context}\n\
        再次提醒：只輸出「{lang_label}」，不要輸出任何思考過程或英文分析。\n\
        [輸出]\n",
        lang_rule = lang_rule,
        lang_label = lang_label,
        rating = rating,
        skill = skill,
        title = request.title.trim(),
        stage = stage,
        length = target_len,
        bible = bible_block.trim(),
        brief = request.brief.trim(),
        context = context_trimmed.trim()
    );
    let llama_cli = clean_win_path(
        &settings
            .llama_cli_path
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "llama-cli".to_owned()),
    );
    let gpu_layers = settings.gpu_layers.unwrap_or(999);

    // Write prompt to temp file to avoid Windows command-line length/quoting issues.
    let prompt_path = state
        .root
        .join(format!(".prompt-{}.txt", now_millis()));
    fs::write(&prompt_path, &prompt)
        .await
        .map_err(ApiError::internal)?;

    let flags = {
        let mut cache = state.cli_flags.lock().map_err(ApiError::internal)?;
        if let Some(cached) = cache.get(&llama_cli) {
            cached.clone()
        } else {
            let detected = detect_llama_flags(&llama_cli);
            cache.insert(llama_cli.clone(), detected.clone());
            detected
        }
    };
    let command_path = llama_cli.clone();
    let prompt_path_for_cmd = prompt_path.clone();
    let output = tokio::task::spawn_blocking(move || {
        let mut cmd = Command::new(&command_path);
        cmd.arg("-m")
            .arg(&model)
            .arg("-f")
            .arg(&prompt_path_for_cmd)
            .arg("-n")
            .arg(n_predict.to_string())
            .arg("-c")
            .arg(ctx_size.to_string())
            .arg("--temp")
            .arg(format!("{temperature:.2}"))
            .arg("--repeat-penalty")
            .arg(format!("{repeat_penalty:.2}"))
            .arg("--top-p")
            .arg(format!("{top_p:.2}"))
            .arg("-ngl")
            .arg(gpu_layers.to_string());
        for flag in &flags.extra {
            cmd.arg(flag);
        }
        let mut child = cmd
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()?;

        // Timeout guard for 8GB GPU: avoid hanging forever.
        let start = std::time::Instant::now();
        let timeout = std::time::Duration::from_secs(300);
        loop {
            if let Some(_status) = child.try_wait()? {
                return child.wait_with_output();
            }
            if start.elapsed() > timeout {
                let _ = child.kill();
                let _ = child.wait();
                return Err(std::io::Error::new(
                    std::io::ErrorKind::TimedOut,
                    "llama-cli 推論逾時（超過 300 秒）。請縮短篇幅、降低 ctx-size，或確認 GPU/模型設定。",
                ));
            }
            std::thread::sleep(std::time::Duration::from_millis(400));
        }
    })
    .await
    .map_err(ApiError::internal)?;

    let _ = fs::remove_file(&prompt_path).await;

    let output = output.map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ApiError::bad_request(format!(
                "找不到 llama-cli（目前設定：{llama_cli}）。請安裝含 GPU 後端的 llama.cpp，將 llama-cli 加入啟動工作室時的 PATH 並重新啟動伺服器，或在「模型與知識庫」填入執行檔完整路徑。"
            ))
        } else if error.kind() == std::io::ErrorKind::TimedOut {
            ApiError::bad_request(error.to_string())
        } else {
            ApiError::internal(error)
        }
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let hint = if stderr.contains("failed to read key-value pairs")
            || stderr.contains("failed to load model")
        {
            "模型可能損毀、GGUF 版本過新或 VRAM 不足；請確認檔案完整，並嘗試降低 ctx-size / gpu_layers。"
        } else {
            "請檢查 llama-cli 版本、模型格式與 GPU 設定。"
        };
        return Err(ApiError::bad_request(format!(
            "GGUF 推論失敗：{}\n{}",
            stderr.chars().take(1000).collect::<String>(),
            hint
        )));
    }
    let raw_stdout = String::from_utf8_lossy(&output.stdout);
    let draft = clean_llama_output(&raw_stdout);
    if draft.is_empty() {
        if raw_stdout.contains("[Start thinking]") || raw_stdout.contains("<think>") {
            return Err(ApiError::bad_request(
                "模型把 token 預算全部花在英文思考過程（Thinking Process），尚未輸出正文。請提高「目標篇幅」、改用非推理型 4B 模型，或確認 llama-cli 支援 --reasoning-budget 0。",
            ));
        }
        return Err(ApiError::bad_request(
            "模型沒有輸出內容；請檢查模型格式、ctx-size 與推論參數。",
        ));
    }
    Ok(Json(json!({
        "draft": draft,
        "meta": {
            "n_predict": n_predict,
            "ctx_size": ctx_size,
            "temperature": temperature,
            "repeat_penalty": repeat_penalty,
            "top_p": top_p,
            "language": lang_label
        }
    })))
}

fn skill_instruction(id: &str) -> &'static str {
    match id {
        "outline" => "依三幕式總綱、螺旋升級卷綱、目標—阻礙—代價章綱，建立可執行的大綱。",
        "dialogue" => "寫一段有角色差異的對話，以行動、停頓與潛台詞推進情節。",
        "review" => "檢查角色一致性、因果、節奏、資訊增量和章尾鉤子，先列具體問題再給修改稿。",
        "revision" => {
            "根據提供的審稿意見修訂既有章節。保留原作角色、世界觀、視角和重要情節，只處理指出的問題；直接輸出完整修訂稿，不要附加解說或審稿報告。"
        }
        "proofread" => "校對繁體中文語句、用詞一致性、標點和段落節奏，不改動核心情節。",
        _ => "以明確目標、阻礙、意外轉折、代價與章尾鉤子寫出有波浪節奏的輕小說章節。",
    }
}

async fn set_vault(
    State(state): State<AppState>,
    Json(request): Json<SetVault>,
) -> Result<Json<Value>, ApiError> {
    let path = FsPath::new(request.path.trim());
    let canonical = fs::canonicalize(path)
        .await
        .map_err(|error| ApiError::bad_request(format!("無法開啟資料夾：{error}")))?;
    if !fs::metadata(&canonical)
        .await
        .map_err(ApiError::internal)?
        .is_dir()
    {
        return Err(ApiError::bad_request("請指定 Obsidian Vault 資料夾。"));
    }
    let display_path = clean_win_path(&canonical.to_string_lossy());
    let mut settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    settings.vault_path = Some(display_path.clone());
    persist_settings(&state, &settings).await?;
    *state.settings.lock().map_err(ApiError::internal)? = settings;
    Ok(Json(json!({"ok": true, "path": display_path})))
}

async fn vault_notes(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let vault = state
        .settings
        .lock()
        .map_err(ApiError::internal)?
        .vault_path
        .clone()
        .ok_or_else(|| ApiError::bad_request("請先設定 Obsidian Vault 資料夾。"))?;
    let base = PathBuf::from(vault);
    let mut pending = vec![base.clone()];
    let mut notes = Vec::new();
    while let Some(directory) = pending.pop() {
        let mut entries = fs::read_dir(directory).await.map_err(ApiError::internal)?;
        while let Some(entry) = entries.next_entry().await.map_err(ApiError::internal)? {
            let path = entry.path();
            let file_type = entry.file_type().await.map_err(ApiError::internal)?;
            if file_type.is_dir() {
                if !entry.file_name().to_string_lossy().starts_with('.') {
                    pending.push(path);
                }
            } else if file_type.is_file() && path.extension().is_some_and(|ext| ext == "md") {
                if let Ok(relative) = path.strip_prefix(&base) {
                    notes.push(relative.to_string_lossy().replace('\\', "/"));
                }
            }
            if notes.len() >= 500 {
                break;
            }
        }
        if notes.len() >= 500 {
            break;
        }
    }
    notes.sort();
    Ok(Json(json!({"notes": notes})))
}

async fn import_vault_note(
    State(state): State<AppState>,
    Json(request): Json<VaultFile>,
) -> Result<Json<Chapter>, ApiError> {
    let vault = state
        .settings
        .lock()
        .map_err(ApiError::internal)?
        .vault_path
        .clone()
        .ok_or_else(|| ApiError::bad_request("請先設定 Obsidian Vault 資料夾。"))?;
    let base = fs::canonicalize(vault).await.map_err(ApiError::internal)?;
    let candidate = base.join(&request.path);
    let canonical = fs::canonicalize(candidate)
        .await
        .map_err(|error| ApiError::bad_request(format!("找不到筆記：{error}")))?;
    if !canonical.starts_with(&base) || !canonical.extension().is_some_and(|ext| ext == "md") {
        return Err(ApiError::bad_request(
            "只允許匯入 Vault 內的 Markdown 筆記。",
        ));
    }
    let content = fs::read_to_string(&canonical)
        .await
        .map_err(ApiError::internal)?;
    let title = canonical
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Obsidian 筆記")
        .to_owned();
    create_chapter(
        State(state),
        Json(NewChapter {
            title,
            content: Some(content),
        }),
    )
    .await
}

async fn export_chapter(
    State(state): State<AppState>,
    Json(request): Json<SaveChapter>,
) -> Result<Json<Value>, ApiError> {
    let vault = state
        .settings
        .lock()
        .map_err(ApiError::internal)?
        .vault_path
        .clone()
        .ok_or_else(|| ApiError::bad_request("請先設定 Obsidian Vault 資料夾。"))?;
    let directory = PathBuf::from(vault).join("Rust Writing Studio");
    fs::create_dir_all(&directory)
        .await
        .map_err(ApiError::internal)?;
    let filename = format!(
        "{}.md",
        slug(&request.title).chars().take(100).collect::<String>()
    );
    let filename = if filename == ".md" {
        format!("chapter-{}.md", now_millis())
    } else {
        filename
    };
    fs::write(
        directory.join(filename),
        format!("# {}\n\n{}", request.title, request.content),
    )
    .await
    .map_err(ApiError::internal)?;
    Ok(Json(json!({"ok": true})))
}

async fn skills(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let directory = state.root.join("skills");
    fs::create_dir_all(&directory)
        .await
        .map_err(ApiError::internal)?;
    let mut entries = fs::read_dir(directory).await.map_err(ApiError::internal)?;
    let mut custom = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(ApiError::internal)? {
        if entry.path().extension().is_some_and(|ext| ext == "md") {
            let name = entry.file_name().to_string_lossy().into_owned();
            custom.push(json!({"id": name, "name": name.trim_end_matches(".md"), "custom": true}));
        }
    }
    Ok(Json(json!({
        "skills": [
            {"id":"chapter","name":"輕小說章節生成","description":"波浪節奏、角色聲線、章尾鉤子"},
            {"id":"outline","name":"長篇三級大綱","description":"總綱 → 卷綱 → 章綱"},
            {"id":"dialogue","name":"角色對話工作坊","description":"動作、表情與潛台詞"},
            {"id":"review","name":"雙輪檢討彙整","description":"閱讀檢查、編輯彙整、修改方向"},
            {"id":"revision","name":"依檢討意見修訂","description":"保留原作核心，依審稿意見完成修訂稿"},
            {"id":"proofread","name":"繁體中文校對","description":"用詞、標點與段落節奏"}
        ],
        "custom": custom
    })))
}

async fn create_skill(
    State(state): State<AppState>,
    Json(request): Json<NewSkill>,
) -> Result<Json<Value>, ApiError> {
    let name = request.name.trim();
    let content = request.content.trim();
    if name.is_empty() || content.is_empty() || name.len() > 80 || content.len() > 20_000 {
        return Err(ApiError::bad_request(
            "Skill 名稱與內容必填；名稱最多 80 字，內容最多 20,000 字。",
        ));
    }
    let filename = format!("{}.md", slug(name).chars().take(100).collect::<String>());
    let filename = if filename == ".md" {
        format!("skill-{}.md", now_millis())
    } else {
        filename
    };
    let directory = state.root.join("skills");
    fs::create_dir_all(&directory)
        .await
        .map_err(ApiError::internal)?;
    fs::write(directory.join(&filename), content)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({"ok": true, "id": filename})))
}

fn slug(value: &str) -> String {
    let mut result = String::new();
    let mut separator = false;
    for ch in value.chars() {
        if ch.is_alphanumeric() {
            result.extend(ch.to_lowercase());
            separator = false;
        } else if !separator && !result.is_empty() {
            result.push('-');
            separator = true;
        }
    }
    result.trim_matches('-').to_owned()
}

fn now_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

fn now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or_default()
}

struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn bad_request(message: impl Into<String>) -> Self {
        Self {
            status: StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    fn internal(error: impl std::fmt::Display) -> Self {
        Self {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: error.to_string(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (self.status, Json(json!({"error": self.message}))).into_response();
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_banner_thinking_and_stats() {
        let raw = "Loading model...\n\nbuild : b13709\navailable commands:\n  /exit stop\n\n> prompt here\n\n[Start thinking]\n\nThinking Process:\n1. Analyze in English\n\n[End thinking]\n\n「這……到底是什麼？」蕾娜塔驚呼。\n\n(End)\n\n[ Prompt: 532.2 t/s | Generation: 30.4 t/s ]\n\n>\n\nExiting...";
        assert_eq!(clean_llama_output(raw), "「這……到底是什麼？」蕾娜塔驚呼。");
    }

    #[test]
    fn drops_unclosed_thinking_block() {
        let raw = "[Start thinking]\n\nThinking Process:\n1. Still thinking in English...";
        assert_eq!(clean_llama_output(raw), "");
    }

    #[test]
    fn strips_xml_think_tags() {
        let raw = "<think>English reasoning</think>\n\n少女推開門，風雪撲面而來。";
        assert_eq!(clean_llama_output(raw), "少女推開門，風雪撲面而來。");
    }

    #[test]
    fn preserves_plain_story_text() {
        let raw = "晨光穿過窗簾。\n\n他站起身。";
        assert_eq!(clean_llama_output(raw), "晨光穿過窗簾。\n\n他站起身。");
    }
}
