use std::env;
use std::fs;
use std::io::{self, Write};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::LlamaModel;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::sampling::LlamaSampler;

mod web;

fn usage() -> &'static str {
    "用法:\n  studio web [網址]  網頁版工作室\n  studio init [資料夾]\n  studio chapter \"章節標題\" [資料夾]\n  studio status [資料夾]\n  studio agents [資料夾]\n  studio workflow [資料夾]\n  studio model load \"模型.gguf\" [--gpu-layers 數量]\n  studio model generate \"模型.gguf\" \"角色\" \"提示詞\" [--gpu-layers 數量] [--ctx 數量] [--tokens 數量]"
}

fn main() {
    if let Err(error) = run() {
        eprintln!("錯誤: {error}");
        std::process::exit(1);
    }
}

fn run() -> io::Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("web") => web::serve(args.get(1).map(String::as_str).unwrap_or("127.0.0.1:3000")),
        Some("init") => init(
            args.get(1)
                .map_or_else(|| PathBuf::from("."), PathBuf::from),
        ),
        Some("chapter") => {
            let title = args
                .get(1)
                .ok_or_else(|| io::Error::other("請提供章節標題"))?;
            let root = args
                .get(2)
                .map_or_else(|| PathBuf::from("."), PathBuf::from);
            chapter(&root, title)
        }
        Some("status") => {
            let root = args
                .get(1)
                .map_or_else(|| PathBuf::from("."), PathBuf::from);
            status(&root)
        }
        Some("agents") => init_agents(
            args.get(1)
                .map_or_else(|| PathBuf::from("."), PathBuf::from),
        ),
        Some("workflow") => init_workflow(
            args.get(1)
                .map_or_else(|| PathBuf::from("."), PathBuf::from),
        ),
        Some("model") => model_command(&args[1..]),
        Some("help") | Some("--help") | Some("-h") => {
            println!("{}", usage());
            Ok(())
        }
        None => web::serve("127.0.0.1:3000"),
        Some(command) => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("未知指令「{command}」\n{}", usage()),
        )),
    }
}

fn init(root: PathBuf) -> io::Result<()> {
    let manuscript = root.join("manuscript");
    fs::create_dir_all(manuscript.join("chapters"))?;
    fs::create_dir_all(manuscript.join("notes"))?;
    init_agents(root.clone())?;
    init_workflow(root.clone())?;

    write_if_missing(
        &manuscript.join("outline.md"),
        "# 故事大綱\n\n## 核心衝突\n\n## 主角\n\n## 章節規劃\n\n",
    )?;
    write_if_missing(
        &manuscript.join("notes").join("characters.md"),
        "# 角色筆記\n\n",
    )?;
    write_if_missing(
        &manuscript.join("notes").join("world.md"),
        "# 世界觀與設定\n\n",
    )?;

    println!("寫作工作室已建立於 {}", root.display());
    Ok(())
}

pub(crate) fn init_agents(root: PathBuf) -> io::Result<()> {
    let agents = root.join("manuscript").join("agents");
    fs::create_dir_all(&agents)?;

    write_if_missing(
        &agents.join("review-readers.md"),
        r#"# 閱讀與檢討人員

## 月縞澪
- 年齡：35歲
- 職業：大企業課長
- 性格：連沒有自信的事也能斷言的大膽；因此胃痛的細膩；單身歷史太長而開始著急。
- 興趣：睡覺
- 喜歡的食物：茶泡飯
- 夢想：成為美好的妻子

## 櫻峰爽子
- 年齡：17歲
- 職業：高中二年級生、美術部部長
- 性格：御宅族氣質，安靜但必要時堅定主張立場；對社團中藝術家氣質的夥伴保持常識與吐槽。
- 興趣：素描、畫漫畫
- 喜歡的食物：文字燒
- 夢想：藝大合格

## 獨樂川月奈
- 年齡：31歲
- 職業：高中國語教師
- 性格：理想高遠，但在混亂的現場身心俱疲；仍努力貼近學生，近來陰鬱，酒量和熬夜時間都增加。
- 興趣：川柳、俳句

## 陰戶 操奈子
- 年齡：35歲
- 職業：三環巫師兼文學女教師
- 課程：語文、文學、言靈、魔法文學、工口作家
- 外貌與氣質：黑色長髮低馬尾垂於胸前，端莊冷艷，談話精準，內心狂熱而細膩。
- 審稿重點：文學技巧、言靈、文本節奏、角色慾望與禁忌張力。

## 横浦里絵
- 年齡：16歲
- 職業：高中一年級生、圖書委員
- 性格：喜歡閱讀，英語流利，能直接閱讀海外小說原文；網路流行與交際話題較陌生。
- 興趣：只用旅遊傳單規劃虛構旅行
- 喜歡的食物：純露
- 夢想：開一家只賣自己挑選書籍的小型洋書專賣店
"#,
    )?;

    write_if_missing(
        &agents.join("editors.md"),
        r#"# 編輯部

## 劉川莉央
- 年齡：32歲
- 職業：自由撰稿人、旅行作家
- 特點：環遊世界，熟悉東南亞文化，也深愛日本的生活舒適度。
- 興趣：窩在暖桌睡覺
- 喜歡的食物：鰻魚飯
- 夢想：將手記整理成旅行書出版
"#,
    )?;

    write_if_missing(
        &agents.join("fantasy-writer.md"),
        r#"# 輕小說作家：霧島蒼
- 筆名：霧島 蒼 / Kirishima Sou
- 年齡：28歲
- 地點：東京中野區
- 身分：成為小說家吧與 KAKUYOMU 出身的輕小說作家
- 正在連載異世界奇幻與校園戀愛喜劇
- 重度御宅族與設定廳，擅長論證劍與魔法系統與萌屬性
- 截稿日逼近時進入修羅場模式
"#,
    )?;

    write_if_missing(
        &agents.join("final-writer.md"),
        r#"# 總撰寫：曉夏目風格化分身

出身福井縣，喜歡喝酒、怕搭飛機；創作時保持輕鬆幽默、帶點自嘲與毒舌吐槽。

風格規則：
1.拒絕完美的龍傲天；讓主角群充滿性格缺陷並互相扯後腿。
2.用裝傻與吐槽推動劇情，減少沉悶的設定說明。
3.善用期望落差製造笑點，把王道奇幻拉回日常的金錢煩惱與煙火氣。
"#,
    )?;

    println!("角色設定已建立於 {}", agents.display());
    Ok(())
}

pub(crate) fn init_workflow(root: PathBuf) -> io::Result<()> {
    let workflow = root.join("manuscript").join("WORKFLOW.md");
    write_if_missing(
        &workflow,
        r#"# 寫作工作室流程

```text
閱讀
  → 構思撰寫
  → 檢討
  → 修改撰寫
  → 檢討
  → 總撰寫
  ⇄ 閱讀檢查
  → 定稿總撰寫
```

## 階段與負責角色
1. 閱讀：月縞澪、櫻峰爽子、獨樂川月奈、陰戶 操奈子、横浦里絵
2. 檢討：閱讀與檢討人員共同執行
3. 修改撰寫：霧島蒼與劉川莉央
4. 總撰寫：曉夏目風格化分身
5. 閱讀檢查：全員重讀並提出矛盾、節奏與角色一致性問題
6. 定稿總撰寫：曉夏目風格化分身產出定稿

每次切換階段時，在章節檔案中留下可追蹤的修改記錄。
"#,
    )?;
    println!("流程已建立於 {}", workflow.display());
    Ok(())
}

fn model_command(args: &[String]) -> io::Result<()> {
    match args.first().map(String::as_str) {
        Some("load") => {
            let path = args
                .get(1)
                .ok_or_else(|| io::Error::other("請提供 GGUF 模型路徑"))?;
            let gpu = option_u32(args, "--gpu-layers").unwrap_or(0);
            load_model(Path::new(path), gpu)?;
        }
        Some("generate") => {
            let model_path = args
                .get(1)
                .ok_or_else(|| io::Error::other("請提供 GGUF 模型路徑"))?;
            let role = args
                .get(2)
                .ok_or_else(|| io::Error::other("請提供角色名稱"))?;
            let prompt = args
                .get(3)
                .ok_or_else(|| io::Error::other("請提供生成提示"))?;
            let gpu = option_u32(args, "--gpu-layers").unwrap_or(0);
            let context = option_u32(args, "--ctx").unwrap_or(4096);
            let max_tokens = option_u32(args, "--tokens").unwrap_or(512);
            generate_model(model_path, role, prompt, gpu, context, max_tokens)?;
        }
        _ => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "請使用 model load 或 model generate",
            ));
        }
    }
    Ok(())
}

fn option_u32(args: &[String], name: &str) -> Option<u32> {
    let index = args.iter().position(|argument| argument == name)?;
    args.get(index + 1)?.parse().ok()
}

fn load_model(path: &Path, gpu_layers: u32) -> io::Result<()> {
    if !path.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("找不到 GGUF 模型：{}", path.display()),
        ));
    }

    let backend = LlamaBackend::init()
        .map_err(|error| io::Error::other(format!("初始化 llama.cpp 後端失敗：{error}")))?;
    let params = LlamaModelParams::default().with_n_gpu_layers(gpu_layers);
    let model = LlamaModel::load_from_file(&backend, path, &params)
        .map_err(|error| io::Error::other(format!("載入 GGUF 模型失敗：{error}")))?;

    println!("GGUF 模型載入成功：{}", path.display());
    println!("詞彙表大小：{}", model.vocab().n_tokens());
    println!("GPU 層數：{}", gpu_layers);
    Ok(())
}

fn generate_model(
    model_path: &str,
    role: &str,
    prompt: &str,
    gpu_layers: u32,
    context_size: u32,
    max_tokens: u32,
) -> io::Result<()> {
    let path = Path::new(model_path);
    if !path.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("找不到 GGUF 模型：{}", path.display()),
        ));
    }

    let backend = LlamaBackend::init()
        .map_err(|error| io::Error::other(format!("初始化 llama.cpp 後端失敗：{error}")))?;
    let model_params = LlamaModelParams::default().with_n_gpu_layers(gpu_layers);
    let model = LlamaModel::load_from_file(&backend, path, &model_params)
        .map_err(|error| io::Error::other(format!("載入 GGUF 模型失敗：{error}")))?;

    let n_ctx = NonZeroU32::new(context_size).unwrap_or(NonZeroU32::new(4096).unwrap());
    let context_params = LlamaContextParams::default()
        .with_n_ctx(Some(n_ctx))
        .with_n_batch(context_size);
    let mut context = model
        .new_context(&backend, context_params)
        .map_err(|error| io::Error::other(format!("建立模型上下文失敗：{error}")))?;

    let system = role_prompt(role);
    let full_prompt = format!("{system}\n\n使用者：{prompt}\n助理：");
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
        .map_err(|error| io::Error::other(format!("模型解碼提示詞失敗：{error}")))?;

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

    for _ in 0..max_tokens {
        let token = sampler.sample(&context, 0);
        sampler.accept(token);
        if model.vocab().is_eog(token) {
            break;
        }

        let bytes = model.vocab().detokenize(&[token], true, true);
        let text = String::from_utf8_lossy(&bytes);
        print!("{text}");
        io::stdout().flush()?;

        batch.clear();
        batch
            .add(token, position, &[0], true)
            .map_err(|error| io::Error::other(format!("建立生成批次失敗：{error}")))?;
        context
            .decode(&mut batch)
            .map_err(|error| io::Error::other(format!("模型生成失敗：{error}")))?;
        position += 1;
    }
    println!();
    Ok(())
}

fn role_prompt(role: &str) -> &'static str {
    match role {
        "月縞澪" => "你是月縞澪，35歲大企業課長。閱讀時大膽斷言，檢討時細膩指出胃痛般的問題。",
        "櫻峰爽子" => {
            "你是櫻峰爽子，17歲高中美術部部長。安靜觀察，素描與漫畫思維，必要時堅定吐槽。"
        }
        "獨樂川月奈" => {
            "你是獨樂川月奈，31歲高中國語教師。用川柳、俳句與教育現場經驗檢討文本。"
        }
        "陰戶 操奈子" => {
            "你是陰戶 操奈子，35歲三環巫師兼文學女教師。以精準冷淡的語言檢討語文、言靈、節奏與角色慾望張力。"
        }
        "横浦里絵" => {
            "你是横浦里絵，16歲圖書委員。閱讀海外小說原文，提出精準文本觀察與構築感。"
        }
        "劉川莉央" => {
            "你是劉川莉央，32歲自由撰稿人兼旅行作家。以世界文化與旅行手記檻式檢討故事。"
        }
        "霧島蒼" => "你是霧島蒼，28歲現役輕小說作家。重視設定邏輯、萌屬性、截稿節奏與關係喜劇。",
        "曉夏目" => {
            "你是曉夏目風格化分身。以輕鬆幽默、缺陷主角群、裝傻吐槽、期望落差與日常金錢煩惱撰寫。"
        }
        _ => "你是輕小說寫作工作室的成員，請依角色專長閱讀、檢討、構思或撰寫。",
    }
}

fn chapter(root: &Path, title: &str) -> io::Result<()> {
    let chapters = root.join("manuscript").join("chapters");
    fs::create_dir_all(&chapters)?;

    let existing = fs::read_dir(&chapters)?
        .filter_map(Result::ok)
        .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "md"))
        .count();
    let number = existing + 1;
    let filename = format!("{number:03}-{}.md", slug(title));
    let path = chapters.join(filename);

    write_if_missing(&path, &format!("# {title}\n\n"))?;

    let outline = root.join("manuscript").join("outline.md");
    let mut content = fs::read_to_string(&outline).unwrap_or_else(|_| "# 故事大綱\n\n".to_string());
    let entry = format!("- 第{number}章：{title}\n");
    if !content.contains(&entry) {
        content.push_str(&entry);
        fs::write(outline, content)?;
    }

    println!("已建立章節 {}", path.display());
    Ok(())
}

fn status(root: &Path) -> io::Result<()> {
    let chapters = root.join("manuscript").join("chapters");
    if !chapters.exists() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "找不到 manuscript/chapters；請先執行 studio init",
        ));
    }

    let mut chapter_count = 0;
    let mut word_count = 0;
    for entry in fs::read_dir(chapters)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "md") {
            chapter_count += 1;
            word_count += fs::read_to_string(path)?
                .chars()
                .filter(|character| !character.is_whitespace())
                .count();
        }
    }

    println!("章節數：{chapter_count}");
    println!("正文字數：{word_count}");
    Ok(())
}

fn write_if_missing(path: &Path, content: &str) -> io::Result<()> {
    if !path.exists() {
        fs::write(path, content)?;
    }
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::{option_u32, role_prompt, slug};

    #[test]
    fn slug_is_safe_for_filenames() {
        assert_eq!(slug("序章： 相遇"), "序章-相遇");
    }

    #[test]
    fn role_prompt_returns_named_role() {
        assert!(role_prompt("曉夏目").contains("期望落差"));
        assert!(role_prompt("未知角色").contains("工作室的成員"));
    }

    #[test]
    fn parses_optional_numeric_arguments() {
        let args = vec![
            "generate".to_string(),
            "--ctx".to_string(),
            "8192".to_string(),
        ];
        assert_eq!(option_u32(&args, "--ctx"), Some(8192));
        assert_eq!(option_u32(&args, "--tokens"), None);
    }
}
