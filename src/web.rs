use std::fs;
use std::io;
use std::num::NonZeroU32;
use std::path::PathBuf;

use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Multipart, Path as AxumPath, State},
    http::{StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{get, post, put},
};
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::sampling::LlamaSampler;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;

#[derive(Clone)]
struct AppState {
    root: PathBuf,
}

#[derive(Serialize)]
struct StatusResponse {
    chapters: usize,
    words: usize,
    manuscript: bool,
}

#[derive(Serialize)]
struct ApiResponse {
    ok: bool,
    message: String,
}

#[derive(Deserialize)]
struct ChapterRequest {
    title: String,
}

#[derive(Serialize)]
struct ChapterSummary {
    filename: String,
    title: String,
    words: usize,
}

#[derive(Serialize)]
struct ChapterDocument {
    filename: String,
    title: String,
    content: String,
}

#[derive(Deserialize)]
struct SaveChapterRequest {
    content: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Agent {
    id: String,
    name: String,
    role: String,
    age: String,
    tag: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct WorkflowStep {
    id: String,
    name: String,
    owners: Vec<String>,
}

#[derive(Serialize)]
struct Project {
    id: String,
    name: String,
    folder: String,
}

#[derive(Serialize)]
struct StorageItem {
    name: String,
    category: String,
    path: String,
    size: u64,
    kind: String,
}

#[derive(Serialize, Deserialize)]
struct StudioConfig {
    agents: Vec<Agent>,
    workflow: Vec<WorkflowStep>,
}

#[derive(Deserialize)]
struct AgentInput {
    name: String,
    role: String,
    age: String,
    tag: String,
}

#[derive(Deserialize)]
struct WorkflowInput {
    name: String,
    owners: Vec<String>,
}

#[derive(Deserialize)]
struct ProjectInput {
    name: String,
}

#[derive(Deserialize)]
struct GenerateRequest {
    model: String,
    role: String,
    prompt: String,
    workflow_step_id: String,
    #[serde(default)]
    chapter_context: String,
    #[serde(default = "default_purpose")]
    purpose: String,
    #[serde(default)]
    gpu_layers: u32,
    #[serde(default = "default_context")]
    context: u32,
    #[serde(default = "default_tokens")]
    tokens: u32,
}

fn default_purpose() -> String {
    "general".to_string()
}

fn default_context() -> u32 {
    4096
}

fn default_tokens() -> u32 {
    512
}

pub fn serve(address: &str) -> io::Result<()> {
    let runtime = tokio::runtime::Runtime::new()?;
    runtime.block_on(async move {
        let state = AppState {
            root: std::env::current_dir()?,
        };

        let app = Router::new()
            .route("/", get(index))
            .route("/styles.css", get(styles))
            .route("/app.js", get(app_js))
            .route("/api/status", get(status))
            .route("/api/storage", get(storage))
            .route("/api/init", post(init_studio))
            .route("/api/chapter", post(create_chapter))
            .route("/api/chapters", get(chapters))
            .route(
                "/api/chapters/{filename}",
                get(get_chapter).put(save_chapter),
            )
            .route("/api/projects", get(projects).post(create_project))
            .route(
                "/api/models",
                get(models)
                    .post(upload_model)
                    .layer(DefaultBodyLimit::max(40 * 1024 * 1024 * 1024usize)),
            )
            .route("/api/agents", get(agents).post(create_agent))
            .route("/api/agents/{id}", put(update_agent).delete(remove_agent))
            .route("/api/workflow", get(workflow).post(create_step))
            .route("/api/workflow/{id}", put(update_step).delete(remove_step))
            .route("/api/generate", post(generate))
            .with_state(state);

        let listener = tokio::net::TcpListener::bind(address)
            .await
            .map_err(io::Error::other)?;
        println!("寫作工作室網頁已啟動：http://{address}");
        axum::serve(listener, app).await.map_err(io::Error::other)
    })
}

async fn index() -> Html<&'static str> {
    Html(include_str!("web/index.html"))
}

async fn styles() -> Response {
    (
        [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
        include_str!("web/styles.css"),
    )
        .into_response()
}

async fn app_js() -> Response {
    (
        [(
            header::CONTENT_TYPE,
            "application/javascript; charset=utf-8",
        )],
        include_str!("web/app.js"),
    )
        .into_response()
}

fn selected_root(state: &AppState, headers: &axum::http::HeaderMap) -> io::Result<PathBuf> {
    let project_id = headers
        .get("x-project-id")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("main");
    if project_id == "main" {
        return Ok(state.root.clone());
    }
    if project_id.is_empty()
        || !project_id.chars().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
        })
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "無效的專案資料夾",
        ));
    }
    let root = state.root.join("projects").join(project_id);
    if !root.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "找不到指定專案"));
    }
    Ok(root)
}

async fn status(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<StatusResponse>, (StatusCode, Json<ApiResponse>)> {
    let root = selected_root(&state, &headers).map_err(api_error)?;
    let chapters_dir = root.join("manuscript").join("chapters");
    let manuscript = chapters_dir.exists();
    let mut chapters = 0usize;
    let mut words = 0usize;

    if let Ok(entries) = fs::read_dir(chapters_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().is_some_and(|extension| extension == "md") {
                chapters += 1;
                if let Ok(text) = fs::read_to_string(path) {
                    words += text
                        .chars()
                        .filter(|character| !character.is_whitespace())
                        .count();
                }
            }
        }
    }

    Ok(Json(StatusResponse {
        chapters,
        words,
        manuscript,
    }))
}

fn api_error(error: io::Error) -> (StatusCode, Json<ApiResponse>) {
    let status = match error.kind() {
        io::ErrorKind::NotFound => StatusCode::NOT_FOUND,
        io::ErrorKind::InvalidInput => StatusCode::BAD_REQUEST,
        _ => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (
        status,
        Json(ApiResponse {
            ok: false,
            message: error.to_string(),
        }),
    )
}

async fn storage(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Vec<StorageItem>>, (StatusCode, Json<ApiResponse>)> {
    let root = selected_root(&state, &headers).map_err(api_error)?;
    let mut items = Vec::new();
    let directories = [
        ("稿件與筆記", root.join("manuscript")),
        ("GGUF 模型", root.join("models")),
    ];

    for (category, directory) in directories {
        collect_storage_files(&root, &directory, category, &mut items).map_err(api_error)?;
    }

    for filename in ["studio-settings.json", "project-name.txt"] {
        let path = root.join(filename);
        if path.is_file() {
            let metadata = fs::metadata(&path).map_err(api_error)?;
            items.push(StorageItem {
                name: filename.to_string(),
                category: "專案設定".to_string(),
                path: filename.to_string(),
                size: metadata.len(),
                kind: "設定檔".to_string(),
            });
        }
    }
    items.sort_by(|left, right| {
        left.category
            .cmp(&right.category)
            .then_with(|| left.path.cmp(&right.path))
    });
    Ok(Json(items))
}

fn collect_storage_files(
    root: &std::path::Path,
    directory: &std::path::Path,
    category: &str,
    items: &mut Vec<StorageItem>,
) -> io::Result<()> {
    if !directory.exists() {
        return Ok(());
    }
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            collect_storage_files(root, &path, category, items)?;
            continue;
        }
        if !path.is_file() {
            continue;
        }
        let metadata = fs::metadata(&path)?;
        let relative = path
            .strip_prefix(root)
            .map_err(io::Error::other)?
            .to_string_lossy()
            .replace('\\', "/");
        let kind = match path.extension().and_then(|extension| extension.to_str()) {
            Some("md") => "Markdown 文件",
            Some("gguf") => "GGUF 模型",
            Some("json") => "JSON 設定",
            _ => "檔案",
        };
        items.push(StorageItem {
            name: entry.file_name().to_string_lossy().to_string(),
            category: category.to_string(),
            path: relative,
            size: metadata.len(),
            kind: kind.to_string(),
        });
    }
    Ok(())
}

async fn init_studio(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> (StatusCode, Json<ApiResponse>) {
    let root = match selected_root(&state, &headers) {
        Ok(root) => root,
        Err(error) => return api_error(error),
    };
    match init_manuscript(&root) {
        Ok(message) => (StatusCode::OK, Json(ApiResponse { ok: true, message })),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiResponse {
                ok: false,
                message: error.to_string(),
            }),
        ),
    }
}

fn init_manuscript(root: &std::path::Path) -> io::Result<String> {
    fs::create_dir_all(root.join("manuscript").join("chapters"))?;
    fs::create_dir_all(root.join("manuscript").join("notes"))?;
    crate::init_agents(root.to_path_buf())?;
    crate::init_workflow(root.to_path_buf())?;
    fs::write(
        root.join("manuscript").join("outline.md"),
        fs::read_to_string(root.join("manuscript").join("outline.md")).unwrap_or_else(|_| {
            "# 故事大綱\n\n## 核心衝突\n\n## 主角\n\n## 章節規劃\n\n".to_string()
        }),
    )?;
    Ok("寫作工作室已準備完成".to_string())
}

async fn create_chapter(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(request): Json<ChapterRequest>,
) -> (StatusCode, Json<ApiResponse>) {
    let root = match selected_root(&state, &headers) {
        Ok(root) => root,
        Err(error) => return api_error(error),
    };
    let title = request.title.trim();
    if title.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse {
                ok: false,
                message: "請輸入章節標題".to_string(),
            }),
        );
    }

    match create_chapter_file(&root, title) {
        Ok(message) => (StatusCode::OK, Json(ApiResponse { ok: true, message })),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ApiResponse {
                ok: false,
                message: error.to_string(),
            }),
        ),
    }
}

async fn chapters(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Vec<ChapterSummary>>, (StatusCode, Json<ApiResponse>)> {
    let root = selected_root(&state, &headers).map_err(api_error)?;
    let directory = root.join("manuscript").join("chapters");
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Json(Vec::new()));
        }
        Err(error) => return Err(api_error(error)),
    };

    let mut chapters = Vec::new();
    for entry in entries {
        let entry = entry.map_err(api_error)?;
        let path = entry.path();
        if !path.is_file()
            || !path
                .extension()
                .is_some_and(|extension| extension.eq_ignore_ascii_case("md"))
        {
            continue;
        }
        let content = fs::read_to_string(&path).map_err(api_error)?;
        let filename = entry.file_name().to_string_lossy().to_string();
        let title = content
            .lines()
            .find(|line| !line.trim().is_empty())
            .unwrap_or(&filename)
            .trim_start_matches('#')
            .trim()
            .to_string();
        let words = content
            .chars()
            .filter(|character| !character.is_whitespace())
            .count();
        chapters.push(ChapterSummary {
            filename,
            title,
            words,
        });
    }
    chapters.sort_by(|left, right| left.filename.cmp(&right.filename));
    Ok(Json(chapters))
}

fn chapter_path(root: &std::path::Path, filename: &str) -> io::Result<PathBuf> {
    let path = std::path::Path::new(filename);
    if filename.contains(['/', '\\'])
        || path.components().count() != 1
        || path.file_name().and_then(|name| name.to_str()) != Some(filename)
        || !path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("md"))
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "章節檔名無效"));
    }
    let path = root.join("manuscript").join("chapters").join(path);
    if !path.is_file() {
        return Err(io::Error::new(io::ErrorKind::NotFound, "找不到這個章節"));
    }
    Ok(path)
}

async fn get_chapter(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    AxumPath(filename): AxumPath<String>,
) -> Result<Json<ChapterDocument>, (StatusCode, Json<ApiResponse>)> {
    let root = selected_root(&state, &headers).map_err(api_error)?;
    let path = chapter_path(&root, &filename).map_err(api_error)?;
    let content = fs::read_to_string(&path).map_err(api_error)?;
    let title = content
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or(&filename)
        .trim_start_matches('#')
        .trim()
        .to_string();
    Ok(Json(ChapterDocument {
        filename,
        title,
        content,
    }))
}

async fn save_chapter(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    AxumPath(filename): AxumPath<String>,
    Json(request): Json<SaveChapterRequest>,
) -> (StatusCode, Json<ApiResponse>) {
    let root = match selected_root(&state, &headers) {
        Ok(root) => root,
        Err(error) => return api_error(error),
    };
    let path = match chapter_path(&root, &filename) {
        Ok(path) => path,
        Err(error) => return api_error(error),
    };
    match fs::write(path, request.content) {
        Ok(()) => (
            StatusCode::OK,
            Json(ApiResponse {
                ok: true,
                message: "章節內容已儲存".to_string(),
            }),
        ),
        Err(error) => api_error(error),
    }
}

fn create_chapter_file(root: &std::path::Path, title: &str) -> io::Result<String> {
    let chapters = root.join("manuscript").join("chapters");
    fs::create_dir_all(&chapters)?;
    let count = fs::read_dir(&chapters)?
        .flatten()
        .filter(|entry| {
            entry
                .path()
                .extension()
                .is_some_and(|extension| extension == "md")
        })
        .count();
    let number = count + 1;
    let filename = format!("{number:03}-{}.md", slug(title));
    let path = chapters.join(filename);
    fs::write(&path, format!("# {title}\n\n"))?;

    let outline_path = root.join("manuscript").join("outline.md");
    let mut outline =
        fs::read_to_string(&outline_path).unwrap_or_else(|_| "# 故事大綱\n\n".to_string());
    let entry = format!("- 第{number}章：{title}\n");
    if !outline.contains(&entry) {
        outline.push_str(&entry);
        fs::write(outline_path, outline)?;
    }
    Ok(format!("已建立第 {number} 章：{title}"))
}

fn slug(title: &str) -> String {
    title
        .chars()
        .filter(|character| character.is_alphanumeric() || *character == ' ')
        .collect::<String>()
        .trim()
        .replace(' ', "-")
        .chars()
        .take(60)
        .collect()
}

fn default_config() -> StudioConfig {
    let people = [
        ("月縞澪", "閱讀與檢討", "35歲", "企業課長"),
        ("櫻峰爽子", "閱讀與檢討", "17歲", "美術部部長"),
        ("獨樂川月奈", "閱讀與檢討", "31歲", "國語教師"),
        ("陰戶 操奈子", "閱讀與檢討", "35歲", "文學女教師"),
        ("横浦里絵", "閱讀與檢討", "16歲", "圖書委員"),
        ("劉川莉央", "編輯", "32歲", "旅行作家"),
        ("霧島蒼", "輕小說作家", "28歲", "設定廚"),
        ("曉夏目", "總撰寫", "—", "風格化分身"),
    ];
    let agents: Vec<Agent> = people
        .iter()
        .map(|(name, role, age, tag)| Agent {
            id: slug(name),
            name: (*name).to_string(),
            role: (*role).to_string(),
            age: (*age).to_string(),
            tag: (*tag).to_string(),
        })
        .collect();
    let owners = |names: &[&str]| names.iter().map(|name| (*name).to_string()).collect();
    let steps = [
        (
            "閱讀",
            &[
                "月縞澪",
                "櫻峰爽子",
                "獨樂川月奈",
                "陰戶 操奈子",
                "横浦里絵",
            ][..],
        ),
        ("構思撰寫", &["霧島蒼"][..]),
        (
            "檢討",
            &[
                "月縞澪",
                "櫻峰爽子",
                "獨樂川月奈",
                "陰戶 操奈子",
                "横浦里絵",
            ][..],
        ),
        ("修改撰寫", &["霧島蒼", "劉川莉央"][..]),
        (
            "檢討",
            &[
                "月縞澪",
                "櫻峰爽子",
                "獨樂川月奈",
                "陰戶 操奈子",
                "横浦里絵",
            ][..],
        ),
        ("總撰寫", &["曉夏目"][..]),
        (
            "閱讀檢查",
            &[
                "月縞澪",
                "櫻峰爽子",
                "獨樂川月奈",
                "陰戶 操奈子",
                "横浦里絵",
            ][..],
        ),
        ("定稿總撰寫", &["曉夏目"][..]),
    ];
    StudioConfig {
        agents,
        workflow: steps
            .iter()
            .enumerate()
            .map(|(index, (name, owners_list))| WorkflowStep {
                id: format!("step-{}", index + 1),
                name: (*name).to_string(),
                owners: owners(owners_list),
            })
            .collect(),
    }
}

fn config_path(root: &std::path::Path) -> PathBuf {
    root.join("studio-settings.json")
}

fn load_config(root: &std::path::Path) -> io::Result<StudioConfig> {
    let path = config_path(root);
    if !path.exists() {
        return Ok(default_config());
    }
    let contents = fs::read_to_string(path)?;
    serde_json::from_str(&contents).map_err(io::Error::other)
}

fn save_config(root: &std::path::Path, config: &StudioConfig) -> io::Result<()> {
    fs::create_dir_all(root)?;
    let contents = serde_json::to_string_pretty(config).map_err(io::Error::other)?;
    fs::write(config_path(root), contents)
}

async fn agents(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Vec<Agent>>, (StatusCode, Json<ApiResponse>)> {
    let root = selected_root(&state, &headers).map_err(api_error)?;
    let config = load_config(&root).map_err(api_error)?;
    Ok(Json(config.agents))
}

async fn create_agent(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(input): Json<AgentInput>,
) -> (StatusCode, Json<ApiResponse>) {
    let root = match selected_root(&state, &headers) {
        Ok(root) => root,
        Err(error) => return api_error(error),
    };
    if input.name.trim().is_empty() || input.role.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse {
                ok: false,
                message: "姓名與職位不可空白".to_string(),
            }),
        );
    }
    let mut config = match load_config(&root) {
        Ok(config) => config,
        Err(error) => return api_error(error),
    };
    if config
        .agents
        .iter()
        .any(|agent| agent.name == input.name.trim())
    {
        return (
            StatusCode::CONFLICT,
            Json(ApiResponse {
                ok: false,
                message: "這個姓名已存在，請改用不同姓名".to_string(),
            }),
        );
    }
    let agent = Agent {
        id: unique_id(
            &input.name,
            config.agents.iter().map(|item| item.id.as_str()),
        ),
        name: input.name.trim().to_string(),
        role: input.role.trim().to_string(),
        age: input.age.trim().to_string(),
        tag: input.tag.trim().to_string(),
    };
    config.agents.push(agent);
    match save_config(&root, &config) {
        Ok(()) => (
            StatusCode::OK,
            Json(ApiResponse {
                ok: true,
                message: "工作人員已新增".to_string(),
            }),
        ),
        Err(error) => api_error(error),
    }
}

async fn remove_agent(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> (StatusCode, Json<ApiResponse>) {
    let root = match selected_root(&state, &headers) {
        Ok(root) => root,
        Err(error) => return api_error(error),
    };
    let mut config = match load_config(&root) {
        Ok(config) => config,
        Err(error) => return api_error(error),
    };
    let Some(removed) = config.agents.iter().find(|agent| agent.id == id).cloned() else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiResponse {
                ok: false,
                message: "找不到工作人員".to_string(),
            }),
        );
    };
    config.agents.retain(|agent| agent.id != id);
    for step in &mut config.workflow {
        step.owners.retain(|owner| owner != &removed.name);
    }
    match save_config(&root, &config) {
        Ok(()) => (
            StatusCode::OK,
            Json(ApiResponse {
                ok: true,
                message: "工作人員已移除".to_string(),
            }),
        ),
        Err(error) => api_error(error),
    }
}

async fn update_agent(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<AgentInput>,
) -> (StatusCode, Json<ApiResponse>) {
    let root = match selected_root(&state, &headers) {
        Ok(root) => root,
        Err(error) => return api_error(error),
    };
    if input.name.trim().is_empty() || input.role.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse {
                ok: false,
                message: "姓名與職位不可空白".to_string(),
            }),
        );
    }
    let mut config = match load_config(&root) {
        Ok(config) => config,
        Err(error) => return api_error(error),
    };
    if config
        .agents
        .iter()
        .any(|agent| agent.id != id && agent.name == input.name.trim())
    {
        return (
            StatusCode::CONFLICT,
            Json(ApiResponse {
                ok: false,
                message: "這個姓名已存在，請改用不同姓名".to_string(),
            }),
        );
    }
    let Some(agent) = config.agents.iter_mut().find(|agent| agent.id == id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiResponse {
                ok: false,
                message: "找不到工作人員".to_string(),
            }),
        );
    };
    let old_name = agent.name.clone();
    agent.name = input.name.trim().to_string();
    agent.role = input.role.trim().to_string();
    agent.age = input.age.trim().to_string();
    agent.tag = input.tag.trim().to_string();
    let new_name = agent.name.clone();
    if old_name != new_name {
        for step in &mut config.workflow {
            for owner in &mut step.owners {
                if *owner == old_name {
                    *owner = new_name.clone();
                }
            }
        }
    }
    match save_config(&root, &config) {
        Ok(()) => (
            StatusCode::OK,
            Json(ApiResponse {
                ok: true,
                message: "工作人員設定已更新".to_string(),
            }),
        ),
        Err(error) => api_error(error),
    }
}

async fn workflow(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Vec<WorkflowStep>>, (StatusCode, Json<ApiResponse>)> {
    let root = selected_root(&state, &headers).map_err(api_error)?;
    let config = load_config(&root).map_err(api_error)?;
    Ok(Json(config.workflow))
}

async fn create_step(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(input): Json<WorkflowInput>,
) -> (StatusCode, Json<ApiResponse>) {
    let root = match selected_root(&state, &headers) {
        Ok(root) => root,
        Err(error) => return api_error(error),
    };
    if input.name.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse {
                ok: false,
                message: "流程名稱不可空白".to_string(),
            }),
        );
    }
    let mut config = match load_config(&root) {
        Ok(config) => config,
        Err(error) => return api_error(error),
    };
    let valid_names: Vec<&str> = config
        .agents
        .iter()
        .map(|agent| agent.name.as_str())
        .collect();
    if input
        .owners
        .iter()
        .any(|owner| !valid_names.contains(&owner.as_str()))
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse {
                ok: false,
                message: "流程職位只能指派名單中的工作人員".to_string(),
            }),
        );
    }
    let id = unique_id(
        &input.name,
        config.workflow.iter().map(|step| step.id.as_str()),
    );
    config.workflow.push(WorkflowStep {
        id,
        name: input.name.trim().to_string(),
        owners: input.owners,
    });
    match save_config(&root, &config) {
        Ok(()) => (
            StatusCode::OK,
            Json(ApiResponse {
                ok: true,
                message: "流程階段已新增".to_string(),
            }),
        ),
        Err(error) => api_error(error),
    }
}

async fn update_step(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    AxumPath(id): AxumPath<String>,
    Json(input): Json<WorkflowInput>,
) -> (StatusCode, Json<ApiResponse>) {
    let root = match selected_root(&state, &headers) {
        Ok(root) => root,
        Err(error) => return api_error(error),
    };
    if input.name.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse {
                ok: false,
                message: "流程名稱不可空白".to_string(),
            }),
        );
    }
    let mut config = match load_config(&root) {
        Ok(config) => config,
        Err(error) => return api_error(error),
    };
    let valid_names: Vec<&str> = config
        .agents
        .iter()
        .map(|agent| agent.name.as_str())
        .collect();
    if input
        .owners
        .iter()
        .any(|owner| !valid_names.contains(&owner.as_str()))
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse {
                ok: false,
                message: "流程職位只能指派名單中的工作人員".to_string(),
            }),
        );
    }
    let Some(step) = config.workflow.iter_mut().find(|step| step.id == id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiResponse {
                ok: false,
                message: "找不到流程階段".to_string(),
            }),
        );
    };
    step.name = input.name.trim().to_string();
    step.owners = input.owners;
    match save_config(&root, &config) {
        Ok(()) => (
            StatusCode::OK,
            Json(ApiResponse {
                ok: true,
                message: "流程階段已更新".to_string(),
            }),
        ),
        Err(error) => api_error(error),
    }
}

async fn remove_step(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    AxumPath(id): AxumPath<String>,
) -> (StatusCode, Json<ApiResponse>) {
    let root = match selected_root(&state, &headers) {
        Ok(root) => root,
        Err(error) => return api_error(error),
    };
    let mut config = match load_config(&root) {
        Ok(config) => config,
        Err(error) => return api_error(error),
    };
    let original_len = config.workflow.len();
    config.workflow.retain(|step| step.id != id);
    if config.workflow.len() == original_len {
        return (
            StatusCode::NOT_FOUND,
            Json(ApiResponse {
                ok: false,
                message: "找不到流程階段".to_string(),
            }),
        );
    }
    match save_config(&root, &config) {
        Ok(()) => (
            StatusCode::OK,
            Json(ApiResponse {
                ok: true,
                message: "流程階段已移除".to_string(),
            }),
        ),
        Err(error) => api_error(error),
    }
}

fn unique_id<'a>(name: &str, existing: impl Iterator<Item = &'a str>) -> String {
    let base = slug(name);
    let existing: Vec<String> = existing.map(str::to_string).collect();
    if !existing.contains(&base) {
        return base;
    }
    let mut suffix = 2;
    loop {
        let candidate = format!("{base}-{suffix}");
        if !existing.contains(&candidate) {
            return candidate;
        }
        suffix += 1;
    }
}

async fn projects(State(state): State<AppState>) -> Json<Vec<Project>> {
    let mut projects = vec![Project {
        id: "main".to_string(),
        name: "目前專案".to_string(),
        folder: state.root.display().to_string(),
    }];
    let directory = state.root.join("projects");
    if let Ok(entries) = fs::read_dir(directory) {
        for entry in entries.flatten().filter(|entry| entry.path().is_dir()) {
            let id = entry.file_name().to_string_lossy().to_string();
            let name = fs::read_to_string(entry.path().join("project-name.txt"))
                .unwrap_or_else(|_| id.clone());
            projects.push(Project {
                id,
                name,
                folder: entry.path().display().to_string(),
            });
        }
    }
    Json(projects)
}

async fn create_project(
    State(state): State<AppState>,
    Json(input): Json<ProjectInput>,
) -> (StatusCode, Json<serde_json::Value>) {
    let name = input.name.trim();
    if name.is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok":false,"message":"請輸入專案名稱"})),
        );
    }
    let projects_dir = state.root.join("projects");
    if let Err(error) = fs::create_dir_all(&projects_dir) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"ok":false,"message":error.to_string()})),
        );
    }
    let mut id = folder_slug(name);
    if id.is_empty() {
        id = "project".to_string();
    }
    let mut candidate = id.clone();
    let mut suffix = 2;
    while projects_dir.join(&candidate).exists() {
        candidate = format!("{id}-{suffix}");
        suffix += 1;
    }
    let folder = projects_dir.join(&candidate);
    let create_result = (|| -> io::Result<()> {
        fs::create_dir_all(folder.join("manuscript").join("chapters"))?;
        fs::create_dir_all(folder.join("manuscript").join("notes"))?;
        fs::write(folder.join("project-name.txt"), name)?;
        fs::write(
            folder.join("manuscript").join("outline.md"),
            "# 故事大綱\n\n## 核心衝突\n\n## 主角\n\n## 章節規劃\n\n",
        )?;
        save_config(&folder, &default_config())
    })();
    match create_result {
        Ok(()) => (
            StatusCode::OK,
            Json(serde_json::json!({
                "ok":true,
                "message":format!("已建立專案：{name}"),
                "project":{"id":candidate,"name":name,"folder":folder.display().to_string()}
            })),
        ),
        Err(error) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"ok":false,"message":error.to_string()})),
        ),
    }
}

async fn models(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
) -> Result<Json<Vec<serde_json::Value>>, (StatusCode, Json<ApiResponse>)> {
    let root = selected_root(&state, &headers).map_err(api_error)?;
    let directory = root.join("models");
    let mut models = Vec::new();
    if let Ok(entries) = fs::read_dir(&directory) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("gguf"))
            {
                models.push(serde_json::json!({
                    "name":entry.file_name().to_string_lossy(),
                    "path":path.display().to_string()
                }));
            }
        }
    }
    models.sort_by(|left, right| left["name"].as_str().cmp(&right["name"].as_str()));
    Ok(Json(models))
}

async fn upload_model(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    mut multipart: Multipart,
) -> (StatusCode, Json<serde_json::Value>) {
    let root = match selected_root(&state, &headers) {
        Ok(root) => root,
        Err(error) => {
            let (status, response) = api_error(error);
            return (
                status,
                Json(serde_json::json!({"ok":false,"message":response.0.message})),
            );
        }
    };
    let directory = root.join("models");
    if let Err(error) = fs::create_dir_all(&directory) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"ok":false,"message":error.to_string()})),
        );
    }

    let field = match multipart.next_field().await {
        Ok(Some(field)) => field,
        Ok(None) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"ok":false,"message":"請選擇 GGUF 檔案"})),
            );
        }
        Err(error) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({"ok":false,"message":error.to_string()})),
            );
        }
    };
    let Some(filename) = field
        .file_name()
        .and_then(|name| std::path::Path::new(name).file_name())
        .and_then(|name| name.to_str())
        .map(str::to_string)
    else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok":false,"message":"無法讀取上傳檔名"})),
        );
    };
    if !filename.to_ascii_lowercase().ends_with(".gguf") {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({"ok":false,"message":"只接受 .gguf 模型檔案"})),
        );
    }

    let stem = std::path::Path::new(&filename)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("model");
    let safe_stem = folder_slug(stem);
    let mut candidate = format!("{safe_stem}.gguf");
    let mut suffix = 2;
    while directory.join(&candidate).exists() {
        candidate = format!("{safe_stem}-{suffix}.gguf");
        suffix += 1;
    }
    let target = directory.join(&candidate);
    let temporary = directory.join(format!(".{candidate}.uploading"));
    let mut file = match tokio::fs::File::create(&temporary).await {
        Ok(file) => file,
        Err(error) => {
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(serde_json::json!({"ok":false,"message":error.to_string()})),
            );
        }
    };
    let mut field = field;
    loop {
        match field.chunk().await {
            Ok(Some(chunk)) => {
                if let Err(error) = file.write_all(&chunk).await {
                    let _ = tokio::fs::remove_file(&temporary).await;
                    return (
                        StatusCode::INTERNAL_SERVER_ERROR,
                        Json(serde_json::json!({"ok":false,"message":error.to_string()})),
                    );
                }
            }
            Ok(None) => break,
            Err(error) => {
                let _ = tokio::fs::remove_file(&temporary).await;
                return (
                    StatusCode::BAD_REQUEST,
                    Json(serde_json::json!({"ok":false,"message":error.to_string()})),
                );
            }
        }
    }
    if let Err(error) = file.flush().await {
        let _ = tokio::fs::remove_file(&temporary).await;
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"ok":false,"message":error.to_string()})),
        );
    }
    drop(file);
    if let Err(error) = tokio::fs::rename(&temporary, &target).await {
        let _ = tokio::fs::remove_file(&temporary).await;
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({"ok":false,"message":error.to_string()})),
        );
    }
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "ok":true,
            "message":format!("模型已上傳：{candidate}"),
            "model":{"name":candidate,"path":target.display().to_string()}
        })),
    )
}

fn folder_slug(name: &str) -> String {
    let mut output = String::new();
    for character in name.chars() {
        if character.is_ascii_alphanumeric() {
            output.push(character.to_ascii_lowercase());
        } else if !output.is_empty() && !output.ends_with('-') {
            output.push('-');
        }
    }
    let slug = output.trim_matches('-');
    if slug.is_empty() {
        "project".to_string()
    } else {
        slug.to_string()
    }
}

async fn generate(
    State(state): State<AppState>,
    headers: axum::http::HeaderMap,
    Json(request): Json<GenerateRequest>,
) -> (StatusCode, Json<ApiResponse>) {
    if request.model.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse {
                ok: false,
                message: "請選擇 GGUF 模型檔案".to_string(),
            }),
        );
    }
    if request.purpose != "general" && request.purpose != "r18" {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse {
                ok: false,
                message: "生成目的只能選擇一般或 R18".to_string(),
            }),
        );
    }

    let root = match selected_root(&state, &headers) {
        Ok(root) => root,
        Err(error) => return api_error(error),
    };
    let profile = match load_config(&root) {
        Ok(config) => {
            let Some(step) = config
                .workflow
                .iter()
                .find(|step| step.id == request.workflow_step_id)
            else {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(ApiResponse {
                        ok: false,
                        message: "請選擇有效的寫作流程階段".to_string(),
                    }),
                );
            };
            if !step.owners.iter().any(|owner| owner == &request.role) {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(ApiResponse {
                        ok: false,
                        message: "所選角色未指派在這個流程階段".to_string(),
                    }),
                );
            }
            let Some(agent) = config
                .agents
                .iter()
                .find(|agent| agent.name == request.role)
            else {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(ApiResponse {
                        ok: false,
                        message: "找不到所選工作人員".to_string(),
                    }),
                );
            };
            if request.purpose == "r18" && !is_adult_age(&agent.age) {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(ApiResponse {
                        ok: false,
                        message: "R18 僅可由設定年齡 18 歲以上的工作人員執行；請選成年角色或調整角色資料。".to_string(),
                    }),
                );
            }
            let assigned = config
                .agents
                .iter()
                .filter(|agent| step.owners.contains(&agent.name))
                .map(|agent| format!("{}（{}；專長：{}）", agent.name, agent.role, agent.tag))
                .collect::<Vec<_>>()
                .join("、");
            let purpose_instruction = if request.purpose == "r18" {
                "\n生成目的：R18 成人向內容。僅描寫明確年滿18歲的虛構成年人，且親密互動必須出於自願。不得描寫、暗示或性化未成年人；若章節上下文包含未成年角色，讓其完全遠離性內容，相關情節改為非情色內容。"
            } else {
                "\n生成目的：一般小說內容；避免加入未要求的情色描寫。"
            };
            format!(
                "{}\n你目前正在執行寫作流程的「{}」階段。這個階段指派的工作人員為：{}。請以「{}」的專業主責完成此階段任務，參考同階段同事的專長；只輸出符合此階段用途的內容。",
                format!(
                    "{}\n工作人員設定：姓名{}，職位{}，年齡{}，專長／標籤{}。",
                    crate::role_prompt(&agent.name),
                    agent.name,
                    agent.role,
                    agent.age,
                    agent.tag
                ),
                step.name,
                assigned,
                agent.name
            ) + purpose_instruction
        }
        Err(error) => return api_error(error),
    };
    let step_name = match load_config(&root) {
        Ok(config) => config
            .workflow
            .into_iter()
            .find(|step| step.id == request.workflow_step_id)
            .map(|step| step.name)
            .unwrap_or_else(|| "寫作階段".to_string()),
        Err(error) => return api_error(error),
    };
    match generate_text(&request, &profile) {
        Ok(text) => {
            match append_workflow_draft(&root, &step_name, &request.role, &request.prompt, &text) {
                Ok(()) => (
                    StatusCode::OK,
                    Json(ApiResponse {
                        ok: true,
                        message: text,
                    }),
                ),
                Err(error) => api_error(error),
            }
        }
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse {
                ok: false,
                message: error.to_string(),
            }),
        ),
    }
}

fn is_adult_age(age: &str) -> bool {
    let years: String = age.chars().filter(char::is_ascii_digit).collect();
    years.parse::<u32>().is_ok_and(|years| years >= 18)
}

fn generate_text(request: &GenerateRequest, role_prompt: &str) -> io::Result<String> {
    let path = std::path::Path::new(&request.model);
    if !path.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("找不到 GGUF 模型：{}", path.display()),
        ));
    }

    let backend = LlamaBackend::init()
        .map_err(|error| io::Error::other(format!("初始化 llama.cpp 後端失敗：{error}")))?;
    let model_params = LlamaModelParams::default().with_n_gpu_layers(request.gpu_layers);
    let model = LlamaModel::load_from_file(&backend, path, &model_params)
        .map_err(|error| io::Error::other(format!("載入 GGUF 模型失敗：{error}")))?;

    let n_ctx = NonZeroU32::new(request.context).unwrap_or(NonZeroU32::new(4096).unwrap());
    let context_params = LlamaContextParams::default()
        .with_n_ctx(Some(n_ctx))
        .with_n_batch(request.context);
    let mut context = model
        .new_context(&backend, context_params)
        .map_err(|error| io::Error::other(format!("建立模型上下文失敗：{error}")))?;

    let chapter_context = request.chapter_context.trim();
    let full_prompt = if chapter_context.is_empty() {
        format!("{}\n\n使用者：{}\n助理：", role_prompt, request.prompt)
    } else {
        format!(
            "{}\n\n目前正在編輯的章節內容（請保持設定與前文一致）：\n{}\n\n本次任務：{}\n助理：",
            role_prompt, chapter_context, request.prompt
        )
    };
    let tokens = model.vocab().tokenize(full_prompt.as_bytes(), true, false);
    if tokens.is_empty() {
        return Err(io::Error::other("提示詞沒有產生任何模型 token"));
    }
    let context_limit = request.context.max(512) as usize;
    if tokens.len().saturating_add(request.tokens as usize) > context_limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "章節內容與提示超過模型上下文長度；請縮短章節、增加上下文長度或減少生成 Token。",
        ));
    }

    let mut batch = LlamaBatch::new(tokens.len().max(512), 1);
    batch
        .add_sequence(&tokens, 0, true)
        .map_err(|error| io::Error::other(format!("建立輸入批次失敗：{error}")))?;
    context
        .decode(&mut batch)
        .map_err(|error| io::Error::other(format!("解碼提示詞失敗：{error}")))?;

    let mut sampler = LlamaSampler::chain(
        [
            LlamaSampler::top_k(40),
            LlamaSampler::top_p(0.95, 1),
            LlamaSampler::temp(0.8),
            LlamaSampler::dist(0x5EED_1234),
        ],
        false,
    );
    let mut position = tokens.len() as i32;
    let mut output = String::new();

    for _ in 0..request.tokens {
        let token = sampler.sample(&context, 0);
        sampler.accept(token);
        if model.vocab().is_eog(token) {
            break;
        }
        let bytes = model.vocab().detokenize(&[token], true, true);
        output.push_str(&String::from_utf8_lossy(&bytes));

        batch.clear();
        batch
            .add(token, position, &[0], true)
            .map_err(|error| io::Error::other(format!("建立生成批次失敗：{error}")))?;
        context
            .decode(&mut batch)
            .map_err(|error| io::Error::other(format!("模型生成失敗：{error}")))?;
        position += 1;
    }
    Ok(output)
}

fn append_workflow_draft(
    root: &std::path::Path,
    step_name: &str,
    role: &str,
    prompt: &str,
    output: &str,
) -> io::Result<()> {
    let path = root.join("manuscript").join("workflow-drafts.md");
    let parent = path
        .parent()
        .ok_or_else(|| io::Error::other("無法解析流程稿件路徑"))?;
    fs::create_dir_all(parent)?;
    let timestamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs();
    use std::io::Write as _;
    let mut file = fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?;
    writeln!(
        file,
        "\n\n---\n\n## {step_name}｜{role}｜{timestamp}\n\n**任務提示：** {prompt}\n\n{output}"
    )
}

#[cfg(test)]
mod tests {
    use super::{append_workflow_draft, chapter_path, is_adult_age};
    use std::{fs, time::SystemTime};

    #[test]
    fn workflow_generations_are_appended_to_project_draft_log() {
        let unique = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock should be after the Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "rust-writing-studio-workflow-test-{}-{unique}",
            std::process::id()
        ));

        append_workflow_draft(&root, "構思撰寫", "霧島蒼", "開場場景", "第一稿")
            .expect("first workflow draft should be written");
        append_workflow_draft(&root, "檢討", "月縞澪", "檢查衝突", "檢討意見")
            .expect("review should be appended");

        let log = fs::read_to_string(root.join("manuscript/workflow-drafts.md"))
            .expect("workflow draft log should exist");
        assert!(log.contains("構思撰寫｜霧島蒼"));
        assert!(log.contains("第一稿"));
        assert!(log.contains("檢討｜月縞澪"));
        assert!(log.contains("檢討意見"));

        fs::remove_dir_all(root).expect("temporary workflow test data should be removed");
    }

    #[test]
    fn chapter_lookup_only_accepts_markdown_files_inside_chapter_folder() {
        let unique = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock should be after the Unix epoch")
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "rust-writing-studio-chapter-test-{}-{unique}",
            std::process::id()
        ));
        let chapters = root.join("manuscript").join("chapters");
        fs::create_dir_all(&chapters).expect("chapter folder should be created");
        fs::write(chapters.join("001-opening.md"), "# Opening\n")
            .expect("chapter fixture should be written");

        assert!(chapter_path(&root, "001-opening.md").is_ok());
        assert!(chapter_path(&root, "../secret.md").is_err());
        assert!(chapter_path(&root, "..\\secret.md").is_err());
        assert!(chapter_path(&root, "notes.txt").is_err());

        fs::remove_dir_all(root).expect("temporary chapter test data should be removed");
    }

    #[test]
    fn r18_age_check_requires_an_explicit_adult_age() {
        assert!(is_adult_age("18歲"));
        assert!(is_adult_age("35 years old"));
        assert!(!is_adult_age("17歲"));
        assert!(!is_adult_age("成年"));
        assert!(!is_adult_age(""));
    }
}
