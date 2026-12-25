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

#[derive(Clone)]
struct AppState {
    root: PathBuf,
    settings: Arc<Mutex<Settings>>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Settings {
    model_path: Option<String>,
    vault_path: Option<String>,
    llama_cli_path: Option<String>,
    gpu_layers: Option<i32>,
}

#[derive(Serialize)]
struct Chapter {
    id: String,
    title: String,
    content: String,
    words: usize,
    updated: Option<u64>,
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
        .route(
            "/api/model/upload",
            post(upload_model).layer(DefaultBodyLimit::disable()),
        )
        .route("/api/model/select", post(select_model))
        .route("/api/settings/runtime", post(update_runtime_settings))
        .route("/api/generate", post(generate))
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
    match fs::read(path).await {
        Ok(contents) => serde_json::from_slice(&contents)
            .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Settings::default()),
        Err(error) => Err(error),
    }
}

async fn persist_settings(state: &AppState, settings: &Settings) -> Result<(), ApiError> {
    let bytes = serde_json::to_vec_pretty(settings).map_err(ApiError::internal)?;
    fs::write(state.root.join("settings.json"), bytes)
        .await
        .map_err(ApiError::internal)
}

async fn workspace(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let mut entries = fs::read_dir(state.root.join("chapters"))
        .await
        .map_err(ApiError::internal)?;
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
                content,
            });
        }
    }
    chapters.sort_by(|left, right| right.updated.cmp(&left.updated));
    let settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    Ok(Json(json!({
        "chapters": chapters,
        "members": MEMBERS.iter().map(|(name, role, group)| json!({
            "name": name, "role": role, "group": group
        })).collect::<Vec<_>>(),
        "settings": settings,
        "workspace": state.root.to_string_lossy(),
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
    Ok(Json(Chapter {
        id,
        title: title.to_owned(),
        words: content.chars().filter(|ch| !ch.is_whitespace()).count(),
        content,
        updated: Some(now_seconds()),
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

async fn delete_chapter(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let path = chapter_path(&state, &id)?;
    match fs::remove_file(&path).await {
        Ok(()) => Ok(Json(json!({ "ok": true }))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(ApiError::bad_request("章節不存在或已被刪除。"))
        }
        Err(error) => Err(ApiError::internal(error)),
    }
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
    let path = FsPath::new(request.path.trim());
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
    if !metadata.is_file() || metadata.len() < 1024 {
        return Err(ApiError::bad_request("模型檔案無效或大小不足。"));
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
    let mut settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    settings.model_path = Some(canonical.to_string_lossy().into_owned());
    persist_settings(&state, &settings).await?;
    *state.settings.lock().map_err(ApiError::internal)? = settings;
    Ok(Json(json!({
        "ok": true,
        "path": canonical,
        "size": metadata.len(),
        "message": "GGUF 已設定；推論時會交由 llama-cli 載入。"
    })))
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
        let path = directory.join(safe_name);
        let mut file = fs::File::create(&path).await.map_err(ApiError::internal)?;
        let mut bytes_written = 0u64;
        let mut field = field;
        while let Some(chunk) = field
            .chunk()
            .await
            .map_err(|error| ApiError::bad_request(error.to_string()))?
        {
            bytes_written += chunk.len() as u64;
            if bytes_written > 20 * 1024 * 1024 * 1024 {
                let _ = fs::remove_file(&path).await;
                return Err(ApiError::bad_request("模型檔案不可超過 20 GB。"));
            }
            file.write_all(&chunk).await.map_err(ApiError::internal)?;
        }
        file.flush().await.map_err(ApiError::internal)?;
        if bytes_written < 1024 {
            let _ = fs::remove_file(&path).await;
            return Err(ApiError::bad_request("上傳檔案太小，無法作為 GGUF 模型。"));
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
    persist_settings(&state, &settings).await?;
    *state.settings.lock().map_err(ApiError::internal)? = settings.clone();
    Ok(Json(json!({
        "ok": true,
        "settings": {
            "llama_cli_path": settings.llama_cli_path,
            "gpu_layers": settings.gpu_layers.unwrap_or(999),
        }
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
    let model = settings.model_path.ok_or_else(|| {
        ApiError::bad_request("尚未設定 GGUF 模型，請先到「模型與知識庫」頁面載入模型。")
    })?;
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
    let prompt = format!(
        "你是專業小說寫作助手。請直接輸出可用的正文內容，不要輸出解釋、標題說明、Markdown 圍欄或系統提示。\n\
        內容分級：{rating}\n\
        寫作任務：{skill}\n\
        章節標題：{title}\n\
        目前階段：{stage}\n\
        目標字數：約 {length} 字\n\
        創作指示：{brief}\n\
        既有內容/設定（可延續）：{context}\n",
        rating = rating,
        skill = skill,
        title = request.title.trim(),
        stage = stage,
        length = request.length.unwrap_or(2000).clamp(300, 6000),
        brief = request.brief.trim(),
        context = safe_context.trim()
    );
    let llama_cli = settings
        .llama_cli_path
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "llama-cli".to_owned());
    let gpu_layers = settings.gpu_layers.unwrap_or(999);

    let command_path = llama_cli.clone();
    let output = tokio::task::spawn_blocking(move || {
        Command::new(&command_path)
            .arg("-m")
            .arg(model)
            .arg("-p")
            .arg(prompt)
            .arg("-n")
            .arg("4096")
            .arg("--temp")
            .arg("0.8")
            .arg("-ngl")
            .arg(gpu_layers.to_string())
            .arg("--no-display-prompt")
            .output()
    })
    .await
    .map_err(ApiError::internal)?
    .map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ApiError::bad_request(format!(
                "找不到 llama-cli（目前設定：{llama_cli}）。請安裝含 GPU 後端的 llama.cpp，將 llama-cli 加入啟動工作室時的 PATH 並重新啟動伺服器，或在「模型與知識庫」填入執行檔完整路徑。"
            ))
        } else {
            ApiError::internal(error)
        }
    })?;
    if !output.status.success() {
        return Err(ApiError::bad_request(format!(
            "GGUF 推論失敗：{}",
            String::from_utf8_lossy(&output.stderr)
                .chars()
                .take(1000)
                .collect::<String>()
        )));
    }
    let draft = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if draft.is_empty() {
        return Err(ApiError::bad_request(
            "模型沒有輸出內容；請檢查模型格式與推論參數。",
        ));
    }
    Ok(Json(json!({"draft": draft})))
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
    let mut settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    settings.vault_path = Some(canonical.to_string_lossy().into_owned());
    persist_settings(&state, &settings).await?;
    *state.settings.lock().map_err(ApiError::internal)? = settings;
    Ok(Json(json!({"ok": true, "path": canonical})))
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
