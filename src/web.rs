use std::fs;
use std::io;
use std::num::NonZeroU32;
use std::path::PathBuf;

use axum::{
    Json, Router,
    extract::State,
    http::{StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::sampling::LlamaSampler;
use serde::{Deserialize, Serialize};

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

#[derive(Deserialize)]
struct GenerateRequest {
    model: String,
    role: String,
    prompt: String,
    #[serde(default)]
    gpu_layers: u32,
    #[serde(default = "default_context")]
    context: u32,
    #[serde(default = "default_tokens")]
    tokens: u32,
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
            .route("/api/init", post(init_studio))
            .route("/api/chapter", post(create_chapter))
            .route("/api/agents", get(agents))
            .route("/api/workflow", get(workflow))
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

async fn status(State(state): State<AppState>) -> Json<StatusResponse> {
    let chapters_dir = state.root.join("manuscript").join("chapters");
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

    Json(StatusResponse {
        chapters,
        words,
        manuscript,
    })
}

async fn init_studio(State(state): State<AppState>) -> (StatusCode, Json<ApiResponse>) {
    match init_manuscript(&state.root) {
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
    Json(request): Json<ChapterRequest>,
) -> (StatusCode, Json<ApiResponse>) {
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

    match create_chapter_file(&state.root, title) {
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

async fn agents() -> Json<serde_json::Value> {
    Json(serde_json::json!([
        {"name":"月縞澪","role":"閱讀與檢討","age":"35歲","tag":"企業課長"},
        {"name":"櫻峰爽子","role":"閱讀與檢討","age":"17歲","tag":"美術部部長"},
        {"name":"獨樂川月奈","role":"閱讀與檢討","age":"31歲","tag":"國語教師"},
        {"name":"陰戶 操奈子","role":"閱讀與檢討","age":"35歲","tag":"文學女教師"},
        {"name":"横浦里絵","role":"閱讀與檢討","age":"16歲","tag":"圖書委員"},
        {"name":"劉川莉央","role":"編輯","age":"32歲","tag":"旅行作家"},
        {"name":"霧島蒼","role":"輕小說作家","age":"28歲","tag":"設定廚"},
        {"name":"曉夏目","role":"總撰寫","age":"—","tag":"風格化分身"}
    ]))
}

async fn workflow() -> Json<serde_json::Value> {
    Json(serde_json::json!([
        {"step":1,"name":"閱讀","owner":"全體閱讀人員"},
        {"step":2,"name":"構思撰寫","owner":"霧島蒼"},
        {"step":3,"name":"檢討","owner":"月縞澪・櫻峰爽子・獨樂川月奈・陰戶 操奈子・横浦里絵"},
        {"step":4,"name":"修改撰寫","owner":"霧島蒼・劉川莉央"},
        {"step":5,"name":"檢討","owner":"全體"},
        {"step":6,"name":"總撰寫","owner":"曉夏目"},
        {"step":7,"name":"閱讀檢查","owner":"全體"},
        {"step":8,"name":"定稿總撰寫","owner":"曉夏目"}
    ]))
}

async fn generate(Json(request): Json<GenerateRequest>) -> (StatusCode, Json<ApiResponse>) {
    if request.model.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse {
                ok: false,
                message: "請選擇 GGUF 模型檔案".to_string(),
            }),
        );
    }

    match generate_text(&request) {
        Ok(text) => (
            StatusCode::OK,
            Json(ApiResponse {
                ok: true,
                message: text,
            }),
        ),
        Err(error) => (
            StatusCode::BAD_REQUEST,
            Json(ApiResponse {
                ok: false,
                message: error.to_string(),
            }),
        ),
    }
}

fn generate_text(request: &GenerateRequest) -> io::Result<String> {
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

    let full_prompt = format!(
        "{}\n\n使用者：{}\n助理：",
        crate::role_prompt(&request.role),
        request.prompt
    );
    let tokens = model.vocab().tokenize(full_prompt.as_bytes(), true, false);
    if tokens.is_empty() {
        return Err(io::Error::other("提示詞沒有產生任何模型 token"));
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
