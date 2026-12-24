use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

fn usage() -> &'static str {
    "用法:\n  studio init [資料夾]\n  studio chapter \"章節標題\" [資料夾]\n  studio status [資料夾]"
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
        Some("help") | Some("--help") | Some("-h") | None => {
            println!("{}", usage());
            Ok(())
        }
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
