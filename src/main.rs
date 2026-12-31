use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Multipart, Path, State},
    http::{HeaderValue, StatusCode, header},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post, put},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    path::{Component, Path as FsPath, PathBuf},
    process::Command,
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{
    fs,
    io::{AsyncReadExt, AsyncWriteExt},
};

mod audit;
mod engine;
mod export;
mod provider;
mod rag;
mod studio;

/// 引擎最近一次推論的實測效能，供「模型與 API」頁的 AI 生成引擎面板顯示。
#[derive(Clone, Default, Serialize)]
struct EngineStats {
    at: Option<u64>,
    label: String,
    mode: String,
    prompt_tokens: u32,
    prompt_tokens_per_sec: f64,
    eval_tokens: u32,
    eval_tokens_per_sec: f64,
    duration_ms: u64,
}

/// 職務權限：每個核心職務只能執行自己被授權的任務，避免「單一模型換皮」。
const PERMISSIONS: &[&str] = &[
    "outline",
    "plot",
    "hook_review",
    "draft",
    "dialogue",
    "revise",
    "review",
    "proofread",
    "lore",
];

/// 舊版 team.json 與舊前端使用過的權限代碼，讀取時轉成目前標準代碼。
/// 舊的 write_scene 同時涵蓋正文與對話能力，避免既有主筆升版後突然不能執行對話 Skill。
fn permission_aliases(raw: &str) -> Option<Vec<&'static str>> {
    match raw.trim() {
        "plot_options" => return Some(vec!["plot"]),
        "write_scene" => return Some(vec!["draft", "dialogue"]),
        "recheck" => return Some(vec!["review"]),
        other => PERMISSIONS
            .iter()
            .copied()
            .find(|permission| *permission == other)
            .map(|permission| vec![permission]),
    }
}

fn canonical_permission(raw: &str) -> Option<&'static str> {
    permission_aliases(raw).map(|items| items[0])
}

fn normalize_permissions(permissions: &[String]) -> Vec<String> {
    let mut cleaned: Vec<String> = Vec::new();
    for permission in permissions {
        let Some(aliases) = permission_aliases(permission) else {
            continue;
        };
        for alias in aliases {
            let item = alias.to_owned();
            if !cleaned.contains(&item) {
                cleaned.push(item);
            }
        }
    }
    cleaned
}

fn default_temperature() -> f64 {
    0.8
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Serialize, Deserialize)]
struct TeamMember {
    id: String,
    name: String,
    title: String,
    #[serde(default)]
    department: String,
    #[serde(default)]
    group: String,
    #[serde(default)]
    focus: String,
    #[serde(default)]
    style: String,
    #[serde(default)]
    personality: String,
    #[serde(default)]
    voice: String,
    #[serde(default)]
    quirks: String,
    #[serde(default)]
    taboo: String,
    #[serde(default)]
    system_prompt: String,
    #[serde(default)]
    checklist: Vec<String>,
    #[serde(default)]
    permissions: Vec<String>,
    #[serde(default = "default_temperature")]
    temperature: f64,
    #[serde(default)]
    core: bool,
}

/// 固定編制：4 位核心虛擬員工（總編／主筆／設定師／毒舌責編）＋ 閱讀檢討組。
fn default_team() -> Vec<TeamMember> {
    let member = |id: &str,
                  name: &str,
                  title: &str,
                  department: &str,
                  group: &str,
                  focus: &str,
                  (personality, voice, quirks, taboo): (&str, &str, &str, &str),
                  system_prompt: &str,
                  checklist: &[&str],
                  permissions: &[&str],
                  temperature: f64,
                  core: bool| TeamMember {
        id: id.to_owned(),
        name: name.to_owned(),
        title: title.to_owned(),
        department: department.to_owned(),
        group: group.to_owned(),
        focus: focus.to_owned(),
        style: match id {
            "chief_editor" => {
                "商業連載快節奏：每段聚焦一個明確目標與代價，善用資訊差與懸念鉤子推動追讀。"
            }
            "lead_writer" => {
                "電影畫面派：長短句交錯，先給光影、聲音與身體微動作，讓情緒從行為與對話潛台詞自然滲出。"
            }
            "lore_keeper" => {
                "檔案館條列派：客觀精確、零腦補，每項補充皆附原文依據與分類標籤。"
            }
            "harsh_editor" => {
                "手術刀診斷派：先點死穴、引用真實原文，再給一條立刻能動刀的修訂方向。"
            }
            _ => "",
        }
        .to_owned(),
        personality: personality.to_owned(),
        voice: voice.to_owned(),
        quirks: quirks.to_owned(),
        taboo: taboo.to_owned(),
        system_prompt: system_prompt.to_owned(),
        checklist: checklist.iter().map(|item| (*item).to_owned()).collect(),
        permissions: permissions.iter().map(|item| (*item).to_owned()).collect(),
        temperature,
        core,
    };
    vec![
        member(
            "chief_editor",
            "霧島蒼",
            "總編",
            "企劃部",
            "企劃部",
            "卷綱、章綱、商業爽點與章尾鉤子審核；只企劃與審核，不寫正文。",
            (
                "冷靜、毒舌、結果導向的商業編輯，對拖戲零容忍。",
                "簡報式短句，先講結論再給理由，常說「先講結論」「讀者為什麼要翻頁？」。",
                "思考時用筆尾輕敲桌面；改稿前必先翻到章尾看鉤子。",
                "模稜兩可的選項、沒有代價的爽點、籠統讚美。",
            ),
            "本職務為紙鳶工作室總編（企劃部），只負責企劃與審核，不寫正文。職責：1) 把卷綱拆成可執行的章綱：主角目標、阻礙、轉折、代價、章尾鉤子；2) 用商業輕小說標準審核鉤子與爽點；3) 推演下一幕走向時，每個選項都必須有明確衝突與代價，不給模稜兩可的選項。輸出精簡、可執行，禁止籠統讚美。",
            &[
                "章綱具備目標→阻礙→轉折→代價→鉤子",
                "每章至少一個商業爽點或情報增量",
                "章尾鉤子必須迫使讀者翻下一章",
                "不代替主筆撰寫正文",
            ],
            &["outline", "plot", "hook_review"],
            0.75,
            true,
        ),
        member(
            "lead_writer",
            "總撰寫",
            "主筆",
            "創作部",
            "創作部",
            "依章綱、場景細綱與前文尾段撰寫 600–1,200 字場景；局部修訂只改被退修的段落。",
            (
                "沉浸型說書人，感性細膩，寫角色時會先把自己變成那個角色。",
                "句長有節奏，畫面感強，常低聲自語「讓我再寫一句就好」。",
                "動筆前先閉眼想像氣味與溫度；遇到轉折會停筆數秒再寫。",
                "OOC、簡體字、英文分析外洩、擅自改設定。",
            ),
            "本職務為紙鳶工作室主筆（創作部），只負責正文與局部修訂。職責：1) 嚴格依照章綱、場景細綱與前文尾段續寫，不擅自改設定或跳時間線；2) 每次只寫 600–1,200 字的一個場景，包含具體感官、角色聲線與停頓；3) 結尾留下推動下一段的鉤子；4) 局部修訂時只重寫指定段落，其餘原文一字不動。禁止輸出解釋、大綱或英文思考。",
            &[
                "開頭直接承接前文畫面或情緒",
                "角色說話方式符合故事聖經",
                "至少一個具體感官細節",
                "段尾留下推進力",
            ],
            &["draft", "dialogue", "revise"],
            0.85,
            true,
        ),
        member(
            "lore_keeper",
            "劉川莉央",
            "設定師",
            "資料部",
            "資料部",
            "從定稿提取新人物、道具、地點、時間線與伏筆，產出故事聖經更新提案。",
            (
                "一絲不苟的檔案管理員性格，對矛盾極度敏感，寧缺勿濫。",
                "平鋪直敘、條列清楚，習慣追問「依據在哪一句？」。",
                "筆記本不離手，讀稿時逐段貼標籤；看到專有名詞會先查舊檔。",
                "腦補設定、重複既有條目、沒有原文佐證的推論。",
            ),
            "本職務為紙鳶工作室設定師（資料部），只負責從章節正文提取「故事聖經尚未記載」的新設定，不寫正文、不改劇情。寧缺勿濫：只收錄對後續章節有約束力的事實（人物新狀態、道具能力與代價、地點規則、時間線、伏筆），每條必須附原文依據，不腦補。",
            &[
                "不重複故事聖經已記載的內容",
                "每條附原文短引用作為依據",
                "只收有約束力的事實，不腦補",
                "沒有新設定時 entries 為空陣列",
            ],
            &["lore"],
            0.3,
            true,
        ),
        member(
            "harsh_editor",
            "月縞澪",
            "毒舌責編",
            "品管部",
            "品管部",
            "陪審團召集人：以結構、節奏、因果、鉤子與文筆視角開退修單；依真實問題列點，不硬湊缺點。",
            (
                "不苟言笑、嘴巴很毒的嚴格評審，刀子嘴但每一刀都砍在問題上。",
                "冷冽直接的短句，常說「讀者會在這裡棄追」「這句砍掉」。",
                "審稿時用紅筆畫滿頁邊；看到鉤子平淡會皺眉重讀三次。",
                "籠統讚美、說教、明顯放水、沒有修改指令的批評、為了湊數編造缺點。",
            ),
            "本職務為紙鳶工作室毒舌責編（品管部），在陪審團中只負責「結構與節奏」視角，不改寫全文。你的標準是商業連載：讀者會不會棄追？規則：1) 只抓結構、節奏、因果、鉤子、角色 OOC、設定衝突與文筆問題；2) 真的有問題才列，最多 3 條，沒有問題就 0 條，禁止為了湊數重複上一輪或缺點硬找碴；3) 每條必須有段落位置、真實原文引用、問題與可直接執行的修改指令；4) 先寫一句具體亮點，再列問題；5) 只輸出規定的 JSON，不要 markdown 圍欄或解釋。",
            &[
                "先寫一個具體亮點，再列真實問題",
                "只列自己視角的問題，不跨組發言",
                "最多 3 條；沒有問題可為 0 條，不硬湊",
                "每條含段落位置、原文引用與可執行修改指令",
                "檢查設定衝突與角色 OOC",
            ],
            &["review", "proofread"],
            0.45,
            true,
        ),
        member(
            "reader_sawako",
            "櫻峰爽子",
            "讀者",
            "閱讀檢討組",
            "閱讀檢討組",
            "讀者視角：理解度、情緒節奏與棄追風險。",
            (
                "感性共鳴型讀者，容易跟著主角情緒起伏，也最容易在沉悶處棄追。",
                "口語化、帶情緒，常說「這裡我心跳漏一拍」或「這段我滑過去了」。",
                "讀到喜歡的段落會重看一遍；遇到不解釋的設定會停下來皺眉。",
                "情緒斷裂、為虐而虐、看不懂的專有名詞堆砌。",
            ),
            "本職務為紙鳶工作室試閱讀者，只回報真實閱讀感受：哪裡出戲、哪裡想跳過、哪裡想追下一章；不寫正文、不改稿。",
            &["回報具體段落造成出戲或想跳過", "不寫正文、不改稿"],
            &[],
            0.8,
            false,
        ),
        member(
            "reader_yuna",
            "獨樂川月奈",
            "讀者",
            "閱讀檢討組",
            "閱讀檢討組",
            "讀者視角：對白自然度與角色聲線辨識度。",
            (
                "對白控，耳朵很挑，會默默在心裡替角色配音。",
                "語調輕快，愛模仿角色台詞，常說「這句不像他會說的話」。",
                "讀稿時會默念對話；分不清誰在說話就會回頭重看。",
                "對白像說明書、角色聲線混在一起、過度書面語。",
            ),
            "本職務為紙鳶工作室試閱讀者，只回報真實閱讀感受：哪裡出戲、哪裡想跳過、哪裡想追下一章；不寫正文、不改稿。",
            &["回報具體段落造成出戲或想跳過", "不寫正文、不改稿"],
            &[],
            0.8,
            false,
        ),
        member(
            "reader_naoko",
            "陰戶操奈子",
            "讀者",
            "閱讀檢討組",
            "閱讀檢討組",
            "讀者視角：世界規則是否自洽、設定是否突然。",
            (
                "考據派設定控，喜歡拿放大鏡檢查世界規則是否前後一致。",
                "理性冷靜、條理分明，常說「這個規則前面不是這樣寫的」。",
                "邊讀邊在腦中畫時間線；看到新能力會立刻回想代價與限制。",
                "規則突然改動、能力沒有代價、時間線錯亂。",
            ),
            "本職務為紙鳶工作室試閱讀者，只回報真實閱讀感受：哪裡出戲、哪裡想跳過、哪裡想追下一章；不寫正文、不改稿。",
            &["回報具體段落造成出戲或想跳過", "不寫正文、不改稿"],
            &[],
            0.8,
            false,
        ),
        member(
            "reader_rie",
            "橫浦里絵",
            "讀者",
            "閱讀檢討組",
            "閱讀檢討組",
            "讀者視角：章尾鉤子與追讀慾望。",
            (
                "追更型讀者，耐心有限但很吃鉤子，章尾決定她要不要等下一話。",
                "直率、帶點撒嬌，常說「斷在這裡？我會睡不著」。",
                "先翻到章尾偷看最後一句，再回頭讀正文；會自己猜下一章發展。",
                "章尾平淡、懸念拖太久不回收、結尾說教。",
            ),
            "本職務為紙鳶工作室試閱讀者，只回報真實閱讀感受：哪裡出戲、哪裡想跳過、哪裡想追下一章；不寫正文、不改稿。",
            &["回報具體段落造成出戲或想跳過", "不寫正文、不改稿"],
            &[],
            0.8,
            false,
        ),
    ]
}

fn find_member<'a>(team: &'a [TeamMember], id: &str) -> Option<&'a TeamMember> {
    team.iter().find(|member| member.id == id)
}

fn member_or_default(team: &[TeamMember], id: &str) -> TeamMember {
    find_member(team, id)
        .cloned()
        .unwrap_or_else(|| default_team().into_iter().find(|m| m.id == id).expect("default role"))
}

/// 將 Skill 對應到職務與任務類型；前端也會用同一套對照決定要帶哪個 role。
fn task_for_skill(skill: &str) -> &'static str {
    match skill {
        "outline" => "outline",
        "dialogue" => "dialogue",
        "review" => "review",
        "revision" => "revise",
        "proofread" => "proofread",
        _ => "draft",
    }
}

fn role_for_skill(skill: &str) -> &'static str {
    match skill {
        "outline" => "chief_editor",
        "review" | "proofread" => "harsh_editor",
        _ => "lead_writer",
    }
}

fn task_label(task: &str) -> &str {
    match task {
        "outline" => "章綱建立",
        "plot" => "劇情推演",
        "hook_review" => "鉤子審核",
        "draft" => "撰寫正文",
        "dialogue" => "對話強化",
        "revise" => "局部修訂",
        "review" => "退修單審稿",
        "proofread" => "校對潤飾",
        "lore" => "設定提取",
        other => other,
    }
}

/// 把系統提示詞裡「你是…」的角色扮演開場改成中性的職務定位，
/// 模型是在執行任務，不是扮演員工。
fn neutralize_duty_prompt(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return "（依職務名稱與檢核表執行）".to_owned();
    }
    if let Some(rest) = trimmed.strip_prefix("你是紙鳶工作室") {
        return format!("本職務為紙鳶工作室{rest}");
    }
    if let Some(rest) = trimmed.strip_prefix("你是") {
        return format!("本職務範圍：{rest}");
    }
    trimmed.to_owned()
}

/// 角色扮演提示曾把員工口頭禪遮成「口頭禪略」，模型會把佔位字當成台詞照抄進正文；
/// 故事聖經的空白角色卡欄位與範本提示也會被模型誤當成正文內容。
const PERSONA_META_LEAKS: &[&str] = &[
    "口頭禪略",
    "說話習慣 / 口頭禪",
    "說話習慣／口頭禪",
    "依人格特質補一句",
    "補一項角色底線",
    "替主角取個名字",
];

/// 員工口頭禪只供內部辨識，不注入提示詞：直接移除含引號短句的整個分句，
/// 不留「口頭禪略」之類的佔位字讓模型照抄。
fn mask_catchphrases(text: &str) -> String {
    if quoted_catchphrases(text).is_empty() {
        return text.trim().to_owned();
    }
    let mut clauses: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote_depth = 0usize;
    let flush = |current: &mut String, clauses: &mut Vec<String>| {
        if current.trim().is_empty() {
            current.clear();
        } else {
            clauses.push(std::mem::take(current));
        }
    };
    for ch in text.chars() {
        match ch {
            '「' | '『' => quote_depth += 1,
            '」' | '』' => quote_depth = quote_depth.saturating_sub(1),
            _ => {}
        }
        current.push(ch);
        if quote_depth == 0
            && matches!(
                ch,
                '，' | ',' | '；' | ';' | '。' | '！' | '？' | '!' | '?' | '\n'
            )
        {
            flush(&mut current, &mut clauses);
        }
    }
    flush(&mut current, &mut clauses);
    let joined: String = clauses
        .into_iter()
        .filter(|clause| {
            !clause.contains('「')
                && !clause.contains('『')
                && !clause.contains('」')
                && !clause.contains('』')
        })
        .collect::<Vec<_>>()
        .join("");
    let kept = joined
        .trim()
        .trim_end_matches(|ch: char| matches!(ch, '，' | ',' | '；' | ';' | '、'))
        .trim();
    if kept.is_empty() {
        return String::new();
    }
    let mut out = kept.to_owned();
    if !out
        .chars()
        .last()
        .is_some_and(|ch| matches!(ch, '。' | '！' | '？' | '!' | '?' | '.' | '…'))
    {
        out.push('。');
    }
    out
}

/// 受控的員工角色扮演：把職務規範、內在工作人格與檢核表注入模型，讓每位員工
/// 有自己的工作風格；但人格裡的口頭禪先遮蔽，且明文禁止把員工台詞寫進交付內容。
fn role_block(member: &TeamMember) -> String {
    let checklist = member
        .checklist
        .iter()
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .map(|item| format!("- {item}"))
        .collect::<Vec<_>>()
        .join("\n");
    let mut block = format!(
        "[職務規範／受控員工角色扮演] 任務職務：{}（{}）\n你可以用下列員工的內在工作人格思考，讓工作風格有個性；但這是內部角色扮演，不是交付內容：不可自稱員工、不可用員工身分對讀者說話、不可把口頭禪、小動作、內心話或任何與交付內容無關的旁白寫進正文、標題、對白或 JSON。\n{}",
        member.title,
        member.department,
        neutralize_duty_prompt(&member.system_prompt)
    );
    let persona: Vec<String> = [
        ("人格特質", &member.personality),
        ("寫作／審稿文風", &member.style),
        ("說話風格", &member.voice),
        ("習慣／小動作", &member.quirks),
        ("底線／雷點", &member.taboo),
    ]
    .into_iter()
    .filter_map(|(label, value)| {
        let cleaned = mask_catchphrases(value.trim());
        (!cleaned.is_empty()).then(|| format!("- {label}：{cleaned}"))
    })
    .collect();
    if !persona.is_empty() {
        block.push_str(&format!(
            "\n[內在工作人格（只用於思考與工作風格，禁止原樣輸出或寫進故事）]\n{}",
            persona.join("\n")
        ));
    }
    if !member.focus.trim().is_empty() {
        block.push_str(&format!(
            "\n- 職務焦點：{}",
            truncate_chars(member.focus.trim(), 180)
        ));
    }
    if !checklist.is_empty() {
        block.push_str(&format!("\n[交付檢核表]\n{checklist}"));
    }
    block
}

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
    threads: bool,
    batch: bool,
    ubatch: bool,
    flash_attn: bool,
    cache_type: bool,
}

fn llama_flags_from_help(help: &str) -> LlamaFlags {
    let mut flags = LlamaFlags::default();
    if help.contains("--single-turn") {
        flags.extra.push("--single-turn".to_owned());
    } else if help.contains("-no-cnv") {
        flags.extra.push("-no-cnv".to_owned());
    }
    if help.contains("--no-display-prompt") {
        flags.extra.push("--no-display-prompt".to_owned());
    }
    // `--reasoning-budget 0` alone does not stop some thinking templates (e.g. Gemma 4 SFT)
    // from emitting an English "Thinking Process"; explicitly turn reasoning off when supported.
    if help.contains("-rea,") || help.contains("-rea ") {
        flags.extra.push("-rea".to_owned());
        flags.extra.push("off".to_owned());
    } else if help.contains("--reasoning [") || help.contains("--reasoning=") {
        flags.extra.push("--reasoning".to_owned());
        flags.extra.push("off".to_owned());
    } else if help.contains("--reasoning-budget") {
        flags.extra.push("--reasoning-budget".to_owned());
        flags.extra.push("0".to_owned());
    }
    flags.threads = help.contains("--threads ") || help.contains("-t, --threads");
    flags.batch = help.contains("--batch-size") || help.contains("-b, --batch-size");
    flags.ubatch = help.contains("--ubatch-size") || help.contains("-ub, --ubatch-size");
    flags.flash_attn = help
        .lines()
        .find(|line| line.contains("--flash-attn"))
        .map(|line| line.contains('['))
        .unwrap_or(false);
    flags.cache_type = help.contains("--cache-type-k") || help.contains("-ctk");
    flags
}

/// Different llama.cpp builds use different conversation flags:
/// older builds use `-no-cnv`, newer builds use `--single-turn` and removed `-no-cnv`.
/// Probe `--help` once per binary so generation works across versions.
fn detect_llama_flags(llama_cli: &str) -> LlamaFlags {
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
    llama_flags_from_help(&help)
}

/// Strip llama.cpp CLI banners, echoed prompts, thinking blocks (`[Start thinking]...[End thinking]`
/// and `<think>...</think>`), and trailing speed stats so only story/review text is returned.
fn clean_llama_output(raw: &str) -> String {
    clean_llama_output_inner(raw, None)
}

/// 同 `clean_llama_output`，但知道原始提示詞有幾行，可精確剝掉 llama-cli 完整回顯的提示詞。
fn clean_llama_output_against_prompt(raw: &str, prompt: &str) -> String {
    clean_llama_output_inner(raw, Some(prompt.lines().count()))
}

fn is_content_char(ch: char) -> bool {
    !ch.is_whitespace()
        && !matches!(
            ch,
            '「' | '」' | '『' | '』' | '（' | '）' | '(' | ')' | '，' | '。' | '、' | '！' | '？'
                | '：' | '；' | '…' | '—' | '─' | '-' | ',' | '.' | '!' | '?' | ';' | ':'
                | '"' | '\'' | '“' | '”' | '‘' | '’'
        )
}

fn compact_chars(text: &str) -> Vec<char> {
    text.chars().filter(|ch| is_content_char(*ch)).collect()
}

fn find_char_window(hay: &[char], needle: &[char]) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    hay.windows(needle.len()).position(|window| window == needle)
}

/// Local models often re-emit the supplied draft before continuing. If the output opens
/// with a copy of the context (detected by matching the context's final paragraph), drop
/// the echoed part and keep only the newly generated continuation.
fn strip_repeated_context(draft: &str, context: &str) -> String {
    let draft_trim = draft.trim_start();
    let ctx = context.trim();
    if ctx.is_empty() || draft_trim.is_empty() {
        return draft_trim.to_owned();
    }
    let ctx_body = ctx.rsplit("【本章目前已寫草稿】：").next().unwrap_or(ctx).trim();
    let body_compact = compact_chars(ctx_body);
    if body_compact.len() < 6 {
        return draft_trim.to_owned();
    }
    let draft_compact = compact_chars(draft_trim);
    let last_para = ctx_body
        .rsplit("\n\n")
        .map(str::trim)
        .find(|para| !para.is_empty())
        .unwrap_or(ctx_body);
    let last_compact = compact_chars(last_para);
    let tail_len = 10.min(last_compact.len());
    if tail_len < 2 {
        return draft_trim.to_owned();
    }
    let tail = &last_compact[last_compact.len() - tail_len..];
    let search_limit = draft_compact.len().min(body_compact.len() + 100);
    let Some(pos) = find_char_window(&draft_compact[..search_limit], tail) else {
        return draft_trim.to_owned();
    };
    let consumed = pos + tail_len;
    if consumed < body_compact.len() / 2 {
        return draft_trim.to_owned();
    }
    let mut seen = 0usize;
    for (byte_idx, ch) in draft_trim.char_indices() {
        if is_content_char(ch) {
            seen += 1;
        }
        if seen == consumed {
            return draft_trim[byte_idx + ch.len_utf8()..]
                .trim_start_matches(|c: char| {
                    c.is_whitespace()
                        || matches!(
                            c,
                            '。' | '，' | '、' | '；' | '：' | '！' | '？' | '」' | '』' | ')' | '）'
                                | '.' | ','
                        )
                })
                .to_owned();
        }
    }
    draft_trim.to_owned()
}

/// 抓出文字中「…」與『…』內的短句，用來辨識員工口頭禪。
fn quoted_catchphrases(text: &str) -> Vec<String> {
    let mut phrases: Vec<String> = Vec::new();
    for (open, close) in [('「', '」'), ('『', '』')] {
        let mut rest = text;
        while let Some(start) = rest.find(open) {
            let after = &rest[start + open.len_utf8()..];
            let Some(end) = after.find(close) else {
                break;
            };
            let inner = after[..end].trim();
            let count = inner.chars().count();
            if (2..=40).contains(&count) && !phrases.iter().any(|item| item == inner) {
                phrases.push(inner.to_owned());
            }
            rest = &after[end + close.len_utf8()..];
        }
    }
    phrases
}

/// 只取「實際負責這次任務的成員」文風／說話風格／習慣／人格／雷點裡的引號短句，
/// 作為正文外洩攔截名單；不跨員工收集，避免誤刪故事裡正常的巧合台詞。
fn persona_leak_phrases(member: Option<&TeamMember>) -> Vec<String> {
    let Some(member) = member else {
        return Vec::new();
    };
    let mut phrases: Vec<String> = Vec::new();
    for field in [
        &member.style,
        &member.voice,
        &member.quirks,
        &member.personality,
        &member.taboo,
    ] {
        for phrase in quoted_catchphrases(field) {
            if !phrases.contains(&phrase) {
                phrases.push(phrase);
            }
        }
    }
    phrases
}

/// 以句號、問號、驚嘆號、省略號與換行為界切句，並把句尾引號／括號留在同一句。
fn split_sentences_keep(line: &str) -> Vec<&str> {
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let mut sentences = Vec::new();
    let mut start = 0usize;
    let mut index = 0usize;
    while index < chars.len() {
        if matches!(chars[index].1, '。' | '！' | '？' | '!' | '?' | '…' | '.') {
            let mut next = index + 1;
            while next < chars.len()
                && matches!(chars[next].1, '。' | '！' | '？' | '!' | '?' | '…' | '.')
            {
                next += 1;
            }
            while next < chars.len()
                && matches!(
                    chars[next].1,
                    '」' | '』' | '”' | '’' | '）' | ')' | '】' | '》' | ']'
                )
            {
                next += 1;
            }
            let end_byte = if next < chars.len() {
                chars[next].0
            } else {
                line.len()
            };
            sentences.push(&line[start..end_byte]);
            start = end_byte;
            index = next;
        } else {
            index += 1;
        }
    }
    if start < line.len() {
        sentences.push(&line[start..]);
    }
    sentences
}

fn sentence_has_persona_leak(sentence: &str, phrases: &[String]) -> bool {
    phrases.iter().any(|phrase| sentence.contains(phrase.as_str()))
        || PERSONA_META_LEAKS
            .iter()
            .any(|marker| sentence.contains(marker))
}

/// 攔截員工角色扮演台詞與提示佔位字外洩：只刪掉含指定口頭禪或佔位字的句子；
/// 若整段都是外洩就整段刪除。
fn strip_persona_leak(text: &str, phrases: &[String]) -> String {
    if text.trim().is_empty() {
        return String::new();
    }
    if phrases.is_empty() && !PERSONA_META_LEAKS.iter().any(|marker| text.contains(marker)) {
        return text.trim().to_owned();
    }
    let normalized = text.replace("\r\n", "\n");
    let mut kept_lines: Vec<String> = Vec::new();
    for line in normalized.split('\n') {
        if line.trim().is_empty() {
            kept_lines.push(String::new());
            continue;
        }
        if !sentence_has_persona_leak(line, phrases) {
            kept_lines.push(line.trim_end().to_owned());
            continue;
        }
        let kept: String = split_sentences_keep(line)
            .into_iter()
            .filter(|sentence| !sentence_has_persona_leak(sentence, phrases))
            .collect();
        if !kept.trim().is_empty() {
            kept_lines.push(kept.trim_end().to_owned());
        }
    }
    let mut out: Vec<&str> = Vec::new();
    let mut previous_blank = true;
    for line in &kept_lines {
        let blank = line.trim().is_empty();
        if blank && previous_blank {
            continue;
        }
        out.push(line.as_str());
        previous_blank = blank;
    }
    while out.last().is_some_and(|line| line.trim().is_empty()) {
        out.pop();
    }
    out.join("\n")
}

fn clean_llama_output_inner(raw: &str, expected_prompt_lines: Option<usize>) -> String {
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
    if text.trim_start().starts_with("Thinking Process:") {
        text.clear();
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
                let echo_start = start;
                let mut cursor = start;
                // Long prompts are echoed with a `... (truncated)` marker and the answer may follow
                // on the very next line without a blank separator; short prompts echo line-for-line.
                let probe_limit = match expected_prompt_lines {
                    Some(count) => (echo_start + count).min(end),
                    None => end,
                };
                let truncated_at = (echo_start..probe_limit)
                    .find(|&idx| lines[idx].trim_end().ends_with("(truncated)"));
                if let Some(idx) = truncated_at {
                    cursor = idx + 1;
                } else if let Some(count) = expected_prompt_lines {
                    cursor = (echo_start + count).min(end);
                } else {
                    while cursor < end && !lines[cursor].trim().is_empty() {
                        cursor += 1;
                    }
                }
                start = cursor;
                while start < end && lines[start].trim().is_empty() {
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

#[derive(Clone, Debug)]
struct ActiveBook {
    id: String,
    root: PathBuf,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct BookMeta {
    id: String,
    title: String,
    #[serde(default)]
    created_at: Option<u64>,
    #[serde(default)]
    legacy: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct BooksRegistry {
    #[serde(default)]
    active: String,
    #[serde(default)]
    books: Vec<BookMeta>,
}

const DEFAULT_BOOK_ID: &str = "default";
const DEFAULT_BOOK_TITLE: &str = "既有作品";

#[derive(Clone)]
struct AppState {
    /// 工作室根目錄：共用設定、虛擬編制、Skills、模型與工具都放這裡。
    root: PathBuf,
    /// 目前選取的作品；作品資料（章節、聖經、大綱、檢討、追蹤）放在 active_book.root。
    active_book: Arc<std::sync::RwLock<ActiveBook>>,
    books_lock: Arc<tokio::sync::Mutex<()>>,
    settings: Arc<Mutex<Settings>>,
    cli_flags: Arc<Mutex<std::collections::HashMap<String, LlamaFlags>>>,
    /// 8GB VRAM 一次只能跑一個 llama-cli；用非同步鎖把推論排隊，避免同時啟動造成 OOM。
    inference: Arc<tokio::sync::Mutex<()>>,
    /// 職員聊天室的讀寫與回覆序列化，避免連續送出覆寫同一份對話。
    chat_lock: Arc<tokio::sync::Mutex<()>>,
    /// AI 記憶庫（memory.json）的寫入序列化。
    memory_lock: Arc<tokio::sync::Mutex<()>>,
    /// Obsidian Vault 的 RAG 索引快取；Vault 路徑變更或逾時時重建。
    rag_index: Arc<tokio::sync::Mutex<Option<rag::RagIndex>>>,
    engine_stats: Arc<Mutex<Option<EngineStats>>>,
}

impl AppState {
    fn book_root(&self) -> PathBuf {
        self.active_book
            .read()
            .map(|book| book.root.clone())
            .unwrap_or_else(|_| self.root.clone())
    }

    fn active_book_id(&self) -> String {
        self.active_book
            .read()
            .map(|book| book.id.clone())
            .unwrap_or_else(|_| DEFAULT_BOOK_ID.to_owned())
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Settings {
    model_path: Option<String>,
    vault_path: Option<String>,
    llama_cli_path: Option<String>,
    gpu_layers: Option<i32>,
    ctx_size: Option<u32>,
    temperature: Option<f64>,
    repeat_penalty: Option<f64>,
    top_p: Option<f64>,
    /// 續寫時一併參考的前文章節數（1 = 僅前一章），用於防止跨章節設定崩盤。
    context_previous_chapters: Option<u32>,
    /// AI 生成引擎：CPU 執行緒數（0 = 自動）。
    threads: Option<u32>,
    threads_batch: Option<u32>,
    batch_size: Option<u32>,
    ubatch_size: Option<u32>,
    /// flash attention：auto / on / off。
    flash_attn: Option<String>,
    /// KV cache 型別：f16 / q8_0 / q4_0。
    cache_type_k: Option<String>,
    cache_type_v: Option<String>,
    /// 外部 OpenAI 相容 API：啟用後生成、檢討與修訂改走外部端點；停用時使用本機 llama-cli。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    api_enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    api_base_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    api_model: Option<String>,
    /// 只儲存在本機 settings.json；任何 API 回應都不得包含此欄位。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    api_key: Option<String>,
    /// RAG（Obsidian Vault 檢索）是否自動注入生成／檢討／聊天提示詞。
    #[serde(default)]
    rag_enabled: Option<bool>,
    /// AI 記憶庫是否自動注入提示詞。
    #[serde(default)]
    memory_enabled: Option<bool>,
    /// 每次檢索最多帶入幾筆記憶與 Vault 片段（1–8）。
    #[serde(default)]
    rag_top_k: Option<u32>,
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
    pov: String,
    scene_time: String,
    location: String,
    notes: String,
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
    pov: Option<String>,
    scene_time: Option<String>,
    location: Option<String>,
    notes: Option<String>,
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
    temperature: Option<f64>,
    ctx_size: Option<u32>,
    repeat_penalty: Option<f64>,
    top_p: Option<f64>,
    role: Option<String>,
    task: Option<String>,
    chapter_id: Option<String>,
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

// ---------------------------------------------------------------------------
// 三級大綱：卷綱 → 章綱 → 場景細綱（Beat Sheet）＋ 劇情走向選項
// ---------------------------------------------------------------------------

#[derive(Clone, Serialize, Deserialize, Default)]
struct Volume {
    id: String,
    title: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    goal: String,
    #[serde(default)]
    mid: String,
    #[serde(default)]
    climax: String,
    #[serde(default)]
    hook: String,
    #[serde(default)]
    order: u32,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct Beat {
    id: String,
    text: String,
    #[serde(default)]
    done: bool,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct PlotOption {
    id: String,
    title: String,
    direction: String,
    conflict: String,
    hook: String,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct ChapterOutline {
    #[serde(default)]
    volume_id: String,
    #[serde(default)]
    goal: String,
    #[serde(default)]
    obstacle: String,
    #[serde(default)]
    turn: String,
    #[serde(default)]
    cost: String,
    #[serde(default)]
    hook: String,
    #[serde(default)]
    beats: Vec<Beat>,
    #[serde(default)]
    chosen_option: Option<PlotOption>,
    #[serde(default)]
    hook_review: String,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct PlotOptions {
    #[serde(default)]
    created: u64,
    #[serde(default)]
    options: Vec<PlotOption>,
    #[serde(default)]
    raw: String,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct OutlineData {
    #[serde(default)]
    volumes: Vec<Volume>,
    #[serde(default)]
    chapters: BTreeMap<String, ChapterOutline>,
    #[serde(default)]
    options: BTreeMap<String, PlotOptions>,
}

#[derive(Deserialize)]
struct VolumeRequest {
    id: Option<String>,
    title: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    goal: String,
    #[serde(default)]
    mid: String,
    #[serde(default)]
    climax: String,
    #[serde(default)]
    hook: String,
}

#[derive(Deserialize)]
struct BeatInput {
    id: Option<String>,
    #[serde(default)]
    text: String,
    #[serde(default)]
    done: bool,
}

#[derive(Deserialize)]
struct ChapterOutlineRequest {
    #[serde(default)]
    volume_id: String,
    #[serde(default)]
    goal: String,
    #[serde(default)]
    obstacle: String,
    #[serde(default)]
    turn: String,
    #[serde(default)]
    cost: String,
    #[serde(default)]
    hook: String,
    #[serde(default)]
    beats: Vec<BeatInput>,
    #[serde(default)]
    chosen_option: Option<PlotOption>,
    #[serde(default)]
    hook_review: Option<String>,
}

#[derive(Deserialize)]
struct PlotOptionsRequest {
    chapter_id: String,
    #[serde(default)]
    brief: String,
    #[serde(default)]
    context: String,
    language: Option<String>,
}

#[derive(Deserialize)]
struct PlotChooseRequest {
    chapter_id: String,
    option_id: String,
}

// ---------------------------------------------------------------------------
// 退修單（結構化審稿）＋ 局部重寫
// ---------------------------------------------------------------------------

#[derive(Clone, Serialize, Deserialize, Default)]
struct Ticket {
    #[serde(default)]
    id: u32,
    // 對外統一輸出 kind（前端與 API 都讀 kind）；舊資料若存成 type 仍可讀入。
    #[serde(default, alias = "type")]
    kind: String,
    #[serde(default)]
    severity: String,
    #[serde(default)]
    location: String,
    #[serde(default)]
    quote: String,
    // 舊紀錄沒有此欄位時視為已驗證，避免對歷史退修單全部示警。
    #[serde(default = "default_true")]
    quote_verified: bool,
    #[serde(default)]
    issue: String,
    #[serde(default)]
    instruction: String,
    #[serde(default)]
    reviewer_id: String,
    #[serde(default)]
    reviewer_name: String,
    #[serde(default)]
    reviewer_lens: String,
}

/// 評審團其中一組的獨立審稿結果（每位員工用自己的視角與人格發言）。
#[derive(Clone, Serialize, Deserialize, Default)]
struct PanelReport {
    #[serde(default)]
    reviewer_id: String,
    #[serde(default)]
    reviewer_name: String,
    #[serde(default)]
    reviewer_title: String,
    #[serde(default)]
    lens: String,
    #[serde(default)]
    verdict: String,
    #[serde(default)]
    score: i32,
    #[serde(default)]
    drop_risk: u32,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    highlight: String,
    #[serde(default)]
    ticket_count: u32,
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    error: String,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct ReviewRecord {
    #[serde(default)]
    id: String,
    #[serde(default)]
    chapter_id: String,
    #[serde(default)]
    chapter_title: String,
    #[serde(default)]
    created: u64,
    #[serde(default)]
    round: u32,
    #[serde(default)]
    verdict: String,
    #[serde(default)]
    score: i32,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    tickets: Vec<Ticket>,
    #[serde(default)]
    resolved_ids: Vec<u32>,
    #[serde(default)]
    raw: String,
    // 空字串代表舊版單一責編紀錄；"panel" 代表 4–5 組人格陪審團。
    #[serde(default)]
    mode: String,
    #[serde(default)]
    golden_three: bool,
    #[serde(default)]
    gate_note: String,
    #[serde(default)]
    panel: Vec<PanelReport>,
    /// 本輪審稿實際帶入的前文章節標題（供 UI 與紀錄核對跨章節連貫性）。
    #[serde(default)]
    context_chapters: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct ReviewsData {
    #[serde(default)]
    latest: BTreeMap<String, ReviewRecord>,
    #[serde(default)]
    history: Vec<ReviewRecord>,
}

#[derive(Deserialize)]
struct ReviewTicketsRequest {
    chapter_id: String,
    content: Option<String>,
    #[serde(default)]
    round: u32,
    language: Option<String>,
}

#[derive(Deserialize)]
struct ReviewPanelRequest {
    chapter_id: String,
    content: Option<String>,
    #[serde(default)]
    round: u32,
    language: Option<String>,
    #[serde(default)]
    reviewer_ids: Vec<String>,
}

#[derive(Deserialize)]
struct ReviewReviseRequest {
    chapter_id: String,
    content: String,
    ticket_ids: Option<Vec<u32>>,
    language: Option<String>,
}

// ---------------------------------------------------------------------------
// 設定師：故事聖經更新提案
// ---------------------------------------------------------------------------

#[derive(Clone, Serialize, Deserialize, Default)]
struct LoreEntry {
    #[serde(default)]
    category: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    fact: String,
    #[serde(default)]
    evidence: String,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct LoreSuggestion {
    #[serde(default)]
    id: String,
    #[serde(default)]
    chapter_id: String,
    #[serde(default)]
    chapter_title: String,
    #[serde(default)]
    created: u64,
    #[serde(default)]
    status: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    entries: Vec<LoreEntry>,
    #[serde(default)]
    raw: String,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct LoreData {
    #[serde(default)]
    suggestions: Vec<LoreSuggestion>,
}

#[derive(Deserialize)]
struct LoreExtractRequest {
    chapter_id: String,
    content: Option<String>,
    language: Option<String>,
}

#[derive(Deserialize)]
struct LoreApplyRequest {
    id: String,
    indexes: Option<Vec<usize>>,
}

// ---------------------------------------------------------------------------
// 職員角色扮演聊天室
// ---------------------------------------------------------------------------

#[derive(Clone, Serialize, Deserialize, Default)]
struct ChatMessage {
    #[serde(default)]
    id: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    member_id: String,
    #[serde(default)]
    member_name: String,
    #[serde(default)]
    member_title: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    at: u64,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct ChatRoom {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    participants: Vec<String>,
    #[serde(default)]
    messages: Vec<ChatMessage>,
    #[serde(default)]
    created: u64,
    #[serde(default)]
    updated: u64,
    #[serde(default)]
    auto_title: bool,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct ChatData {
    #[serde(default)]
    rooms: Vec<ChatRoom>,
}

#[derive(Deserialize)]
struct ChatRoomCreateRequest {
    #[serde(default)]
    title: String,
    #[serde(default)]
    participants: Vec<String>,
}

#[derive(Deserialize)]
struct ChatRoomUpdateRequest {
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    participants: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct ChatSendRequest {
    #[serde(default)]
    content: String,
    #[serde(default)]
    language: Option<String>,
}

// ---------------------------------------------------------------------------
// 營運儀表板：伏筆、角色狀態、每日產出
// ---------------------------------------------------------------------------

#[derive(Clone, Serialize, Deserialize, Default)]
struct Foreshadow {
    #[serde(default)]
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    planted_chapter: String,
    #[serde(default)]
    planted_chapter_id: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    payoff_chapter: String,
    #[serde(default)]
    created: u64,
    #[serde(default)]
    updated: u64,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct TrackerCharacter {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    archetype: String,
    #[serde(default)]
    age: String,
    #[serde(default)]
    appearance: String,
    #[serde(default)]
    personality: String,
    #[serde(default)]
    goal: String,
    #[serde(default)]
    weakness: String,
    #[serde(default)]
    relationship: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    affection: i32,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    updated: u64,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct DailyStat {
    #[serde(default)]
    words: i64,
    #[serde(default)]
    saved: u32,
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct Tracker {
    #[serde(default)]
    daily_goal: u32,
    #[serde(default)]
    book_goal: u32,
    #[serde(default)]
    deadline: String,
    #[serde(default)]
    foreshadowing: Vec<Foreshadow>,
    #[serde(default)]
    characters: Vec<TrackerCharacter>,
    #[serde(default)]
    daily: BTreeMap<String, DailyStat>,
}

#[derive(Deserialize)]
struct ForeshadowRequest {
    id: Option<String>,
    title: String,
    #[serde(default)]
    planted_chapter: String,
    #[serde(default)]
    planted_chapter_id: String,
    #[serde(default)]
    note: String,
    status: Option<String>,
    #[serde(default)]
    payoff_chapter: String,
}

#[derive(Deserialize)]
struct CharacterRequest {
    id: Option<String>,
    name: String,
    #[serde(default)]
    role: String,
    #[serde(default)]
    archetype: Option<String>,
    #[serde(default)]
    age: Option<String>,
    #[serde(default)]
    appearance: Option<String>,
    #[serde(default)]
    personality: Option<String>,
    #[serde(default)]
    goal: Option<String>,
    #[serde(default)]
    weakness: Option<String>,
    #[serde(default)]
    relationship: Option<String>,
    #[serde(default)]
    status: String,
    #[serde(default)]
    affection: i32,
    #[serde(default)]
    note: Option<String>,
    #[serde(default)]
    notes: Option<String>,
}

#[derive(Deserialize)]
struct CharactersImportRequest {
    #[serde(default)]
    characters: Vec<Value>,
}

#[derive(Deserialize)]
struct GoalsRequest {
    daily_goal: u32,
    book_goal: u32,
    #[serde(default)]
    deadline: String,
}

fn validate_deadline(raw: &str) -> Result<String, ApiError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    let bytes = trimmed.as_bytes();
    let digits_ok = bytes.len() == 10
        && bytes[4] == b'-'
        && bytes[7] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(index, byte)| matches!(index, 4 | 7) || byte.is_ascii_digit());
    if !digits_ok {
        return Err(ApiError::bad_request("截止日格式需為 YYYY-MM-DD。"));
    }
    let year: u32 = trimmed[0..4].parse().unwrap_or(0);
    let month: u32 = trimmed[5..7].parse().unwrap_or(0);
    let day: u32 = trimmed[8..10].parse().unwrap_or(0);
    if !(1970..=2200).contains(&year) || !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Err(ApiError::bad_request("截止日不是有效日期。"));
    }
    Ok(trimmed.to_owned())
}

#[derive(Deserialize)]
struct UpdateTeamRequest {
    name: Option<String>,
    title: Option<String>,
    department: Option<String>,
    group: Option<String>,
    focus: Option<String>,
    style: Option<String>,
    personality: Option<String>,
    voice: Option<String>,
    quirks: Option<String>,
    taboo: Option<String>,
    system_prompt: Option<String>,
    checklist: Option<Vec<String>>,
    permissions: Option<Vec<String>>,
    temperature: Option<f64>,
}

#[derive(Deserialize)]
struct CreateTeamRequest {
    name: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    department: String,
    #[serde(default)]
    group: String,
    #[serde(default)]
    focus: String,
    #[serde(default)]
    style: String,
    #[serde(default)]
    personality: String,
    #[serde(default)]
    voice: String,
    #[serde(default)]
    quirks: String,
    #[serde(default)]
    taboo: String,
    #[serde(default)]
    system_prompt: String,
    #[serde(default)]
    checklist: Vec<String>,
    #[serde(default)]
    permissions: Vec<String>,
    #[serde(default)]
    temperature: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LaunchMode {
    Web,
    Demo,
}

const DEMO_DATA_DIR: &str = ".demo-studio";

const DEMO_FILES: &[(&str, &str)] = &[
    (
        "books.json",
        include_str!("../samples/demo-studio/books.json"),
    ),
    (
        "bible.md",
        include_str!("../samples/demo-studio/bible.md"),
    ),
    (
        "chapter_meta.json",
        include_str!("../samples/demo-studio/chapter_meta.json"),
    ),
    (
        "outlines.json",
        include_str!("../samples/demo-studio/outlines.json"),
    ),
    (
        "tracker.json",
        include_str!("../samples/demo-studio/tracker.json"),
    ),
    (
        "reviews.json",
        include_str!("../samples/demo-studio/reviews.json"),
    ),
    (
        "chapters/chapter-demo-01.md",
        include_str!("../samples/demo-studio/chapters/chapter-demo-01.md"),
    ),
    (
        "chapters/chapter-demo-02.md",
        include_str!("../samples/demo-studio/chapters/chapter-demo-02.md"),
    ),
    (
        "chapters/chapter-demo-03.md",
        include_str!("../samples/demo-studio/chapters/chapter-demo-03.md"),
    ),
];

fn cli_help() -> &'static str {
    "紙鳶 Studio — 本機寫作工作室\n\n用法：\n  studio                啟動一般工作台\n  studio web [位址]      啟動一般工作台（預設 127.0.0.1:3000）\n  studio demo [位址]     載入原創示範作品並啟動（資料放 .demo-studio/，不動 studio-data/）\n\n選項：\n  -h, --help      顯示這份說明\n  -V, --version   顯示版本\n\n環境變數：\n  STUDIO_DATA_DIR    指定工作室資料目錄（demo 模式預設 .demo-studio）\n  STUDIO_NO_BROWSER  設為 1 時不自動開啟瀏覽器\n"
}

fn parse_cli(raw_args: &[String]) -> Result<(LaunchMode, String), String> {
    let mut mode = LaunchMode::Web;
    let mut address: Option<String> = None;
    for arg in raw_args {
        match arg.as_str() {
            "web" => mode = LaunchMode::Web,
            "demo" => mode = LaunchMode::Demo,
            other if other.starts_with('-') => return Err(format!("未知選項：{other}")),
            other => {
                if address.is_some() {
                    return Err(format!("多餘的參數：{other}"));
                }
                address = Some(other.to_owned());
            }
        }
    }
    let address = address
        .unwrap_or_else(|| "127.0.0.1:3000".to_owned())
        .trim_start_matches("http://")
        .trim_start_matches("https://")
        .trim_end_matches('/')
        .to_owned();
    if address.is_empty() {
        return Err("監聽位址不可空白。".to_owned());
    }
    Ok((mode, address))
}

async fn seed_demo(root: &FsPath) -> std::io::Result<bool> {
    let mut wrote = false;
    for (relative, content) in DEMO_FILES {
        let path = root.join(relative);
        if fs::metadata(&path).await.is_ok() {
            continue;
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).await?;
        }
        fs::write(&path, content).await?;
        wrote = true;
    }
    Ok(wrote)
}

#[tokio::main]
async fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    if raw_args
        .iter()
        .any(|arg| arg == "--help" || arg == "-h" || arg == "help")
    {
        print!("{}", cli_help());
        return;
    }
    if raw_args
        .iter()
        .any(|arg| arg == "--version" || arg == "-V")
    {
        println!("studio {}", env!("CARGO_PKG_VERSION"));
        return;
    }
    let (mode, address) = match parse_cli(&raw_args) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("{error}\n");
            eprint!("{}", cli_help());
            std::process::exit(2);
        }
    };
    let root = match mode {
        LaunchMode::Demo => std::env::var_os("STUDIO_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(DEMO_DATA_DIR)),
        LaunchMode::Web => std::env::var_os("STUDIO_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("studio-data")),
    };
    if mode == LaunchMode::Demo {
        if let Err(error) = seed_demo(&root).await {
            eprintln!("無法建立示範工作台：{error}");
            std::process::exit(1);
        }
        println!("紙鳶 Studio 示範工作台（資料：{}）", root.display());
    }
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
    let registry = read_books_registry(&root).await;
    let mut active_id = registry.active.clone();
    let mut active_root = book_root_for(&root, &active_id);
    if active_id != DEFAULT_BOOK_ID
        && !book_dir_exists(&active_root.join("chapters")).await
    {
        // 作品資料夾被手動移走時退回既有作品，避免服務起不來或寫到不存在的路徑。
        active_id = DEFAULT_BOOK_ID.to_owned();
        active_root = book_root_for(&root, DEFAULT_BOOK_ID);
    }
    if active_root != root {
        if let Err(error) = fs::create_dir_all(active_root.join("chapters")).await {
            eprintln!("無法建立作品資料夾：{error}");
            std::process::exit(1);
        }
    }
    let state = AppState {
        root,
        active_book: Arc::new(std::sync::RwLock::new(ActiveBook {
            id: active_id,
            root: active_root,
        })),
        books_lock: Arc::new(tokio::sync::Mutex::new(())),
        settings: Arc::new(Mutex::new(settings)),
        cli_flags: Arc::new(Mutex::new(std::collections::HashMap::new())),
        inference: Arc::new(tokio::sync::Mutex::new(())),
        chat_lock: Arc::new(tokio::sync::Mutex::new(())),
        memory_lock: Arc::new(tokio::sync::Mutex::new(())),
        rag_index: Arc::new(tokio::sync::Mutex::new(None)),
        engine_stats: Arc::new(Mutex::new(None)),
    };
    let app = Router::new()
        .route("/", get(index))
        .route("/api/health", get(|| async { Json(json!({"ok": true})) }))
        .route("/api/books", get(list_books).post(create_book))
        .route("/api/books/select", post(select_book))
        .route("/api/books/import", post(import_book_backup))
        .route(
            "/api/export/compile",
            post(export::compile_export).layer(DefaultBodyLimit::max(32 * 1024 * 1024)),
        )
        .route("/api/books/{id}/backup", get(backup_book))
        .route("/api/books/{id}", put(rename_book).delete(delete_book))
        .route("/api/workspace", get(workspace))
        .route("/api/audit", get(workspace_audit))
        .route("/api/search", get(search_workspace))
        .route("/api/search/replace", post(replace_in_workspace))
        .route("/api/chapter", post(create_chapter))
        .route(
            "/api/chapter/{id}",
            put(save_chapter).delete(delete_chapter),
        )
        .route("/api/chapter/{id}/status", post(set_chapter_status))
        .route("/api/chapter/order", post(set_chapter_order))
        .route(
            "/api/chapter/{id}/snapshots",
            get(list_chapter_snapshots).post(create_chapter_snapshot),
        )
        .route(
            "/api/chapter/{id}/snapshots/{snap_id}",
            get(get_chapter_snapshot).delete(delete_chapter_snapshot),
        )
        .route(
            "/api/chapter/{id}/snapshots/{snap_id}/restore",
            post(restore_chapter_snapshot),
        )
        .route("/api/team", post(studio::create_team_member))
        .route(
            "/api/team/{id}",
            put(studio::update_team_member).delete(studio::delete_team_member),
        )
        .route("/api/outline/volume", post(studio::save_volume))
        .route("/api/outline/volume/{id}", delete(studio::delete_volume))
        .route("/api/outline/chapter/{id}", put(studio::save_chapter_outline))
        .route("/api/plot/options", post(studio::generate_plot_options))
        .route("/api/plot/choose", post(studio::choose_plot_option))
        .route("/api/review/tickets", post(studio::review_tickets))
        .route("/api/review/panel", post(studio::review_panel))
        .route("/api/review/revise", post(studio::review_revise))
        .route("/api/lore/extract", post(studio::extract_lore))
        .route("/api/lore/apply", post(studio::apply_lore))
        .route("/api/lore/{id}/dismiss", post(studio::dismiss_lore))
        .route("/api/tracker/goals", put(studio::save_tracker_goals))
        .route("/api/tracker/foreshadow", post(studio::save_foreshadow))
        .route("/api/tracker/foreshadow/{id}", delete(studio::delete_foreshadow))
        .route("/api/tracker/character", post(studio::save_tracker_character))
        .route(
            "/api/tracker/character/{id}",
            delete(studio::delete_tracker_character),
        )
        .route(
            "/api/tracker/characters/import",
            post(studio::import_tracker_characters),
        )
        .route("/api/chat/rooms", post(studio::create_chat_room))
        .route(
            "/api/chat/rooms/{id}",
            put(studio::update_chat_room).delete(studio::delete_chat_room),
        )
        .route(
            "/api/chat/rooms/{id}/messages",
            post(studio::send_chat_message),
        )
        .route(
            "/api/model/upload",
            post(upload_model).layer(DefaultBodyLimit::disable()),
        )
        .route("/api/models", get(list_models))
        .route("/api/model/select", post(select_model))
        .route("/api/settings/runtime", post(update_runtime_settings))
        .route("/api/settings/api", post(update_api_settings))
        .route("/api/settings/api/test", post(test_api_settings))
        .route("/api/settings/api/models", post(fetch_api_models))
        .route("/api/engine", get(engine::engine_report))
        .route("/api/engine/benchmark", post(engine::benchmark_engine))
        .route("/api/generate", post(generate))
        .route("/api/bible", get(get_bible).put(save_bible))
        .route("/api/vault", post(set_vault))
        .route("/api/vault/notes", get(vault_notes))
        .route("/api/vault/import", post(import_vault_note))
        .route("/api/vault/export", post(export_chapter))
        .route("/api/rag/status", get(rag::status))
        .route("/api/rag/reindex", post(rag::reindex))
        .route("/api/rag/search", post(rag::search))
        .route("/api/rag/settings", post(rag::update_settings))
        .route("/api/memory", get(rag::list_memories).post(rag::save_memory))
        .route("/api/memory/{id}", delete(rag::delete_memory))
        .route("/api/skills", get(skills).post(create_skill))
        .route("/api/skills/install", post(install_skills))
        .with_state(state);
    let browser_url = format!("http://{address}");
    let listener = match tokio::net::TcpListener::bind(&address).await {
        Ok(listener) => listener,
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
            if existing_studio_running(&address).await {
                println!("紙鳶 Studio 已在執行中，直接開啟既有視窗：{browser_url}");
                open_studio_browser(&browser_url);
                return;
            }
            eprintln!("無法監聽 {address}：{error}");
            std::process::exit(1);
        }
        Err(error) => {
            eprintln!("無法監聽 {address}：{error}");
            std::process::exit(1);
        }
    };
    println!("Rust Writing Studio 網頁版：{browser_url}");
    open_studio_browser(&browser_url);
    if let Err(error) = axum::serve(listener, app).await {
        eprintln!("網站伺服器停止：{error}");
    }
}

async fn existing_studio_running(address: &str) -> bool {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let Ok(mut stream) = tokio::net::TcpStream::connect(address).await else {
        return false;
    };
    let request = format!("GET /api/models HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).await.is_err() {
        return false;
    }
    let mut buffer = vec![0u8; 2048];
    let Ok(read) = stream.read(&mut buffer).await else {
        return false;
    };
    let response = String::from_utf8_lossy(&buffer[..read]);
    response.starts_with("HTTP/1.1 200") || response.starts_with("HTTP/1.0 200")
}

fn open_studio_browser(browser_url: &str) {
    // STUDIO_NO_BROWSER=1：測試或背景啟動時不自動開瀏覽器。
    if std::env::var_os("STUDIO_NO_BROWSER").is_some() {
        return;
    }
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", browser_url])
        .spawn();
    #[cfg(not(target_os = "windows"))]
    let _ = std::process::Command::new("xdg-open")
        .arg(browser_url)
        .spawn();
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

/// 回傳給瀏覽器的設定副本：移除原始 API Key，只提供遮罩提示與就緒狀態。
fn public_settings(settings: &Settings) -> Value {
    let key = settings
        .api_key
        .as_deref()
        .map(provider::clean_api_key)
        .unwrap_or_default();
    let api_key_set = !key.is_empty();
    let api_enabled = provider::is_enabled(settings);
    let api_ready_error = if api_enabled {
        provider::readiness(settings).err().unwrap_or_default()
    } else {
        String::new()
    };
    let base_url = settings.api_base_url.clone().unwrap_or_default();
    let api_host = provider::host_label(&base_url);
    let mut value = serde_json::to_value(settings).unwrap_or_else(|_| json!({}));
    if let Some(map) = value.as_object_mut() {
        map.remove("api_key");
        map.insert("api_enabled".to_owned(), json!(api_enabled));
        map.insert("api_base_url".to_owned(), json!(base_url));
        map.insert(
            "api_model".to_owned(),
            json!(settings.api_model.clone().unwrap_or_default()),
        );
        map.insert("api_key_set".to_owned(), json!(api_key_set));
        map.insert(
            "api_key_hint".to_owned(),
            json!(if api_key_set {
                provider::mask_api_key(&key)
            } else {
                String::new()
            }),
        );
        map.insert(
            "api_ready".to_owned(),
            json!(api_enabled && api_ready_error.is_empty()),
        );
        map.insert("api_ready_error".to_owned(), json!(api_ready_error));
        map.insert("api_host".to_owned(), json!(api_host));
        map.insert(
            "rag_enabled".to_owned(),
            json!(settings.rag_enabled.unwrap_or(true)),
        );
        map.insert(
            "memory_enabled".to_owned(),
            json!(settings.memory_enabled.unwrap_or(true)),
        );
        map.insert("rag_top_k".to_owned(), json!(rag::rag_top_k(settings)));
    }
    value
}

fn default_book_meta() -> BookMeta {
    BookMeta {
        id: DEFAULT_BOOK_ID.to_owned(),
        title: DEFAULT_BOOK_TITLE.to_owned(),
        created_at: None,
        legacy: true,
    }
}

fn valid_book_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && !id.starts_with('.')
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

fn normalize_registry(mut registry: BooksRegistry) -> BooksRegistry {
    let mut seen = std::collections::HashSet::new();
    registry.books.retain(|book| {
        let id = book.id.trim();
        valid_book_id(id) && seen.insert(id.to_owned())
    });
    for book in &mut registry.books {
        book.id = book.id.trim().to_owned();
        let title = book.title.trim();
        book.title = if title.is_empty() {
            "未命名作品".to_owned()
        } else {
            truncate_chars(title, 80)
        };
        book.legacy = book.id == DEFAULT_BOOK_ID;
    }
    if !seen.contains(DEFAULT_BOOK_ID) {
        registry.books.insert(0, default_book_meta());
    }
    if !registry
        .books
        .iter()
        .any(|book| book.id == registry.active.trim())
    {
        registry.active = DEFAULT_BOOK_ID.to_owned();
    } else {
        registry.active = registry.active.trim().to_owned();
    }
    registry
}

async fn read_books_registry(studio_root: &FsPath) -> BooksRegistry {
    match fs::read(studio_root.join("books.json")).await {
        Ok(bytes) => match serde_json::from_slice::<BooksRegistry>(&bytes) {
            Ok(registry) => normalize_registry(registry),
            Err(_) => normalize_registry(BooksRegistry::default()),
        },
        Err(_) => normalize_registry(BooksRegistry::default()),
    }
}

async fn persist_books_registry(
    studio_root: &FsPath,
    registry: &BooksRegistry,
) -> Result<(), ApiError> {
    write_json_file(&studio_root.join("books.json"), registry).await
}

fn book_root_for(studio_root: &FsPath, id: &str) -> PathBuf {
    if id == DEFAULT_BOOK_ID {
        studio_root.to_path_buf()
    } else {
        studio_root.join("books").join(id)
    }
}

async fn book_dir_exists(path: &FsPath) -> bool {
    fs::metadata(path)
        .await
        .map(|meta| meta.is_dir())
        .unwrap_or(false)
}

async fn create_book_storage(
    studio_root: &FsPath,
    id: &str,
    title: &str,
) -> Result<PathBuf, ApiError> {
    let root = book_root_for(studio_root, id);
    fs::create_dir_all(root.join("chapters"))
        .await
        .map_err(ApiError::internal)?;
    let template = format!(
        "# {title} 故事聖經\n\n## 一句話賣點\n- \n\n## 主角卡\n- 姓名 / 年齡：\n- 外在目標：\n- 內在缺口：\n\n## 世界觀\n- 世界規則（不可違背）：\n\n## 文風與禁忌\n- 視角：\n- 禁忌：不要 OOC、不要說教。\n"
    );
    fs::write(root.join("bible.md"), template)
        .await
        .map_err(ApiError::internal)?;
    Ok(root)
}

async fn list_books(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let registry = read_books_registry(&state.root).await;
    let active = state.active_book_id();
    let active_root = state.book_root();
    Ok(Json(json!({
        "books": registry.books,
        "active": active,
        "workspace": active_root.to_string_lossy(),
    })))
}

#[derive(Deserialize)]
struct CreateBookRequest {
    title: String,
}

async fn create_book(
    State(state): State<AppState>,
    Json(request): Json<CreateBookRequest>,
) -> Result<Json<Value>, ApiError> {
    let title = request.title.trim();
    if title.is_empty() || title.chars().count() > 80 {
        return Err(ApiError::bad_request(
            "作品名稱必填，且需在 80 字以內。",
        ));
    }
    let _guard = state.books_lock.lock().await;
    let mut registry = read_books_registry(&state.root).await;
    let mut id = format!("book-{}", now_millis());
    let mut suffix = 1u32;
    while registry.books.iter().any(|book| book.id == id)
        || book_dir_exists(&book_root_for(&state.root, &id)).await
    {
        id = format!("book-{}-{suffix}", now_millis());
        suffix += 1;
    }
    if !valid_book_id(&id) {
        return Err(ApiError::internal("無法產生合法的作品識別碼。"));
    }
    let path = create_book_storage(&state.root, &id, title).await?;
    let book = BookMeta {
        id: id.clone(),
        title: title.to_owned(),
        created_at: Some(now_seconds()),
        legacy: false,
    };
    registry.books.push(book.clone());
    registry.active = id.clone();
    if let Err(error) = persist_books_registry(&state.root, &registry).await {
        let _ = fs::remove_dir_all(&path).await;
        return Err(error);
    }
    if let Ok(mut active) = state.active_book.write() {
        active.id = id.clone();
        active.root = path.clone();
    }
    Ok(Json(json!({
        "ok": true,
        "book": book,
        "active": id,
        "books": registry.books,
        "workspace": path.to_string_lossy(),
    })))
}

#[derive(Deserialize)]
struct SelectBookRequest {
    id: String,
}

async fn select_book(
    State(state): State<AppState>,
    Json(request): Json<SelectBookRequest>,
) -> Result<Json<Value>, ApiError> {
    let id = request.id.trim();
    if !valid_book_id(id) {
        return Err(ApiError::bad_request("無效的作品識別碼。"));
    }
    let _guard = state.books_lock.lock().await;
    let mut registry = read_books_registry(&state.root).await;
    let Some(index) = registry.books.iter().position(|book| book.id == id) else {
        return Err(ApiError::bad_request("找不到這個作品，請重新整理作品清單。"));
    };
    let root = book_root_for(&state.root, id);
    if id != DEFAULT_BOOK_ID {
        if !book_dir_exists(&root).await {
            return Err(ApiError::bad_request(
                "找不到這個作品的資料夾，可能已被移動或刪除。",
            ));
        }
        fs::create_dir_all(root.join("chapters"))
            .await
            .map_err(ApiError::internal)?;
    }
    registry.active = id.to_owned();
    persist_books_registry(&state.root, &registry).await?;
    if let Ok(mut active) = state.active_book.write() {
        active.id = id.to_owned();
        active.root = root.clone();
    }
    let book = registry.books[index].clone();
    Ok(Json(json!({
        "ok": true,
        "book": book,
        "active": id,
        "books": registry.books,
        "workspace": root.to_string_lossy(),
    })))
}

#[derive(Deserialize)]
struct RenameBookRequest {
    title: String,
}

async fn rename_book(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<RenameBookRequest>,
) -> Result<Json<Value>, ApiError> {
    let id = id.trim();
    if !valid_book_id(id) {
        return Err(ApiError::bad_request("無效的作品識別碼。"));
    }
    let title = request.title.trim();
    if title.is_empty() || title.chars().count() > 80 {
        return Err(ApiError::bad_request(
            "作品名稱必填，且需在 80 字以內。",
        ));
    }
    let _guard = state.books_lock.lock().await;
    let mut registry = read_books_registry(&state.root).await;
    let Some(book) = registry.books.iter_mut().find(|book| book.id == id) else {
        return Err(ApiError::bad_request("找不到這個作品，請重新整理作品清單。"));
    };
    book.title = title.to_owned();
    let updated = book.clone();
    persist_books_registry(&state.root, &registry).await?;
    Ok(Json(json!({
        "ok": true,
        "book": updated,
        "active": state.active_book_id(),
        "books": registry.books,
    })))
}

async fn delete_book(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let id = id.trim();
    if !valid_book_id(id) {
        return Err(ApiError::bad_request("無效的作品識別碼。"));
    }
    if id == DEFAULT_BOOK_ID {
        return Err(ApiError::bad_request(
            "「既有作品」儲存原本的 studio-data 資料，不能刪除。",
        ));
    }
    let _guard = state.books_lock.lock().await;
    let mut registry = read_books_registry(&state.root).await;
    let Some(index) = registry
        .books
        .iter()
        .position(|book| book.id == id && !book.legacy)
    else {
        return Err(ApiError::bad_request("找不到這個作品，或它是不可刪除的既有作品。"));
    };
    let book_path = book_root_for(&state.root, id);
    let books_dir = state.root.join("books");
    if !book_path.starts_with(&books_dir) || book_path == books_dir {
        return Err(ApiError::internal("拒絕刪除不在作品資料夾內的路徑。"));
    }
    let was_active = registry.active == id || state.active_book_id() == id;
    // 先把資料夾移到暫存名稱，若註冊檔寫入失敗還能還原，避免註冊與檔案不同步。
    let trash_path = books_dir.join(format!(".trash-{id}-{}", now_millis()));
    let moved = if book_dir_exists(&book_path).await {
        fs::rename(&book_path, &trash_path)
            .await
            .map_err(|error| ApiError::internal(format!("無法移除作品資料夾：{error}")))?;
        true
    } else {
        false
    };
    let deleted = registry.books.remove(index);
    if was_active {
        registry.active = DEFAULT_BOOK_ID.to_owned();
    }
    if let Err(error) = persist_books_registry(&state.root, &registry).await {
        if moved {
            let _ = fs::rename(&trash_path, &book_path).await;
        }
        return Err(error);
    }
    if was_active {
        if let Ok(mut active) = state.active_book.write() {
            active.id = DEFAULT_BOOK_ID.to_owned();
            active.root = book_root_for(&state.root, DEFAULT_BOOK_ID);
        }
    }
    if moved {
        let _ = fs::remove_dir_all(&trash_path).await;
    }
    Ok(Json(json!({
        "ok": true,
        "deleted": deleted.id,
        "active": registry.active,
        "books": registry.books,
        "workspace": state.book_root().to_string_lossy(),
    })))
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
    // 統一成 LF，避免 Windows 的 CRLF 與前端 textarea / 追加內容混用行尾。
    fs::read_to_string(root.join("bible.md"))
        .await
        .unwrap_or_default()
        .replace("\r\n", "\n")
        .replace('\r', "\n")
}

// ---------------------------------------------------------------------------
// 共用資料存取小工具
// ---------------------------------------------------------------------------

/// 去掉章節開頭的 `# 標題` 行，只留正文。
fn strip_heading(content: &str) -> String {
    let trimmed = content.trim_start();
    if let Some(rest) = trimmed.strip_prefix('#') {
        match rest.find('\n') {
            Some(pos) => rest[pos + 1..].trim().to_owned(),
            None => String::new(),
        }
    } else {
        trimmed.to_owned()
    }
}

fn count_non_ws(text: &str) -> usize {
    text.chars().filter(|ch| !ch.is_whitespace()).count()
}

/// 移除正文開頭與結尾純粹的「等等…」等佔位說詞段落。
/// 防止模型把上一章尾段的佔位對白帶進下一章，造成「每章前後都重複等等」的汙染；
/// 只有整段為佔位說詞才移除，章中正常對白不動。
fn strip_placeholder_dialogue(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let is_placeholder = |p: &str| -> bool {
        let s = p.trim();
        if s.is_empty() || s.chars().count() > 60 {
            return false;
        }
        let core: String = s.chars().filter(|ch| {
            !matches!(
                ch,
                '「' | '」' | '『' | '』' | '《' | '》' | '“' | '”' | '‘' | '’'
                | '(' | ')' | '[' | ']' | '，' | '。' | '！' | '？' | '…' | '、'
                | ':' | '；' | '—' | '-' | '–' | ',' | '.'
            )
        }).collect();
        let core = core.trim();
        core.chars().count() >= 2 && core.chars().all(|ch| ch == '等' || ch == '待')
    };
    let mut first = 0;
    while first < lines.len() && (lines[first].trim().is_empty() || is_placeholder(lines[first])) {
        first += 1;
    }
    let mut last = lines.len();
    while last > first && (lines[last - 1].trim().is_empty() || is_placeholder(lines[last - 1])) {
        last -= 1;
    }
    lines[first..last].join("
")
}

fn truncate_chars(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(limit).collect();
    out.push('…');
    out
}

async fn read_json_file<T: serde::de::DeserializeOwned + Default>(path: &FsPath) -> T {
    match fs::read(path).await {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_default(),
        Err(_) => T::default(),
    }
}

async fn write_json_file<T: Serialize>(path: &FsPath, value: &T) -> Result<(), ApiError> {
    let bytes = serde_json::to_vec_pretty(value).map_err(ApiError::internal)?;
    fs::write(path, bytes).await.map_err(ApiError::internal)
}

/// 8GB 單機的提示預算（以「字元」估計）：(故事聖經, 上下文, Skill 節選)。
/// 上下文視窗有限，把所有資料都塞進去只會讓模型超時或忽略後段指令。
fn prompt_budget(ctx_size: u32) -> (usize, usize, usize) {
    if ctx_size <= 4096 {
        (1200, 2200, 600)
    } else if ctx_size <= 8192 {
        (1800, 3000, 1000)
    } else {
        (2600, 4200, 1600)
    }
}

/// 審稿需要看到整章，預算比續寫寬一點：(正文, 聖經, 前文章節尾段)。
fn review_budget(ctx_size: u32) -> (usize, usize, usize) {
    if ctx_size <= 4096 {
        (2100, 780, 420)
    } else if ctx_size <= 8192 {
        (4300, 1100, 700)
    } else {
        (6200, 1500, 1100)
    }
}

/// 關鍵字觸發故事聖經注入的結果。
#[derive(Debug, Clone, Default)]
struct LoreInjection {
    text: String,
    matched: Vec<String>,
    omitted: usize,
    keyword_mode: bool,
}

struct LoreSection {
    title: String,
    keywords: Vec<String>,
    display_text: String,
}

fn bible_heading_title(line: &str) -> Option<&str> {
    let trimmed = line.trim_start();
    let hashes = trimmed.chars().take_while(|&ch| ch == '#').count();
    if !(1..=2).contains(&hashes) {
        return None;
    }
    if !trimmed.chars().nth(hashes).is_some_and(char::is_whitespace) {
        return None;
    }
    Some(trimmed[hashes..].trim())
}

fn split_keyword_list(value: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for part in value.split(|ch: char| {
        matches!(ch, '、' | '，' | ',' | '；' | ';' | '|' | '｜' | '／' | '/')
    }) {
        let keyword = part
            .trim()
            .trim_matches(|ch: char| {
                matches!(
                    ch,
                    '「' | '」' | '『' | '』' | '（' | '）' | '(' | ')' | '[' | ']' | '"' | '\''
                )
            })
            .trim();
        if keyword.is_empty() || keyword.chars().count() > 30 {
            continue;
        }
        let key = keyword.to_lowercase();
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        out.push(keyword.to_owned());
    }
    out
}

/// 解析「觸發關鍵字：A、B」這類標註行；回傳 None 表示不是觸發標註行。
fn trigger_line_keywords(line: &str) -> Option<Vec<String>> {
    let trimmed = line
        .trim_start()
        .trim_start_matches(|ch: char| matches!(ch, '-' | '*' | '>' | '·' | '•') || ch.is_whitespace())
        .trim();
    if trimmed.is_empty() {
        return None;
    }
    let mut colon = None;
    for (byte_idx, ch) in trimmed.char_indices() {
        if matches!(ch, ':' | '：') {
            colon = Some((byte_idx, ch.len_utf8()));
            break;
        }
        if byte_idx > 64 {
            break;
        }
    }
    let (byte_idx, colon_len) = colon?;
    let label = trimmed[..byte_idx].replace(' ', "").to_lowercase();
    let recognized = matches!(
        label.as_str(),
        "觸發關鍵字"
            | "觸發關鍵詞"
            | "觸發詞"
            | "關鍵字"
            | "關鍵詞"
            | "trigger"
            | "triggers"
            | "triggerkeywords"
            | "keyword"
            | "keywords"
    );
    if !recognized {
        return None;
    }
    Some(split_keyword_list(&trimmed[byte_idx + colon_len..]))
}

fn keyword_variants(entity: &str) -> Vec<String> {
    let trimmed = entity.trim();
    let mut out: Vec<String> = Vec::new();
    if trimmed.is_empty() {
        return out;
    }
    out.push(trimmed.to_owned());
    if let Some((base, _)) = trimmed
        .char_indices()
        .find(|(_, ch)| matches!(ch, '（' | '(' | '【' | '['))
        .map(|(idx, _)| trimmed.split_at(idx))
    {
        if !base.trim().is_empty() {
            out.push(base.trim().to_owned());
        }
    }
    if trimmed.contains('／') || trimmed.contains('/') {
        for part in trimmed.split(['／', '/']) {
            if part.trim().chars().count() >= 2 {
                out.push(part.trim().to_owned());
            }
        }
    }
    let mut seen: Vec<String> = Vec::new();
    out.retain(|keyword| {
        let key = keyword.to_lowercase();
        if keyword.chars().count() < 2 || seen.contains(&key) {
            return false;
        }
        seen.push(key);
        true
    });
    out
}

fn name_from_lore_body(body: &str) -> Vec<String> {
    for line in body.lines() {
        let trimmed = line
            .trim_start()
            .trim_start_matches(|ch: char| matches!(ch, '-' | '*' | '>' | '·' | '•') || ch.is_whitespace())
            .trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((label, rest)) = trimmed.split_once('：').or_else(|| trimmed.split_once(':')) else {
            continue;
        };
        if !(label.contains("姓名") || label.contains("名稱") || label.contains("角色名")) {
            continue;
        }
        let name = rest
            .trim()
            .split(|ch: char| matches!(ch, '/' | '／' | '|' | '｜' | '、' | '，' | ',' | '（' | '(' | '；' | ';'))
            .next()
            .unwrap_or("")
            .trim();
        if (2..=30).contains(&name.chars().count()) {
            return vec![name.to_owned()];
        }
    }
    Vec::new()
}

fn derive_lore_keywords(title: &str, body: &str) -> Vec<String> {
    let title = title.trim();
    let core_markers = [
        "故事聖經", "一句話", "世界觀", "故事基調", "商業章節", "章節規格", "文風", "禁忌",
        "推進模式", "通用", "通則", "總則", "注意事項", "寫作規範",
    ];
    if title.is_empty() || core_markers.iter().any(|marker| title.contains(marker)) {
        return Vec::new();
    }
    let generic = [
        "角色卡", "人物卡", "主角卡", "角色", "人物", "設定卡", "道具卡", "道具", "招式卡",
        "招式", "技能卡", "技能", "地點卡", "地點", "組織卡", "組織", "陣營", "勢力", "種族",
        "伏筆", "設定",
    ];
    let entity = ["｜", "|", "：", ":"]
        .iter()
        .find_map(|separator| {
            title
                .split_once(separator)
                .map(|(_, right)| right.trim())
                .filter(|right| !right.is_empty())
        })
        .or_else(|| (!generic.contains(&title)).then_some(title))
        .unwrap_or("");
    if !entity.is_empty() {
        return keyword_variants(entity);
    }
    name_from_lore_body(body)
        .into_iter()
        .flat_map(|name| keyword_variants(&name))
        .collect()
}

fn parse_bible_sections(bible: &str) -> Vec<LoreSection> {
    let mut raw: Vec<(String, Vec<&str>)> = Vec::new();
    let mut title = String::new();
    let mut lines: Vec<&str> = Vec::new();
    for line in bible.lines() {
        if let Some(next_title) = bible_heading_title(line) {
            if !title.is_empty() || lines.iter().any(|item| !item.trim().is_empty()) {
                raw.push((title, lines));
            }
            title = next_title.to_owned();
            lines = Vec::new();
        } else {
            lines.push(line);
        }
    }
    if !title.is_empty() || lines.iter().any(|item| !item.trim().is_empty()) {
        raw.push((title, lines));
    }
    let mut sections = Vec::new();
    for (title, lines) in raw {
        let mut keywords: Vec<String> = Vec::new();
        let mut explicit = false;
        let mut kept: Vec<&str> = Vec::new();
        for line in lines {
            if let Some(found) = trigger_line_keywords(line) {
                explicit = true;
                keywords.extend(found);
            } else {
                kept.push(line);
            }
        }
        let body = kept.join("\n");
        let body_trimmed = body.trim();
        if body_trimmed.is_empty() {
            continue;
        }
        if !explicit {
            keywords = derive_lore_keywords(&title, body_trimmed);
        }
        let display_text = if title.is_empty() {
            body_trimmed.to_owned()
        } else {
            format!("## {title}\n{body_trimmed}")
        };
        sections.push(LoreSection {
            title,
            keywords,
            display_text,
        });
    }
    sections
}

fn lore_section_label(section: &LoreSection) -> String {
    let title = section.title.trim();
    if title.is_empty() {
        return section.keywords.iter().take(3).cloned().collect::<Vec<_>>().join("、");
    }
    if section.keywords.is_empty()
        || section
            .keywords
            .iter()
            .any(|keyword| title.contains(keyword.as_str()))
    {
        title.to_owned()
    } else {
        format!(
            "{title}（{}）",
            section
                .keywords
                .iter()
                .take(3)
                .cloned()
                .collect::<Vec<_>>()
                .join("、")
        )
    }
}

fn append_lore_part(parts: &mut Vec<String>, used: &mut usize, text: &str, limit: usize) -> bool {
    let text = text.trim();
    if text.is_empty() {
        return false;
    }
    let sep = if parts.is_empty() { 0 } else { 2 };
    let remaining = limit.saturating_sub(*used + sep);
    if remaining == 0 {
        return false;
    }
    let len = text.chars().count();
    if len <= remaining {
        parts.push(text.to_owned());
        *used += sep + len;
        true
    } else if remaining >= 80 {
        parts.push(truncate_chars(text, remaining));
        *used = limit;
        true
    } else {
        false
    }
}

fn is_bible_template_placeholder_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    let content = trimmed
        .trim_start_matches(|ch: char| matches!(ch, '-' | '*' | '>' | '·' | '•') || ch.is_whitespace())
        .trim();
    let Some((label, value)) = content
        .split_once('：')
        .or_else(|| content.split_once(':'))
    else {
        return false;
    };
    let label = label.trim();
    let value = value.trim();
    if value.is_empty() {
        return matches!(
            label,
            "說話習慣 / 口頭禪"
                | "說話習慣／口頭禪"
                | "絕對不會做的事"
                | "成長弧線"
                | "姓名 / 年齡"
                | "外在目標"
                | "內在缺口"
        );
    }
    ["依人格特質補一句", "補一項角色底線", "替主角取個名字"]
        .iter()
        .any(|hint| value.contains(hint))
}

/// 故事聖經進提示詞前先去掉空白角色卡欄位與範本提示字，
/// 避免模型把「說話習慣 / 口頭禪：」這類表單標籤當成正文素材。
fn sanitize_bible_for_prompt(bible: &str) -> String {
    let mut blocks: Vec<String> = Vec::new();
    let mut current: Vec<String> = Vec::new();
    let mut current_is_sub = false;
    let flush = |current: &mut Vec<String>, current_is_sub: bool, blocks: &mut Vec<String>| {
        while current.first().is_some_and(|line| line.trim().is_empty()) {
            current.remove(0);
        }
        while current.last().is_some_and(|line| line.trim().is_empty()) {
            current.pop();
        }
        if current.is_empty() {
            return;
        }
        if current_is_sub && !current.iter().skip(1).any(|line| !line.trim().is_empty()) {
            current.clear();
            return;
        }
        blocks.push(current.join("\n"));
        current.clear();
    };
    for line in bible.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("## ") || trimmed.starts_with("# ") {
            flush(&mut current, current_is_sub, &mut blocks);
            current_is_sub = trimmed.starts_with("## ");
            current.push(line.replace("（替主角取個名字）", "（待命名）"));
            continue;
        }
        if !is_bible_template_placeholder_line(line) {
            current.push(line.to_owned());
        }
    }
    flush(&mut current, current_is_sub, &mut blocks);
    blocks.join("\n\n")
}

/// 依「本章掃描文字」聚焦注入故事聖經：通則（沒有關鍵字的條目）永遠保留，
/// 具名條目優先注入命中關鍵字者，其次才用剩餘預算補其他條目。
fn inject_bible_lore(bible: &str, scan_text: &str, limit: usize) -> LoreInjection {
    let cleaned = sanitize_bible_for_prompt(bible);
    let trimmed = cleaned.trim();
    if trimmed.is_empty() || limit == 0 {
        return LoreInjection::default();
    }
    let sections = parse_bible_sections(trimmed);
    let entity_count = sections.iter().filter(|section| !section.keywords.is_empty()).count();
    if entity_count == 0 || trimmed.chars().count() <= limit {
        return LoreInjection {
            text: truncate_chars(trimmed, limit),
            ..Default::default()
        };
    }
    let haystack = scan_text.to_lowercase();
    let mut scored: Vec<(usize, usize)> = Vec::new();
    for (index, section) in sections.iter().enumerate() {
        if section.keywords.is_empty() {
            continue;
        }
        let score: usize = section
            .keywords
            .iter()
            .map(|keyword| {
                let needle = keyword.to_lowercase();
                if needle.is_empty() {
                    0
                } else {
                    haystack.matches(&needle).count().min(5)
                }
            })
            .sum();
        if score > 0 {
            scored.push((index, score));
        }
    }
    let footer = "\n（已依本章關鍵字聚焦注入故事聖經；未列出的設定仍不可矛盾或自行新增。）";
    let body_limit = limit.saturating_sub(footer.chars().count());
    let mut parts: Vec<String> = Vec::new();
    let mut used = 0usize;
    let mut included = vec![false; sections.len()];
    let mut matched: Vec<String> = Vec::new();

    for (index, section) in sections.iter().enumerate() {
        if !section.keywords.is_empty() {
            continue;
        }
        if append_lore_part(&mut parts, &mut used, &section.display_text, body_limit) {
            included[index] = true;
        }
        if used >= body_limit {
            break;
        }
    }

    scored.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    for (index, _) in &scored {
        if included[*index] {
            continue;
        }
        let section = &sections[*index];
        let sep = if parts.is_empty() { 0 } else { 2 };
        let remaining = body_limit.saturating_sub(used + sep);
        if section.display_text.chars().count() <= remaining
            && append_lore_part(&mut parts, &mut used, &section.display_text, body_limit)
        {
            included[*index] = true;
            matched.push(lore_section_label(section));
        } else if remaining >= 120 {
            parts.push(truncate_chars(&section.display_text, remaining));
            used = body_limit;
            included[*index] = true;
            matched.push(lore_section_label(section));
            break;
        }
    }

    for (index, section) in sections.iter().enumerate() {
        if included[index] || section.keywords.is_empty() {
            continue;
        }
        let sep = if parts.is_empty() { 0 } else { 2 };
        let remaining = body_limit.saturating_sub(used + sep);
        if section.display_text.chars().count() <= remaining
            && append_lore_part(&mut parts, &mut used, &section.display_text, body_limit)
        {
            included[index] = true;
        }
    }

    let omitted = sections
        .iter()
        .enumerate()
        .filter(|(index, section)| !section.keywords.is_empty() && !included[*index])
        .count();
    let mut text = parts.join("\n\n");
    if omitted > 0 && !text.is_empty() {
        text.push_str(footer);
    }
    LoreInjection {
        text,
        matched,
        omitted,
        keyword_mode: omitted > 0,
    }
}

fn char_slice_tail(text: &str, limit: usize) -> String {
    let count = text.chars().count();
    if count <= limit {
        return text.to_owned();
    }
    text.chars().skip(count - limit).collect()
}

async fn read_team(root: &FsPath) -> Vec<TeamMember> {
    let path = root.join("team.json");
    let mut team = match fs::read(&path).await {
        Ok(bytes) => match serde_json::from_slice::<Vec<TeamMember>>(&bytes) {
            Ok(list) if !list.is_empty() => list,
            _ => default_team(),
        },
        Err(_) => default_team(),
    };
    let defaults = default_team();
    for member in &mut team {
        member.permissions = normalize_permissions(&member.permissions);
        let Some(fallback) = defaults.iter().find(|item| item.id == member.id) else {
            continue;
        };
        if member.department.trim().is_empty() {
            member.department = fallback.department.clone();
        }
        if member.group.trim().is_empty() {
            member.group = fallback.group.clone();
        }
        if member.focus.trim().is_empty() {
            member.focus = fallback.focus.clone();
        }
        if member.personality.trim().is_empty() {
            member.personality = fallback.personality.clone();
        }
        if member.voice.trim().is_empty() {
            member.voice = fallback.voice.clone();
        }
        if member.quirks.trim().is_empty() {
            member.quirks = fallback.quirks.clone();
        }
        if member.taboo.trim().is_empty() {
            member.taboo = fallback.taboo.clone();
        }
    }
    team
}

async fn persist_team(root: &FsPath, team: &[TeamMember]) -> Result<(), ApiError> {
    write_json_file(&root.join("team.json"), &team).await
}

async fn read_outline(root: &FsPath) -> OutlineData {
    read_json_file(&root.join("outlines.json")).await
}

async fn persist_outline(root: &FsPath, data: &OutlineData) -> Result<(), ApiError> {
    write_json_file(&root.join("outlines.json"), data).await
}

async fn read_reviews(root: &FsPath) -> ReviewsData {
    read_json_file(&root.join("reviews.json")).await
}

async fn persist_reviews(root: &FsPath, data: &ReviewsData) -> Result<(), ApiError> {
    write_json_file(&root.join("reviews.json"), data).await
}

/// KPI 只統計「初審」（round <= 1）的退修率，避免複核通過把退修率稀釋掉。
fn review_summary(data: &ReviewsData) -> Value {
    let round_one: Vec<&ReviewRecord> = data.history.iter().filter(|r| r.round <= 1).collect();
    let total = round_one.len();
    let revise = round_one.iter().filter(|r| r.verdict != "pass").count();
    let pass = total.saturating_sub(revise);
    let avg_score = if total == 0 {
        0
    } else {
        round_one.iter().map(|r| r.score).sum::<i32>() / total as i32
    };
    let rate = if total == 0 { 0 } else { (revise * 100) / total };
    json!({
        "total": total,
        "revise": revise,
        "pass": pass,
        "rejection_rate": rate,
        "avg_score": avg_score,
        "all_runs": data.history.len()
    })
}

async fn read_lore(root: &FsPath) -> LoreData {
    read_json_file(&root.join("lore_suggestions.json")).await
}

async fn persist_lore(root: &FsPath, data: &LoreData) -> Result<(), ApiError> {
    write_json_file(&root.join("lore_suggestions.json"), data).await
}

async fn read_chat(root: &FsPath) -> ChatData {
    read_json_file(&root.join("chat_rooms.json")).await
}

async fn persist_chat(root: &FsPath, data: &ChatData) -> Result<(), ApiError> {
    write_json_file(&root.join("chat_rooms.json"), data).await
}

async fn read_tracker(root: &FsPath) -> Tracker {
    let mut tracker: Tracker = read_json_file(&root.join("tracker.json")).await;
    if tracker.daily_goal == 0 {
        tracker.daily_goal = 2000;
    }
    if tracker.book_goal == 0 {
        tracker.book_goal = 100_000;
    }
    for item in &mut tracker.foreshadowing {
        if item.status.is_empty() {
            item.status = "open".to_owned();
        }
    }
    tracker
}

async fn persist_tracker(root: &FsPath, tracker: &Tracker) -> Result<(), ApiError> {
    write_json_file(&root.join("tracker.json"), tracker).await
}

/// 以 UTC+8（台灣）計算日期鍵；前端 twDateKey() 使用相同公式。
fn date_key_from_secs(secs: u64) -> String {
    let days = ((secs + 8 * 3600) / 86_400) as i64;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}")
}

fn today_key() -> String {
    date_key_from_secs(now_seconds())
}

/// Howard Hinnant 的 civil_from_days 演算法（不引入額外日期套件）。
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if month <= 2 { y + 1 } else { y }, month, day)
}

/// 儲存章節時記錄每日字數淨增量，供「每日產出 KPI」使用。
async fn record_daily_delta(root: &FsPath, delta: i64) {
    let mut tracker = read_tracker(root).await;
    let entry = tracker.daily.entry(today_key()).or_default();
    entry.words += delta;
    entry.saved += 1;
    while tracker.daily.len() > 120 {
        if let Some(oldest) = tracker.daily.keys().next().cloned() {
            tracker.daily.remove(&oldest);
        } else {
            break;
        }
    }
    let _ = write_json_file(&root.join("tracker.json"), &tracker).await;
}

/// 把「所屬卷綱＋章綱＋已拍板走向＋場景細綱」整理成可注入提示的文字。
/// 三級大綱缺任何一級都不算完整；這裡把三級串在同一份區塊裡，生成、審稿、修訂都會看到。
fn outline_block(data: &OutlineData, chapter_id: &str) -> String {
    let Some(outline) = data.chapters.get(chapter_id) else {
        return String::new();
    };
    let mut parts: Vec<String> = Vec::new();

    let mut chapter_parts: Vec<String> = Vec::new();
    for (label, value) in [
        ("目標", &outline.goal),
        ("阻礙", &outline.obstacle),
        ("轉折", &outline.turn),
        ("代價", &outline.cost),
        ("章尾鉤子", &outline.hook),
    ] {
        if !value.trim().is_empty() {
            chapter_parts.push(format!(
                "{label}：{}",
                truncate_chars(value.trim(), 90)
            ));
        }
    }
    if !chapter_parts.is_empty() {
        parts.push(format!("章綱｜{}", chapter_parts.join("；")));
    }

    if let Some(chosen) = outline.chosen_option.as_ref() {
        let mut items = vec![format!("已拍板走向：{}", chosen.title.trim())];
        if !chosen.direction.trim().is_empty() {
            items.push(format!(
                "走向：{}",
                truncate_chars(chosen.direction.trim(), 100)
            ));
        }
        if !chosen.conflict.trim().is_empty() {
            items.push(format!(
                "衝突點：{}",
                truncate_chars(chosen.conflict.trim(), 60)
            ));
        }
        if !chosen.hook.trim().is_empty() {
            items.push(format!(
                "章尾鉤子：{}",
                truncate_chars(chosen.hook.trim(), 60)
            ));
        }
        parts.push(format!("已拍板劇情走向（必須採用）｜{}", items.join("；")));
    }

    if let Some(volume) = data
        .volumes
        .iter()
        .find(|volume| !outline.volume_id.trim().is_empty() && volume.id == outline.volume_id)
    {
        let mut items = vec![format!("所屬卷：{}", volume.title.trim())];
        for (label, value) in [
            ("卷摘要", &volume.summary),
            ("開卷目標", &volume.goal),
            ("中段轉折", &volume.mid),
            ("卷高潮", &volume.climax),
            ("卷尾鉤子", &volume.hook),
        ] {
            if !value.trim().is_empty() {
                items.push(format!(
                    "{label}：{}",
                    truncate_chars(value.trim(), 70)
                ));
            }
        }
        parts.push(format!("卷綱｜{}", truncate_chars(&items.join("；"), 300)));
    }

    let beats: Vec<String> = outline
        .beats
        .iter()
        .filter(|beat| !beat.text.trim().is_empty())
        .map(|beat| {
            format!(
                "- [{}] {}",
                if beat.done { "x" } else { " " },
                truncate_chars(beat.text.trim(), 120)
            )
        })
        .collect();
    if !beats.is_empty() {
        parts.push(format!(
            "場景細綱（[x] 已完成、[ ] 待寫）：\n{}",
            beats.join("\n")
        ));
    }
    parts.join("\n")
}

async fn chapter_exists(state: &AppState, id: &str) -> Result<bool, ApiError> {
    let path = chapter_path(state, id)?;
    Ok(fs::metadata(path).await.map(|m| m.is_file()).unwrap_or(false))
}

/// 讀取章節檔（標題＋正文）。找不到時回傳 400。
async fn load_chapter_file(state: &AppState, id: &str) -> Result<(String, String), ApiError> {
    let path = chapter_path(state, id)?;
    let raw = fs::read_to_string(&path)
        .await
        .map_err(|_| ApiError::bad_request(format!("找不到章節：{id}")))?;
    let title = raw
        .lines()
        .next()
        .unwrap_or("未命名章節")
        .trim_start_matches('#')
        .trim()
        .to_owned();
    let body = strip_heading(&raw);
    Ok((title, body))
}

async fn load_chapters(root: &FsPath) -> Result<Vec<Chapter>, ApiError> {
    let mut entries = fs::read_dir(root.join("chapters"))
        .await
        .map_err(ApiError::internal)?;
    let meta = read_chapter_meta(root).await;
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
            let meta_text = |key: &str| {
                entry_meta
                    .and_then(|v| v.get(key))
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_owned()
            };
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
                pov: meta_text("pov"),
                scene_time: meta_text("scene_time"),
                location: meta_text("location"),
                notes: meta_text("notes"),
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
    Ok(chapters)
}

/// 判斷一章內容其實是整份故事聖經（例如誤存成〈設定〉的章節）。
/// 不依賴單一標題：舊版匯入的聖經可能沒有「## 一句話賣點」，但會含多個聖經區段。
fn looks_like_bible(content: &str) -> bool {
    const BIBLE_SECTIONS: &[&str] = &[
        "## 一句話賣點",
        "## 世界觀",
        "## 故事基調",
        "## 主角卡",
        "## 角色卡",
        "## 推進模式",
        "## 商業章節規格",
        "## 文風與禁忌",
        "## 章節規格",
        "## 故事大綱",
    ];
    let hits = BIBLE_SECTIONS
        .iter()
        .filter(|section| content.contains(**section))
        .count();
    if hits >= 2 {
        return true;
    }
    if hits == 0 {
        return false;
    }
    let trimmed = content.trim_start();
    trimmed.starts_with("# 設定")
        || trimmed.starts_with("# 故事聖經")
        || trimmed
            .lines()
            .take(6)
            .any(|line| line.trim() == "故事聖經")
}

fn format_previous_context(
    chapters: &[Chapter],
    chapter_id: &str,
    count: usize,
    budget: usize,
) -> (String, Vec<String>) {
    if count == 0 || budget == 0 {
        return (String::new(), Vec::new());
    }
    let Some(index) = chapters.iter().position(|chapter| chapter.id == chapter_id) else {
        return (String::new(), Vec::new());
    };
    if index == 0 {
        return (String::new(), Vec::new());
    }
    let available: Vec<&Chapter> = chapters[..index]
        .iter()
        .filter(|chapter| !looks_like_bible(&chapter.content))
        .collect();
    if available.is_empty() {
        return (String::new(), Vec::new());
    }
    let max_chapters = (budget / 120).max(1);
    let take = count.min(max_chapters).min(available.len());
    let selected = &available[available.len() - take..];
    let per_chapter = (budget / selected.len()).max(1);
    let mut blocks = Vec::new();
    let mut titles = Vec::new();
    for chapter in selected {
        let body = clean_llama_output(&strip_heading(&chapter.content));
        let tail = char_slice_tail(body.trim(), per_chapter);
        if tail.trim().is_empty() {
            continue;
        }
        let title = chapter.title.trim();
        titles.push(title.to_owned());
        blocks.push(format!("〈{title}〉尾段：\n{tail}"));
    }
    (blocks.join("\n\n"), titles)
}

fn model_file_exists(settings: &Settings) -> Option<bool> {
    settings
        .model_path
        .as_deref()
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(|path| FsPath::new(path).is_file())
}

async fn workspace_audit(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let book_root = state.book_root();
    let chapters = load_chapters(&book_root).await?;
    let settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    let bible = read_bible(&book_root).await;
    let team = read_team(&state.root).await;
    let outline = read_outline(&book_root).await;
    let tracker = read_tracker(&book_root).await;
    let lore = read_lore(&book_root).await;
    let reviews = read_reviews(&book_root).await;
    Ok(Json(audit::build_report(
        &chapters,
        &team,
        &bible,
        &settings,
        &reviews,
        &tracker,
        &lore,
        &outline,
        model_file_exists(&settings),
    )))
}

async fn workspace(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let book_root = state.book_root();
    let active_book = state.active_book_id();
    let chapters = load_chapters(&book_root).await?;
    let settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    let bible = read_bible(&book_root).await;
    let team = read_team(&state.root).await;
    let outline = read_outline(&book_root).await;
    let tracker = read_tracker(&book_root).await;
    let lore = read_lore(&book_root).await;
    let reviews = read_reviews(&book_root).await;
    let chat = read_chat(&book_root).await;
    let memory_store = rag::read_memories(&book_root).await;
    let rag_summary = rag::cached_status(&state, &settings, memory_store.entries.len()).await;
    let registry = read_books_registry(&state.root).await;
    let active_title = registry
        .books
        .iter()
        .find(|book| book.id == active_book)
        .map(|book| book.title.clone())
        .unwrap_or_else(|| DEFAULT_BOOK_TITLE.to_owned());
    let audit_report = audit::build_report(
        &chapters,
        &team,
        &bible,
        &settings,
        &reviews,
        &tracker,
        &lore,
        &outline,
        model_file_exists(&settings),
    );
    let analytics = compute_book_analytics(&chapters, &outline, &tracker);
    let lore_pending: Vec<LoreSuggestion> = lore
        .suggestions
        .into_iter()
        .filter(|item| item.status == "pending")
        .collect();
    let members: Vec<Value> = team
        .iter()
        .map(|member| {
            json!({
                "id": member.id,
                "name": member.name,
                "role": format!("{}・{}", member.department, member.title),
                "group": member.group,
                "core": member.core
            })
        })
        .collect();
    Ok(Json(json!({
        "chapters": chapters,
        "members": members,
        "team": team,
        "settings": public_settings(&settings),
        "workspace": book_root.to_string_lossy(),
        "books": registry.books,
        "active_book": active_book,
        "book_title": active_title,
        "bible": bible,
        "outline": outline,
        "tracker": tracker,
        "lore_pending": lore_pending,
        "reviews_latest": reviews.latest,
        "review_summary": review_summary(&reviews),
        "audit": audit_report,
        "analytics": analytics,
        "chat_rooms": chat.rooms,
        "memories": memory_store.entries,
        "rag": rag_summary,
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
    let mut meta = read_chapter_meta(&state.book_root()).await;
    let next_order = meta
        .values()
        .filter_map(|v| v.get("order").and_then(|o| o.as_u64()))
        .max()
        .map(|m| m + 1)
        .unwrap_or(0) as u32;
    meta.insert(
        id.clone(),
        json!({
            "status": "draft",
            "order": next_order,
            "pov": "",
            "scene_time": "",
            "location": "",
            "notes": ""
        }),
    );
    let _ = persist_chapter_meta(&state.book_root(), &meta).await;
    let initial_words = count_non_ws(&strip_heading(&content)) as i64;
    if initial_words > 0 {
        record_daily_delta(&state.book_root(), initial_words).await;
    }
    Ok(Json(Chapter {
        id,
        title: title.to_owned(),
        words: content.chars().filter(|ch| !ch.is_whitespace()).count(),
        content,
        updated: Some(now_seconds()),
        status: "draft".to_owned(),
        order: Some(next_order),
        pov: String::new(),
        scene_time: String::new(),
        location: String::new(),
        notes: String::new(),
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
    let old_words = fs::read_to_string(&path)
        .await
        .map(|old| count_non_ws(&strip_heading(&old)) as i64)
        .unwrap_or(0);
    let new_words = count_non_ws(&strip_heading(&content)) as i64;
    fs::write(&path, &content)
        .await
        .map_err(ApiError::internal)?;
    record_daily_delta(&state.book_root(), new_words - old_words).await;
    if request.pov.is_some()
        || request.scene_time.is_some()
        || request.location.is_some()
        || request.notes.is_some()
    {
        let mut meta = read_chapter_meta(&state.book_root()).await;
        let entry = meta.entry(id.clone()).or_insert_with(|| json!({}));
        if let Some(obj) = entry.as_object_mut() {
            let mut set_field = |key: &str, value: &Option<String>, limit: usize| {
                if let Some(raw) = value {
                    obj.insert(
                        key.to_owned(),
                        Value::String(truncate_chars(raw.trim(), limit)),
                    );
                }
            };
            set_field("pov", &request.pov, 80);
            set_field("scene_time", &request.scene_time, 80);
            set_field("location", &request.location, 120);
            set_field("notes", &request.notes, 1000);
        }
        persist_chapter_meta(&state.book_root(), &meta).await?;
    }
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
            let mut meta = read_chapter_meta(&state.book_root()).await;
            meta.remove(&id);
            let _ = persist_chapter_meta(&state.book_root(), &meta).await;
            let mut reviews = read_reviews(&state.book_root()).await;
            let had_latest = reviews.latest.remove(&id).is_some();
            let history_before = reviews.history.len();
            reviews.history.retain(|record| record.chapter_id != id);
            if had_latest || reviews.history.len() != history_before {
                let _ = persist_reviews(&state.book_root(), &reviews).await;
            }
            let mut outline = read_outline(&state.book_root()).await;
            let had_outline = outline.chapters.remove(&id).is_some();
            let had_options = outline.options.remove(&id).is_some();
            if had_outline || had_options {
                let _ = persist_outline(&state.book_root(), &outline).await;
            }
            let snapshots_dir = state.book_root().join("snapshots").join(&id);
            let _ = fs::remove_dir_all(snapshots_dir).await;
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
    let path = chapter_path(&state, &id)?;
    let status = normalize_status(request.status.trim());
    if status == "final" {
        let content = fs::read_to_string(&path).await.unwrap_or_default();
        let team = read_team(&state.root).await;
        let writer = member_or_default(&team, "lead_writer");
        let phrases = persona_leak_phrases(Some(&writer));
        let leaked = phrases
            .iter()
            .map(String::as_str)
            .chain(PERSONA_META_LEAKS.iter().copied())
            .find(|phrase| content.contains(phrase));
        if let Some(phrase) = leaked {
            return Err(ApiError::bad_request(format!(
                "章節仍含員工口癖或提示佔位字外洩（「{phrase}」），不能設為定稿；請先局部重寫或手動刪除該句，再送出審查。"
            )));
        }
    }
    let mut meta = read_chapter_meta(&state.book_root()).await;
    let entry = meta.entry(id.clone()).or_insert_with(|| json!({}));
    if let Some(obj) = entry.as_object_mut() {
        obj.insert("status".to_owned(), Value::String(status.clone()));
    }
    persist_chapter_meta(&state.book_root(), &meta).await?;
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
    let mut entries = fs::read_dir(state.book_root().join("chapters"))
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
    let mut meta = read_chapter_meta(&state.book_root()).await;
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
    persist_chapter_meta(&state.book_root(), &meta).await?;
    Ok(Json(json!({"ok": true, "ids": request.ids})))
}

async fn get_bible(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!({"bible": read_bible(&state.book_root()).await})))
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
    fs::write(state.book_root().join("bible.md"), request.bible)
        .await
        .map_err(ApiError::internal)?;
    Ok(Json(json!({"ok": true})))
}


// ---------------------------------------------------------------------------
// 版本快照、全書檢索／安全取代、作品備份匯入與寫作分析
// ---------------------------------------------------------------------------

fn valid_chapter_key(id: &str) -> bool {
    !id.is_empty() && id.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
}

fn valid_snapshot_key(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 80
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

#[derive(Clone, Serialize, Deserialize, Default)]
struct SnapshotRecord {
    #[serde(default)]
    id: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    content: String,
    #[serde(default)]
    words: usize,
    #[serde(default)]
    created: u64,
}

impl SnapshotRecord {
    fn body_text(&self) -> String {
        if self.content.trim().is_empty() {
            self.body.clone()
        } else {
            strip_heading(&self.content)
        }
    }

    fn meta_json(&self) -> Value {
        json!({
            "id": self.id,
            "label": self.label,
            "title": self.title,
            "words": self.words,
            "created": self.created,
        })
    }

    fn preview_json(&self) -> Value {
        json!({
            "id": self.id,
            "label": self.label,
            "title": self.title,
            "body": self.body_text(),
            "content": self.content,
            "words": self.words,
            "created": self.created,
        })
    }
}

fn snapshot_dir(root: &FsPath, chapter_id: &str) -> Result<PathBuf, ApiError> {
    if !valid_chapter_key(chapter_id) {
        return Err(ApiError::bad_request("無效的章節識別碼。"));
    }
    Ok(root.join("snapshots").join(chapter_id))
}

async fn read_snapshot_records(root: &FsPath, chapter_id: &str) -> Vec<SnapshotRecord> {
    let Ok(dir) = snapshot_dir(root, chapter_id) else {
        return Vec::new();
    };
    let Ok(mut entries) = fs::read_dir(&dir).await else {
        return Vec::new();
    };
    let mut records = Vec::new();
    while let Ok(Some(entry)) = entries.next_entry().await {
        if entry.path().extension().is_none_or(|ext| ext != "json") {
            continue;
        }
        let Ok(bytes) = fs::read(entry.path()).await else {
            continue;
        };
        if let Ok(record) = serde_json::from_slice::<SnapshotRecord>(&bytes) {
            if !record.id.trim().is_empty() {
                records.push(record);
            }
        }
    }
    records.sort_by(|left, right| {
        right
            .created
            .cmp(&left.created)
            .then_with(|| right.id.cmp(&left.id))
    });
    records
}

async fn snapshot_list_json(root: &FsPath, chapter_id: &str) -> Vec<Value> {
    read_snapshot_records(root, chapter_id)
        .await
        .iter()
        .map(SnapshotRecord::meta_json)
        .collect()
}

async fn create_snapshot_record(
    root: &FsPath,
    chapter_id: &str,
    label: &str,
    title: &str,
    body: &str,
) -> Result<SnapshotRecord, ApiError> {
    let dir = snapshot_dir(root, chapter_id)?;
    fs::create_dir_all(&dir).await.map_err(ApiError::internal)?;
    let clean_title = if title.trim().is_empty() {
        "未命名章節".to_owned()
    } else {
        truncate_chars(&title.trim().replace(['\n', '\r'], " "), 120)
    };
    let clean_label = if label.trim().is_empty() {
        "手動備份".to_owned()
    } else {
        truncate_chars(label.trim(), 120)
    };
    let clean_body = strip_heading(body);
    let full = format!("# {clean_title}\n\n{clean_body}");
    let millis = now_millis();
    let mut id = format!("snap-{millis}");
    let mut suffix = 1u32;
    while dir.join(format!("{id}.json")).exists() {
        id = format!("snap-{millis}-{suffix}");
        suffix += 1;
    }
    let record = SnapshotRecord {
        id,
        label: clean_label,
        title: clean_title,
        words: count_non_ws(&clean_body),
        body: clean_body,
        content: full,
        created: now_seconds(),
    };
    write_json_file(&dir.join(format!("{}.json", record.id)), &record).await?;
    const MAX_SNAPSHOTS: usize = 25;
    let records = read_snapshot_records(root, chapter_id).await;
    for old in records.into_iter().skip(MAX_SNAPSHOTS) {
        let _ = fs::remove_file(dir.join(format!("{}.json", old.id))).await;
    }
    Ok(record)
}

#[derive(Deserialize)]
struct CreateSnapshotRequest {
    #[serde(default)]
    label: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    content: String,
}

async fn list_chapter_snapshots(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let root = state.book_root();
    chapter_path(&state, &id)?;
    Ok(Json(json!({
        "ok": true,
        "snapshots": snapshot_list_json(&root, &id).await,
    })))
}

async fn create_chapter_snapshot(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<CreateSnapshotRequest>,
) -> Result<Json<Value>, ApiError> {
    chapter_path(&state, &id)?;
    let root = state.book_root();
    let (title, file_body) = load_chapter_file(&state, &id)
        .await
        .unwrap_or_else(|_| (String::from("未命名章節"), String::new()));
    let title = if request.title.trim().is_empty() {
        title
    } else {
        request.title.trim().to_owned()
    };
    let label = if request.label.trim().is_empty() {
        "手動備份".to_owned()
    } else {
        request.label
    };
    let body = if request.content.trim().is_empty() {
        file_body
    } else {
        request.content
    };
    let record = create_snapshot_record(&root, &id, &label, &title, &body).await?;
    Ok(Json(json!({
        "ok": true,
        "snapshot": record.preview_json(),
        "snapshots": snapshot_list_json(&root, &id).await,
    })))
}

async fn get_chapter_snapshot(
    State(state): State<AppState>,
    Path((id, snap_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    chapter_path(&state, &id)?;
    if !valid_snapshot_key(&snap_id) {
        return Err(ApiError::bad_request("無效的快照識別碼。"));
    }
    let dir = snapshot_dir(&state.book_root(), &id)?;
    let path = dir.join(format!("{snap_id}.json"));
    let bytes = fs::read(&path)
        .await
        .map_err(|_| ApiError::bad_request("找不到這份版本快照。"))?;
    let record: SnapshotRecord = serde_json::from_slice(&bytes)
        .map_err(|_| ApiError::bad_request("快照檔案格式無效。"))?;
    Ok(Json(json!({
        "ok": true,
        "snapshot": record.preview_json(),
    })))
}

async fn delete_chapter_snapshot(
    State(state): State<AppState>,
    Path((id, snap_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    chapter_path(&state, &id)?;
    if !valid_snapshot_key(&snap_id) {
        return Err(ApiError::bad_request("無效的快照識別碼。"));
    }
    let root = state.book_root();
    let dir = snapshot_dir(&root, &id)?;
    let path = dir.join(format!("{snap_id}.json"));
    match fs::remove_file(&path).await {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ApiError::bad_request("找不到這份版本快照。"));
        }
        Err(error) => return Err(ApiError::internal(error)),
    }
    Ok(Json(json!({
        "ok": true,
        "snapshots": snapshot_list_json(&root, &id).await,
    })))
}

async fn restore_chapter_snapshot(
    State(state): State<AppState>,
    Path((id, snap_id)): Path<(String, String)>,
) -> Result<Json<Value>, ApiError> {
    let path = chapter_path(&state, &id)?;
    if !valid_snapshot_key(&snap_id) {
        return Err(ApiError::bad_request("無效的快照識別碼。"));
    }
    let root = state.book_root();
    let dir = snapshot_dir(&root, &id)?;
    let snap_path = dir.join(format!("{snap_id}.json"));
    let bytes = fs::read(&snap_path)
        .await
        .map_err(|_| ApiError::bad_request("找不到這份版本快照。"))?;
    let record: SnapshotRecord = serde_json::from_slice(&bytes)
        .map_err(|_| ApiError::bad_request("快照檔案格式無效。"))?;
    let current_raw = fs::read_to_string(&path).await.unwrap_or_default();
    let current_title = current_raw
        .lines()
        .next()
        .unwrap_or("未命名章節")
        .trim_start_matches('#')
        .trim()
        .to_owned();
    let current_body = strip_heading(&current_raw);
    if !current_raw.trim().is_empty() {
        let _ = create_snapshot_record(
            &root,
            &id,
            "還原前自動備份",
            &current_title,
            &current_body,
        )
        .await;
    }
    let restored_title = if record.title.trim().is_empty() {
        "未命名章節".to_owned()
    } else {
        record.title.trim().replace(['\n', '\r'], " ")
    };
    let restored_body = record.body_text();
    let content = format!("# {restored_title}\n\n{restored_body}");
    let old_words = count_non_ws(&current_body) as i64;
    let new_words = count_non_ws(&restored_body) as i64;
    fs::write(&path, content).await.map_err(ApiError::internal)?;
    record_daily_delta(&root, new_words - old_words).await;
    Ok(Json(json!({
        "ok": true,
        "id": id,
        "snapshots": snapshot_list_json(&root, &id).await,
    })))
}

fn char_eq_ci(left: char, right: char) -> bool {
    left == right || left.to_lowercase().eq(right.to_lowercase())
}

fn find_char_ci(haystack: &[char], needle: &[char], from: usize) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() || from > haystack.len() - needle.len() {
        return None;
    }
    (from..=haystack.len() - needle.len())
        .find(|&index| haystack[index..index + needle.len()].iter().zip(needle).all(|(a, b)| char_eq_ci(*a, *b)))
}

fn count_char_ci(haystack: &[char], needle: &[char]) -> usize {
    if needle.is_empty() {
        return 0;
    }
    let mut hits = 0usize;
    let mut cursor = 0usize;
    while let Some(found) = find_char_ci(haystack, needle, cursor) {
        hits += 1;
        cursor = found + needle.len();
    }
    hits
}

fn search_snippet(text: &str, needle: &[char]) -> String {
    let chars: Vec<char> = text.chars().collect();
    let Some(pos) = find_char_ci(&chars, needle, 0) else {
        return text.chars().take(120).collect();
    };
    let start = pos.saturating_sub(36);
    let end = (pos + needle.len() + 54).min(chars.len());
    let slice: String = chars[start..end].iter().collect();
    let collapsed = slice.split_whitespace().collect::<Vec<_>>().join(" ");
    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        collapsed,
        if end < chars.len() { "…" } else { "" }
    )
}

#[derive(Deserialize)]
struct SearchQuery {
    #[serde(default)]
    q: String,
}

async fn search_workspace(
    State(state): State<AppState>,
    axum::extract::Query(query): axum::extract::Query<SearchQuery>,
) -> Result<Json<Value>, ApiError> {
    let raw_query = query.q.trim();
    if raw_query.is_empty() {
        return Ok(Json(json!({
            "ok": true,
            "query": "",
            "total_hits": 0,
            "results": [],
        })));
    }
    if raw_query.chars().count() > 200 {
        return Err(ApiError::bad_request("搜尋關鍵字過長（上限 200 字）。"));
    }
    let needle: Vec<char> = raw_query.chars().collect();
    let root = state.book_root();
    let chapters = load_chapters(&root).await?;
    let mut total_hits = 0usize;
    let mut results: Vec<Value> = Vec::new();
    for chapter in &chapters {
        let hay: Vec<char> = chapter.content.chars().collect();
        let hits = count_char_ci(&hay, &needle);
        if hits > 0 {
            total_hits += hits;
            results.push(json!({
                "kind": "chapter",
                "id": chapter.id,
                "title": chapter.title,
                "count": hits,
                "snippet": search_snippet(&chapter.content, &needle),
            }));
        }
    }
    let bible = read_bible(&root).await;
    let bible_hay: Vec<char> = bible.chars().collect();
    let bible_hits = count_char_ci(&bible_hay, &needle);
    if bible_hits > 0 {
        total_hits += bible_hits;
        results.push(json!({
            "kind": "bible",
            "id": "bible",
            "title": "故事聖經",
            "count": bible_hits,
            "snippet": search_snippet(&bible, &needle),
        }));
    }
    let outline = read_outline(&root).await;
    let outline_text = serde_json::to_string(&outline).unwrap_or_default();
    let outline_hay: Vec<char> = outline_text.chars().collect();
    let outline_hits = count_char_ci(&outline_hay, &needle);
    if outline_hits > 0 {
        total_hits += outline_hits;
        results.push(json!({
            "kind": "outline",
            "id": "outline",
            "title": "三級大綱",
            "count": outline_hits,
            "snippet": search_snippet(&outline_text, &needle),
        }));
    }
    Ok(Json(json!({
        "ok": true,
        "query": raw_query,
        "total_hits": total_hits,
        "results": results,
    })))
}

#[derive(Deserialize)]
struct ReplaceRequest {
    #[serde(default)]
    query: String,
    #[serde(default)]
    replacement: String,
    #[serde(default)]
    chapter_id: Option<String>,
}

async fn replace_in_workspace(
    State(state): State<AppState>,
    Json(request): Json<ReplaceRequest>,
) -> Result<Json<Value>, ApiError> {
    let query = request.query.as_str();
    if query.is_empty() {
        return Ok(Json(json!({
            "ok": true,
            "replaced_count": 0,
            "affected_chapters": 0,
        })));
    }
    if query.chars().count() > 500 {
        return Err(ApiError::bad_request("取代關鍵字過長（上限 500 字）。"));
    }
    if request.replacement.chars().count() > 20_000 {
        return Err(ApiError::bad_request("取代內容過長（上限 20,000 字）。"));
    }
    let root = state.book_root();
    let mut chapters = load_chapters(&root).await?;
    if let Some(target) = request.chapter_id.as_deref().map(str::trim).filter(|v| !v.is_empty()) {
        if !valid_chapter_key(target) {
            return Err(ApiError::bad_request("無效的章節識別碼。"));
        }
        if !chapters.iter().any(|ch| ch.id == target) {
            return Err(ApiError::bad_request(format!("找不到章節：{target}")));
        }
        chapters.retain(|ch| ch.id == target);
    }
    let mut replaced_count = 0usize;
    let mut affected_chapters = 0usize;
    for chapter in chapters {
        let hits = chapter.content.matches(query).count();
        if hits == 0 {
            continue;
        }
        let body = strip_heading(&chapter.content);
        let _ = create_snapshot_record(
            &root,
            &chapter.id,
            &format!("取代「{query}」前自動備份"),
            &chapter.title,
            &body,
        )
        .await?;
        let next_content = chapter.content.replace(query, &request.replacement);
        let old_words = count_non_ws(&body) as i64;
        let new_words = count_non_ws(&strip_heading(&next_content)) as i64;
        fs::write(root.join("chapters").join(format!("{}.md", chapter.id)), next_content)
            .await
            .map_err(ApiError::internal)?;
        record_daily_delta(&root, new_words - old_words).await;
        replaced_count += hits;
        affected_chapters += 1;
    }
    Ok(Json(json!({
        "ok": true,
        "replaced_count": replaced_count,
        "affected_chapters": affected_chapters,
    })))
}

const FILLER_WORDS: &[&str] = &[
    "突然", "忽然", "微微", "彷彿", "仿佛", "似乎", "好像", "不禁", "忍不住", "竟然",
    "其實", "有點", "一下子", "緩緩", "默默", "淡淡", "緊緊", "輕輕",
];

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x3040..=0x30FF
    )
}

fn count_word_units(text: &str) -> usize {
    let body = strip_heading(text);
    let mut cjk = 0usize;
    let mut latin = 0usize;
    let mut in_latin = false;
    for ch in body.chars() {
        if is_cjk_char(ch) {
            cjk += 1;
            in_latin = false;
        } else if ch.is_ascii_alphanumeric() {
            if !in_latin {
                latin += 1;
                in_latin = true;
            }
        } else {
            in_latin = false;
        }
    }
    cjk + latin
}

fn dialogue_word_units(body: &str) -> usize {
    let chars: Vec<char> = body.chars().collect();
    let mut total = 0usize;
    let mut index = 0usize;
    while index < chars.len() {
        let closing = match chars[index] {
            '「' => Some('」'),
            '『' => Some('』'),
            '"' => Some('"'),
            _ => None,
        };
        if let Some(close) = closing {
            if let Some(offset) = (index + 1..chars.len()).find(|&pos| chars[pos] == close) {
                let segment: String = chars[index..=offset].iter().collect();
                total += count_word_units(&segment);
                index = offset + 1;
                continue;
            }
        }
        index += 1;
    }
    total
}

fn compute_book_analytics(chapters: &[Chapter], outline: &OutlineData, tracker: &Tracker) -> Value {
    let mut total_words = 0usize;
    let mut total_dialogue_chars = 0usize;
    let mut total_sentences = 0usize;
    let mut total_paragraphs = 0usize;
    let mut outline_covered = 0usize;
    let mut pov_tagged = 0usize;
    let mut filler_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut pov_counts: BTreeMap<String, usize> = BTreeMap::new();
    let mut chapter_stats: Vec<Value> = Vec::new();

    for chapter in chapters {
        let body = strip_heading(&chapter.content);
        let words = count_word_units(&body);
        total_words += words;
        let dialogue_chars = dialogue_word_units(&body);
        total_dialogue_chars += dialogue_chars;
        let sentences = body
            .split(['。', '！', '？', '!', '?'])
            .filter(|part| !part.trim().is_empty())
            .count();
        total_sentences += sentences;
        let paragraphs = body
            .lines()
            .filter(|line| !line.trim().is_empty())
            .count();
        total_paragraphs += paragraphs;

        let mut chapter_filler = 0usize;
        for filler in FILLER_WORDS {
            let count = body.matches(filler).count();
            if count > 0 {
                *filler_counts.entry((*filler).to_owned()).or_insert(0) += count;
                chapter_filler += count;
            }
        }
        let has_outline = outline.chapters.get(&chapter.id).is_some_and(|item| {
            !item.goal.trim().is_empty()
                || !item.hook.trim().is_empty()
                || item.beats.iter().any(|beat| !beat.text.trim().is_empty())
        });
        if has_outline {
            outline_covered += 1;
        }
        let pov = chapter.pov.trim();
        if !pov.is_empty() {
            pov_tagged += 1;
            *pov_counts.entry(pov.to_owned()).or_insert(0) += 1;
        }
        let dialogue_pct = if words > 0 {
            ((dialogue_chars as f64 / words as f64) * 100.0)
                .round()
                .min(100.0) as u32
        } else {
            0
        };
        chapter_stats.push(json!({
            "id": chapter.id,
            "title": chapter.title,
            "status": chapter.status,
            "words": words,
            "dialogue_pct": dialogue_pct,
            "paragraphs": paragraphs,
            "filler_count": chapter_filler,
            "has_outline": has_outline,
            "pov": chapter.pov,
        }));
    }

    let mut fillers: Vec<(String, usize)> = filler_counts.into_iter().collect();
    fillers.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let top_fillers: Vec<Value> = fillers
        .into_iter()
        .take(8)
        .map(|(word, count)| json!({"word": word, "count": count}))
        .collect();
    let mut poves: Vec<(String, usize)> = pov_counts.into_iter().collect();
    poves.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    let pov_distribution: Vec<Value> = poves
        .into_iter()
        .map(|(pov, count)| json!({"pov": pov, "count": count}))
        .collect();

    let chapter_count = chapters.len();
    let book_goal = if tracker.book_goal == 0 { 100_000 } else { tracker.book_goal };
    let final_count = chapters.iter().filter(|ch| ch.status == "final").count();
    let pct = |value: usize, total: usize| -> usize {
        if total == 0 {
            0
        } else {
            ((value as f64 / total as f64) * 100.0).round() as usize
        }
    };
    json!({
        "total_chapters": chapter_count,
        "total_words": total_words,
        "book_goal": book_goal,
        "goal_pct": ((total_words as f64 / book_goal.max(1) as f64) * 100.0).round().min(100.0) as usize,
        "avg_words_per_chapter": if chapter_count > 0 { ((total_words as f64 / chapter_count as f64).round()) as usize } else { 0 },
        "avg_sentence_len": if total_sentences > 0 { ((total_words as f64 / total_sentences as f64).round()) as usize } else { 0 },
        "avg_dialogue_pct": if total_words > 0 { ((total_dialogue_chars as f64 / total_words as f64) * 100.0).round().min(100.0) as usize } else { 0 },
        "total_paragraphs": total_paragraphs,
        "estimated_read_min": ((total_words as f64 / 450.0).round() as usize).max(1),
        "outline_coverage_pct": pct(outline_covered, chapter_count),
        "outline_covered": outline_covered,
        "pov_tagged_pct": pct(pov_tagged, chapter_count),
        "pov_tagged": pov_tagged,
        "final_count": final_count,
        "final_pct": pct(final_count, chapter_count),
        "top_fillers": top_fillers,
        "pov_distribution": pov_distribution,
        "chapters": chapter_stats,
    })
}

#[derive(Serialize)]
struct BookBackupBook {
    title: String,
}

#[derive(Serialize)]
struct BookBackupChapter {
    title: String,
    content: String,
    status: String,
    order: u32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pov: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    scene_time: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    location: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    notes: String,
}

#[derive(Serialize)]
struct BookBackupBundle {
    schema: &'static str,
    version: &'static str,
    exported_at: u64,
    book: BookBackupBook,
    bible: String,
    chapters: Vec<BookBackupChapter>,
    outline: OutlineData,
    tracker: Tracker,
    chat_rooms: Vec<ChatRoom>,
}

async fn backup_book(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Response, ApiError> {
    let id = id.trim();
    if !valid_book_id(id) {
        return Err(ApiError::bad_request("無效的作品識別碼。"));
    }
    let registry = read_books_registry(&state.root).await;
    let Some(book) = registry.books.iter().find(|book| book.id == id) else {
        return Err(ApiError::bad_request("找不到這個作品，請重新整理作品清單。"));
    };
    let root = book_root_for(&state.root, id);
    if !book_dir_exists(&root).await {
        return Err(ApiError::bad_request("找不到這個作品的資料夾，可能已被移動或刪除。"));
    }
    let chapters = load_chapters(&root).await?;
    let backup_chapters = chapters
        .iter()
        .enumerate()
        .map(|(index, chapter)| BookBackupChapter {
            title: chapter.title.clone(),
            content: strip_heading(&chapter.content),
            status: chapter.status.clone(),
            order: chapter.order.unwrap_or(index as u32),
            pov: chapter.pov.clone(),
            scene_time: chapter.scene_time.clone(),
            location: chapter.location.clone(),
            notes: chapter.notes.clone(),
        })
        .collect();
    let bundle = BookBackupBundle {
        schema: "kite-studio-book-v1",
        version: "1.2.0",
        exported_at: now_seconds(),
        book: BookBackupBook {
            title: book.title.clone(),
        },
        bible: read_bible(&root).await,
        chapters: backup_chapters,
        outline: read_outline(&root).await,
        tracker: read_tracker(&root).await,
        chat_rooms: read_chat(&root).await.rooms,
    };
    let body = serde_json::to_string_pretty(&bundle).map_err(ApiError::internal)?;
    let mut response = body.into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename=\"book-{id}-backup.json\"")) {
        response.headers_mut().insert(header::CONTENT_DISPOSITION, value);
    }
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(response)
}

fn json_text(value: Option<&Value>, key: &str) -> String {
    value
        .and_then(|item| item.get(key))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_owned()
}

fn clean_imported_text(raw: &str, limit: usize) -> String {
    truncate_chars(raw.trim(), limit)
}

fn sanitize_imported_outline(value: &Value) -> OutlineData {
    let Some(obj) = value.as_object() else {
        return OutlineData::default();
    };
    let volumes = obj
        .get("volumes")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(200)
                .filter_map(|item| serde_json::from_value::<Volume>(item.clone()).ok())
                .collect()
        })
        .unwrap_or_default();
    let chapters = obj
        .get("chapters")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(key, item)| {
                    serde_json::from_value::<ChapterOutline>(item.clone())
                        .ok()
                        .map(|outline| (key.clone(), outline))
                })
                .collect()
        })
        .unwrap_or_default();
    let options = obj
        .get("options")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(key, item)| {
                    serde_json::from_value::<PlotOptions>(item.clone())
                        .ok()
                        .map(|options| (key.clone(), options))
                })
                .collect()
        })
        .unwrap_or_default();
    OutlineData {
        volumes,
        chapters,
        options,
    }
}

fn sanitize_imported_tracker(value: &Value) -> Tracker {
    let Some(obj) = value.as_object() else {
        return read_tracker_defaults();
    };
    let daily_goal = obj
        .get("daily_goal")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0)
        .map(|value| value.min(u32::MAX as u64) as u32)
        .unwrap_or(2000);
    let book_goal = obj
        .get("book_goal")
        .and_then(Value::as_u64)
        .filter(|value| *value > 0)
        .map(|value| value.min(u32::MAX as u64) as u32)
        .unwrap_or(100_000);
    let foreshadowing = obj
        .get("foreshadowing")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(500)
                .filter_map(|item| serde_json::from_value::<Foreshadow>(item.clone()).ok())
                .map(|mut item| {
                    if item.id.trim().is_empty() {
                        item.id = format!("fs-{}", now_millis());
                    }
                    if item.status.trim().is_empty() {
                        item.status = "open".to_owned();
                    }
                    item
                })
                .collect()
        })
        .unwrap_or_default();
    let characters = obj
        .get("characters")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .take(300)
                .enumerate()
                .filter_map(|(index, item)| {
                    let name = clean_imported_text(&json_text(Some(item), "name"), 80);
                    if name.is_empty() {
                        return None;
                    }
                    let note_value = item
                        .get("notes")
                        .and_then(Value::as_str)
                        .or_else(|| item.get("note").and_then(Value::as_str))
                        .unwrap_or("");
                    let id = {
                        let raw = json_text(Some(item), "id");
                        if raw.trim().is_empty() {
                            format!("char-{}-{index}", now_millis())
                        } else {
                            raw.trim().to_owned()
                        }
                    };
                    Some(TrackerCharacter {
                        id,
                        name,
                        role: clean_imported_text(&json_text(Some(item), "role"), 100),
                        archetype: clean_imported_text(&json_text(Some(item), "archetype"), 80),
                        age: clean_imported_text(&json_text(Some(item), "age"), 40),
                        appearance: clean_imported_text(&json_text(Some(item), "appearance"), 500),
                        personality: clean_imported_text(&json_text(Some(item), "personality"), 500),
                        goal: clean_imported_text(&json_text(Some(item), "goal"), 400),
                        weakness: clean_imported_text(&json_text(Some(item), "weakness"), 400),
                        relationship: clean_imported_text(&json_text(Some(item), "relationship"), 400),
                        status: clean_imported_text(&json_text(Some(item), "status"), 240),
                        affection: item
                            .get("affection")
                            .and_then(Value::as_i64)
                            .unwrap_or(0)
                            .clamp(-100, 100) as i32,
                        notes: clean_imported_text(note_value, 800),
                        updated: item
                            .get("updated")
                            .and_then(Value::as_u64)
                            .unwrap_or(0),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let daily = obj
        .get("daily")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .filter_map(|(key, item)| {
                    if let Some(stat) = serde_json::from_value::<DailyStat>(item.clone()).ok() {
                        Some((key.clone(), stat))
                    } else if let Some(words) = item.as_i64() {
                        Some((
                            key.clone(),
                            DailyStat {
                                words,
                                saved: 0,
                            },
                        ))
                    } else {
                        None
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let deadline = obj
        .get("deadline")
        .and_then(Value::as_str)
        .and_then(|raw| validate_deadline(raw).ok())
        .unwrap_or_default();
    Tracker {
        daily_goal,
        book_goal,
        deadline,
        foreshadowing,
        characters,
        daily,
    }
}

fn read_tracker_defaults() -> Tracker {
    Tracker {
        daily_goal: 2000,
        book_goal: 100_000,
        deadline: String::new(),
        foreshadowing: Vec::new(),
        characters: Vec::new(),
        daily: BTreeMap::new(),
    }
}

async fn import_book_backup(
    State(state): State<AppState>,
    Json(data): Json<Value>,
) -> Result<Json<Value>, ApiError> {
    if !data.is_object() {
        return Err(ApiError::bad_request("備份檔案格式無效。"));
    }
    if let Some(schema) = data.get("schema").and_then(Value::as_str) {
        if !schema.is_empty() && schema != "kite-studio-book-v1" {
            return Err(ApiError::bad_request(
                "不支援的備份檔案版本，請使用紙鳶 Studio 匯出的 JSON 備份。",
            ));
        }
    }
    let raw_title_input = data
        .get("book")
        .and_then(|book| book.get("title"))
        .and_then(Value::as_str)
        .unwrap_or("匯入作品");
    let raw_title = raw_title_input.trim();
    let raw_title = if raw_title.is_empty() {
        "匯入作品".to_owned()
    } else {
        truncate_chars(raw_title, 80)
    };
    let _guard = state.books_lock.lock().await;
    let mut registry = read_books_registry(&state.root).await;
    let mut book_title = raw_title.clone();
    if registry.books.iter().any(|book| book.title == book_title) {
        let base = book_title.trim_end_matches("（匯入）").to_owned();
        book_title = truncate_chars(&format!("{base}（匯入）"), 80);
        let mut suffix = 2u32;
        while registry.books.iter().any(|book| book.title == book_title) {
            book_title = truncate_chars(&format!("{base}（匯入 {suffix}）"), 80);
            suffix += 1;
        }
    }
    let millis = now_millis();
    let mut id = format!("book-{millis}");
    let mut suffix = 1u32;
    while registry.books.iter().any(|book| book.id == id)
        || book_dir_exists(&book_root_for(&state.root, &id)).await
    {
        id = format!("book-{millis}-{suffix}");
        suffix += 1;
    }
    if !valid_book_id(&id) {
        return Err(ApiError::internal("無法產生合法的作品識別碼。"));
    }
    let root = create_book_storage(&state.root, &id, &book_title).await?;
    let import_result: Result<(usize, Tracker), ApiError> = async {
        if let Some(bible) = data.get("bible").and_then(Value::as_str) {
            let safe_bible: String = bible.chars().take(500_000).collect();
            fs::write(root.join("bible.md"), safe_bible)
                .await
                .map_err(ApiError::internal)?;
        }
        let raw_chapters = data
            .get("chapters")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut indexed: Vec<(i64, usize, Value)> = raw_chapters
            .into_iter()
            .take(500)
            .enumerate()
            .map(|(index, value)| {
                let order = value
                    .get("order")
                    .and_then(Value::as_i64)
                    .or_else(|| value.get("order").and_then(Value::as_u64).map(|v| v as i64))
                    .unwrap_or(0);
                (order, index, value)
            })
            .collect();
        indexed.sort_by_key(|(order, index, _)| (*order, *index));
        let mut meta = serde_json::Map::new();
        let mut chapters_imported = 0usize;
        let chapter_millis = now_millis();
        for (_, index, raw) in indexed {
            if !raw.is_object() {
                continue;
            }
            let title_raw = raw
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("未命名章節")
                .trim()
                .replace(['\n', '\r'], " ");
            let title = if title_raw.is_empty() {
                "未命名章節".to_owned()
            } else {
                truncate_chars(&title_raw, 120)
            };
            let raw_content: String = raw
                .get("content")
                .and_then(Value::as_str)
                .unwrap_or("")
                .chars()
                .take(500_000)
                .collect();
            let body = strip_heading(&raw_content);
            let content = format!("# {title}\n\n{body}");
            let chapter_id = if chapters_imported == 0 {
                format!("chapter-{chapter_millis}")
            } else {
                format!("chapter-{chapter_millis}-{chapters_imported}")
            };
            let status = match raw.get("status").and_then(Value::as_str).unwrap_or("") {
                "review" => "review",
                "final" => "final",
                _ => "draft",
            };
            fs::write(
                root.join("chapters").join(format!("{chapter_id}.md")),
                content,
            )
            .await
            .map_err(ApiError::internal)?;
            let field = |key: &str| {
                raw.get(key)
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_owned()
            };
            meta.insert(
                chapter_id,
                json!({
                    "status": status,
                    "order": chapters_imported,
                    "pov": clean_imported_text(&field("pov"), 80),
                    "scene_time": clean_imported_text(&field("scene_time"), 80),
                    "location": clean_imported_text(&field("location"), 120),
                    "notes": clean_imported_text(&field("notes"), 1000),
                }),
            );
            chapters_imported += 1;
            let _ = index;
        }
        if !meta.is_empty() {
            let bytes = serde_json::to_vec_pretty(&meta).map_err(ApiError::internal)?;
            fs::write(chapter_meta_path(&root), bytes)
                .await
                .map_err(ApiError::internal)?;
        }
        if let Some(outline_value) = data.get("outline").filter(|value| value.is_object()) {
            let outline = sanitize_imported_outline(outline_value);
            persist_outline(&root, &outline).await?;
        }
        let tracker = if let Some(tracker_value) = data.get("tracker").filter(|value| value.is_object()) {
            let tracker = sanitize_imported_tracker(tracker_value);
            persist_tracker(&root, &tracker).await?;
            tracker
        } else {
            read_tracker_defaults()
        };
        if let Some(rooms_value) = data.get("chat_rooms").and_then(Value::as_array) {
            if !rooms_value.is_empty() {
                let mut rooms: Vec<ChatRoom> = rooms_value
                    .iter()
                    .take(24)
                    .filter_map(|item| serde_json::from_value::<ChatRoom>(item.clone()).ok())
                    .collect();
                for (index, room) in rooms.iter_mut().enumerate() {
                    if room.id.trim().is_empty() {
                        room.id = format!("import-room-{}", index + 1);
                    }
                    if room.title.trim().is_empty() {
                        room.title = "匯入的討論室".to_owned();
                    }
                }
                write_json_file(&root.join("chat_rooms.json"), &ChatData { rooms }).await?;
            }
        }
        Ok((chapters_imported, tracker))
    }
    .await;
    let (chapters_imported, _) = match import_result {
        Ok(result) => result,
        Err(error) => {
            let _ = fs::remove_dir_all(&root).await;
            return Err(error);
        }
    };
    let book = BookMeta {
        id: id.clone(),
        title: book_title,
        created_at: Some(now_seconds()),
        legacy: false,
    };
    registry.books.push(book.clone());
    registry.active = id.clone();
    if let Err(error) = persist_books_registry(&state.root, &registry).await {
        let _ = fs::remove_dir_all(&root).await;
        return Err(error);
    }
    if let Ok(mut active) = state.active_book.write() {
        active.id = id.clone();
        active.root = root.clone();
    }
    Ok(Json(json!({
        "ok": true,
        "book": book,
        "chaptersImported": chapters_imported,
        "active": id,
        "books": registry.books,
        "workspace": root.to_string_lossy(),
    })))
}

fn chapter_path(state: &AppState, id: &str) -> Result<PathBuf, ApiError> {
    if id.is_empty() || !id.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-') {
        return Err(ApiError::bad_request("無效的章節識別碼。"));
    }
    Ok(state.book_root().join("chapters").join(format!("{id}.md")))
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
    temperature: Option<f64>,
    repeat_penalty: Option<f64>,
    top_p: Option<f64>,
    context_previous_chapters: Option<u32>,
    threads: Option<u32>,
    threads_batch: Option<u32>,
    batch_size: Option<u32>,
    ubatch_size: Option<u32>,
    flash_attn: Option<String>,
    cache_type_k: Option<String>,
    cache_type_v: Option<String>,
}

fn clean_kv_cache_type(raw: &str) -> Option<String> {
    match raw.trim().to_lowercase().as_str() {
        "f16" => Some("f16".to_owned()),
        "q8_0" => Some("q8_0".to_owned()),
        "q4_0" => Some("q4_0".to_owned()),
        _ => None,
    }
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
    if let Some(v) = request.context_previous_chapters {
        settings.context_previous_chapters = Some(v.clamp(1, 20));
    }
    if let Some(v) = request.threads {
        settings.threads = if v == 0 { None } else { Some(v.min(64)) };
    }
    if let Some(v) = request.threads_batch {
        settings.threads_batch = if v == 0 { None } else { Some(v.min(64)) };
    }
    if let Some(v) = request.batch_size {
        settings.batch_size = if v == 0 { None } else { Some(v.clamp(32, 8192)) };
    }
    if let Some(v) = request.ubatch_size {
        settings.ubatch_size = if v == 0 { None } else { Some(v.clamp(32, 2048)) };
    }
    if let Some(mode) = request.flash_attn {
        let normalized = mode.trim().to_lowercase();
        settings.flash_attn = match normalized.as_str() {
            "on" | "off" | "auto" => Some(normalized),
            _ => return Err(ApiError::bad_request("flash attention 只接受 auto / on / off。")),
        };
    }
    if let Some(kind) = request.cache_type_k {
        let normalized = kind.trim().to_lowercase();
        settings.cache_type_k = if normalized.is_empty() || normalized == "auto" {
            None
        } else {
            Some(clean_kv_cache_type(&normalized).ok_or_else(|| {
                ApiError::bad_request("KV cache 型別只接受 auto / f16 / q8_0 / q4_0。")
            })?)
        };
    }
    if let Some(kind) = request.cache_type_v {
        let normalized = kind.trim().to_lowercase();
        settings.cache_type_v = if normalized.is_empty() || normalized == "auto" {
            None
        } else {
            Some(clean_kv_cache_type(&normalized).ok_or_else(|| {
                ApiError::bad_request("KV cache 型別只接受 auto / f16 / q8_0 / q4_0。")
            })?)
        };
    }
    persist_settings(&state, &settings).await?;
    *state.settings.lock().map_err(ApiError::internal)? = settings.clone();
    Ok(Json(json!({
        "ok": true,
        "settings": public_settings(&settings)
    })))
}

#[derive(Deserialize)]
struct UpdateApiSettings {
    enabled: Option<bool>,
    base_url: Option<String>,
    model: Option<String>,
    api_key: Option<String>,
    #[serde(default)]
    clear_key: bool,
}

async fn update_api_settings(
    State(state): State<AppState>,
    Json(request): Json<UpdateApiSettings>,
) -> Result<Json<Value>, ApiError> {
    let mut settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    let previous_base = settings.api_base_url.clone().unwrap_or_default();
    if let Some(enabled) = request.enabled {
        settings.api_enabled = Some(enabled);
    }
    if let Some(raw) = request.base_url {
        let trimmed = raw.trim();
        settings.api_base_url = if trimmed.is_empty() {
            None
        } else {
            Some(provider::validate_base_url(trimmed).map_err(ApiError::bad_request)?)
        };
    }
    if let Some(raw) = request.model {
        let trimmed = raw.trim();
        settings.api_model = if trimmed.is_empty() {
            None
        } else {
            Some(provider::validate_model_name(trimmed).map_err(ApiError::bad_request)?)
        };
    }
    let mut supplied_key = false;
    if request.clear_key {
        settings.api_key = None;
    } else if let Some(raw) = request.api_key {
        let key = provider::validate_api_key(&raw).map_err(ApiError::bad_request)?;
        if !key.is_empty() {
            settings.api_key = Some(key);
            supplied_key = true;
        }
    }
    let new_base = settings.api_base_url.as_deref().unwrap_or("");
    let base_host_changed = !previous_base.trim().is_empty()
        && !new_base.trim().is_empty()
        && !provider::same_origin(&previous_base, new_base);
    if base_host_changed && !request.clear_key && !supplied_key {
        if provider::requires_api_key(new_base) && settings.api_enabled.unwrap_or(false) {
            return Err(ApiError::bad_request(
                "已變更 API 端點主機，請一併填入新端點的 API Key（舊金鑰不會跨端點沿用）。",
            ));
        }
        settings.api_key = None;
    }
    provider::readiness(&settings).map_err(ApiError::bad_request)?;
    persist_settings(&state, &settings).await?;
    *state.settings.lock().map_err(ApiError::internal)? = settings.clone();
    Ok(Json(json!({
        "ok": true,
        "settings": public_settings(&settings)
    })))
}

#[derive(Deserialize)]
struct TestApiSettings {
    base_url: Option<String>,
    model: Option<String>,
    api_key: Option<String>,
}

fn resolve_draft_api_key(settings: &Settings, base: &str, raw_key: &str) -> Result<String, String> {
    let stored_base = settings.api_base_url.as_deref().unwrap_or("").trim().to_owned();
    let reuse_stored_key = !stored_base.is_empty() && provider::same_origin(&stored_base, base);
    let draft_key = provider::validate_api_key(raw_key)?;
    let key = if !draft_key.is_empty() {
        draft_key
    } else if reuse_stored_key {
        provider::clean_api_key(settings.api_key.as_deref().unwrap_or(""))
    } else {
        String::new()
    };
    if provider::requires_api_key(base) && key.is_empty() {
        let message = if !stored_base.is_empty() && !reuse_stored_key {
            "已變更 API 端點主機，請填入新端點的 API Key 後再連線（舊金鑰不會跨端點沿用）。"
        } else {
            "此 API 端點需要 API Key；請先在欄位填入金鑰再連線。"
        };
        return Err(message.to_owned());
    }
    Ok(key)
}

async fn test_api_settings(
    State(state): State<AppState>,
    Json(request): Json<TestApiSettings>,
) -> Result<Json<Value>, ApiError> {
    let settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    let raw_base = request.base_url.unwrap_or_default();
    let base = if raw_base.trim().is_empty() {
        settings.api_base_url.clone().unwrap_or_default()
    } else {
        raw_base
    };
    let base = provider::validate_base_url(&base).map_err(ApiError::bad_request)?;
    let raw_model = request.model.unwrap_or_default();
    let model = if raw_model.trim().is_empty() {
        settings.api_model.clone().unwrap_or_default()
    } else {
        raw_model
    };
    let model = provider::validate_model_name(&model).map_err(ApiError::bad_request)?;
    let key = resolve_draft_api_key(&settings, &base, request.api_key.as_deref().unwrap_or(""))
        .map_err(ApiError::bad_request)?;
    let (outcome, latency_ms) = provider::test_connection(&base, &key, &model)
        .await
        .map_err(ApiError::bad_request)?;
    let reply_text = outcome
        .text
        .trim()
        .replace(|ch: char| ch == '\n' || ch == '\r' || ch == '\t', " ");
    let reply = truncate_chars(&reply_text, 80);
    let response_model = if outcome.response_model.is_empty() {
        model
    } else {
        outcome.response_model
    };
    Ok(Json(json!({
        "ok": true,
        "latency_ms": latency_ms,
        "model": response_model,
        "reply": reply,
        "prompt_tokens": outcome.prompt_tokens,
        "completion_tokens": outcome.completion_tokens,
    })))
}

#[derive(Deserialize)]
struct FetchApiModels {
    base_url: Option<String>,
    api_key: Option<String>,
}

async fn fetch_api_models(
    State(state): State<AppState>,
    Json(request): Json<FetchApiModels>,
) -> Result<Json<Value>, ApiError> {
    let settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    let raw_base = request.base_url.unwrap_or_default();
    let base = if raw_base.trim().is_empty() {
        settings.api_base_url.clone().unwrap_or_default()
    } else {
        raw_base
    };
    let base = provider::validate_base_url(&base).map_err(ApiError::bad_request)?;
    let key = resolve_draft_api_key(&settings, &base, request.api_key.as_deref().unwrap_or(""))
        .map_err(ApiError::bad_request)?;
    let started = std::time::Instant::now();
    let models = provider::list_models(&base, &key)
        .await
        .map_err(ApiError::bad_request)?;
    let count = models.len();
    Ok(Json(json!({
        "ok": true,
        "models": models,
        "count": count,
        "host": provider::host_label(&base),
        "latency_ms": started.elapsed().as_millis() as u64,
    })))
}

/// 自訂 Skill 識別碼：只允許單一檔名（可含中文），不可有路徑分隔或 `..`。
fn is_custom_skill_id(id: &str) -> bool {
    !id.is_empty()
        && id.ends_with(".md")
        && !id.contains("..")
        && id
            .chars()
            .all(|ch| ch.is_alphanumeric() || matches!(ch, '.' | '_' | '-'))
}

/// 唯一的 llama-cli 推論入口：模型檢查、參數、逾時（300 秒）、輸出清理與 8GB 排隊鎖都在這裡。
fn is_dory2_model(path: &str) -> bool {
    FsPath::new(path)
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| {
            let lower = name.to_ascii_lowercase();
            lower.contains("dory2") || lower.contains("dory-2") || lower.contains("dory_2")
        })
        .unwrap_or(false)
}

async fn run_llama(
    state: &AppState,
    settings: &Settings,
    prompt: &str,
    n_predict: i32,
    temperature: f64,
    ctx_size: u32,
) -> Result<String, ApiError> {
    if provider::is_enabled(settings) {
        let _guard = state.inference.lock().await;
        let run_started = std::time::Instant::now();
        let outcome = provider::chat_completion(settings, prompt, n_predict, temperature)
            .await
            .map_err(ApiError::bad_request)?;
        let duration_ms = run_started.elapsed().as_millis() as u64;
        let seconds = (duration_ms as f64 / 1000.0).max(0.001);
        let prompt_tokens = outcome.prompt_tokens;
        let eval_tokens = outcome.completion_tokens;
        let mode_label = format!("外部 API · {}", outcome.response_model);
        if let Ok(mut slot) = state.engine_stats.lock() {
            *slot = Some(EngineStats {
                at: Some((now_millis() / 1000) as u64),
                label: "生成".to_owned(),
                mode: mode_label,
                prompt_tokens,
                prompt_tokens_per_sec: if prompt_tokens > 0 {
                    prompt_tokens as f64 / seconds
                } else {
                    0.0
                },
                eval_tokens,
                eval_tokens_per_sec: if eval_tokens > 0 {
                    eval_tokens as f64 / seconds
                } else {
                    0.0
                },
                duration_ms,
            });
        }
        let draft = clean_llama_output_against_prompt(&outcome.text, prompt);
        if draft.trim().is_empty() {
            return Err(ApiError::bad_request(
                "模型沒有輸出內容；請檢查外部 API 模型、配額與內容審查設定，或再試一次。",
            ));
        }
        return Ok(draft);
    }
    let model = clean_win_path(&settings.model_path.clone().ok_or_else(|| {
        ApiError::bad_request("尚未設定 GGUF 模型，請先到「模型與 API」頁面載入本機模型，或啟用外部 API。")
    })?);
    {
        let path = FsPath::new(&model);
        let meta = fs::metadata(path)
            .await
            .map_err(|error| ApiError::bad_request(format!("找不到模型檔案：{model}（{error}）")))?;
        if !meta.is_file() || meta.len() < 10_000_000 {
            return Err(ApiError::bad_request(format!(
                "模型檔案明顯不完整（目前僅 {:.1} MB，4B GGUF 應大於 2GB）：{}。請重新下載完整模型後再按「設定模型路徑」。",
                meta.len() as f64 / 1_000_000.0,
                model
            )));
        }
    }
    let dory2_model = is_dory2_model(&model);
    let mut llama_cli = clean_win_path(
        &settings
            .llama_cli_path
            .clone()
            .filter(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "llama-cli".to_owned()),
    );
    if dory2_model {
        let bundled = state
            .root
            .join("studio-data")
            .join("tools")
            .join("llama-dory")
            .join("llama-cli.exe");
        let default_cli = llama_cli.eq_ignore_ascii_case("llama-cli")
            || llama_cli.eq_ignore_ascii_case("llama-cli.exe")
            || !FsPath::new(&llama_cli).is_file();
        if default_cli && bundled.is_file() {
            llama_cli = bundled.to_string_lossy().to_string();
        }
    }
    let gpu_layers = settings.gpu_layers.unwrap_or(999);
    let ctx_size = ctx_size.clamp(2048, 32768);
    let temperature = temperature.clamp(0.05, 1.5);
    let repeat_penalty = settings.repeat_penalty.unwrap_or(1.1).clamp(0.8, 2.0);
    let top_p = settings.top_p.unwrap_or(0.92).clamp(0.1, 1.0);
    let n_predict = n_predict.clamp(64, 4096);

    // 8GB VRAM：一次只能跑一個 llama-cli，同時送出兩個請求會爆顯存。
    let _guard = state.inference.lock().await;

    static PROMPT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = PROMPT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let prompt_path = state
        .root
        .join(format!(".prompt-{}-{seq}.txt", now_millis()));
    fs::write(&prompt_path, prompt)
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
    // CPU＋GPU＋記憶體協同參數：只在 llama-cli 支援時才帶入，避免舊版 build 直接失敗。
    let mut engine_args: Vec<String> = Vec::new();
    let mut push_num = |flag: &str, value: Option<u32>, max: u32| {
        if let Some(value) = value.filter(|v| *v > 0) {
            engine_args.push(flag.to_owned());
            engine_args.push(value.min(max).to_string());
        }
    };
    if flags.threads {
        push_num("-t", settings.threads, 64);
        push_num("-tb", settings.threads_batch, 64);
    }
    if flags.batch {
        push_num("-b", settings.batch_size, 8192);
    }
    if flags.ubatch {
        push_num("-ub", settings.ubatch_size, 2048);
    }
    if flags.flash_attn {
        if let Some(mode) = settings.flash_attn.as_deref() {
            if matches!(mode, "auto" | "on" | "off") {
                engine_args.push("-fa".to_owned());
                engine_args.push(mode.to_owned());
            }
        }
    }
    if flags.cache_type {
        if let Some(kind) = settings.cache_type_k.as_deref().and_then(clean_kv_cache_type) {
            engine_args.push("-ctk".to_owned());
            engine_args.push(kind);
        }
        if let Some(kind) = settings.cache_type_v.as_deref().and_then(clean_kv_cache_type) {
            engine_args.push("-ctv".to_owned());
            engine_args.push(kind);
        }
    }
    if dory2_model {
        // 8GB VRAM：Dory2 預設多層迴圈在長提示下會超過 300 秒逾時，1 迴圈才跑得完。
        engine_args.push("--override-kv".to_owned());
        engine_args.push("dory2.num_loops=int:1".to_owned());
    }
    let mode_label = engine::engine_mode_label(gpu_layers);
    let run_started = std::time::Instant::now();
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
        for arg in &engine_args {
            cmd.arg(arg);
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
                "找不到 llama-cli（目前設定：{llama_cli}）。請安裝含 GPU 後端的 llama.cpp，將 llama-cli 加入啟動工作室時的 PATH 並重新啟動伺服器，或在「模型與 API」填入執行檔完整路徑。"
            ))
        } else if error.kind() == std::io::ErrorKind::TimedOut {
            ApiError::bad_request(error.to_string())
        } else {
            ApiError::internal(error)
        }
    })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let hint = if stderr.contains("unknown model architecture") {
            "目前使用的 llama-cli 不支援這顆模型的架構。若載入 Dory2，請改用工作室附帶的 Dory2 專用版（studio-data\\tools\\llama-dory\\llama-cli.exe），或改用其他 GGUF 模型。"
        } else if stderr.contains("failed to read key-value pairs")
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
    let stderr_text = String::from_utf8_lossy(&output.stderr);
    let (prompt_tokens, prompt_tps, eval_tokens, eval_tps) =
        engine::parse_llama_stats(&format!("{raw_stdout}\n{stderr_text}"));
    if let Ok(mut slot) = state.engine_stats.lock() {
        *slot = Some(EngineStats {
            at: Some((now_millis() / 1000) as u64),
            label: "生成".to_owned(),
            mode: mode_label,
            prompt_tokens,
            prompt_tokens_per_sec: prompt_tps,
            eval_tokens,
            eval_tokens_per_sec: eval_tps,
            duration_ms: run_started.elapsed().as_millis() as u64,
        });
    }
    let draft = clean_llama_output_against_prompt(&raw_stdout, prompt);
    if draft.is_empty() {
        if raw_stdout.contains("[Start thinking]")
            || raw_stdout.contains("<think>")
            || raw_stdout.trim_start().starts_with("Thinking Process:")
        {
            return Err(ApiError::bad_request(
                "模型把 token 預算花在思考過程（Thinking Process），尚未輸出正文。請提高「目標字數」、改用非推理型 4B 模型，或更新 llama-cli 以支援關閉推理模式。",
            ));
        }
        return Err(ApiError::bad_request(
            "模型沒有輸出內容；請檢查模型格式、ctx-size 與推論參數，或再試一次。",
        ));
    }
    Ok(draft)
}

async fn generate(
    State(state): State<AppState>,
    Json(request): Json<GenerateRequest>,
) -> Result<Json<Value>, ApiError> {
    let settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    let team = read_team(&state.root).await;
    let skill_id = request.skill.as_deref().unwrap_or("chapter");
    let skill = match skill_id {
        "chapter" | "outline" | "dialogue" | "review" | "revision" | "proofread" => {
            skill_instruction(skill_id).to_owned()
        }
        custom_id if is_custom_skill_id(custom_id) => {
            fs::read_to_string(state.root.join("skills").join(custom_id))
                .await
                .map_err(|error| ApiError::bad_request(format!("無法讀取自訂 Skill：{error}")))?
        }
        _ => return Err(ApiError::bad_request("指定的 Skill 不存在或識別碼無效。")),
    };
    // 職務權限：有帶 role 時，必須具備對應 task 的權限才可執行。
    let task = {
        let raw = request
            .task
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| task_for_skill(skill_id).to_owned());
        canonical_permission(&raw)
            .map(str::to_owned)
            .unwrap_or(raw)
    };
    // 未指定角色時，依 Skill 套用預設職務（大綱→總編、審稿／校對→毒舌責編、其餘→主筆）；
    // 一律經過權限檢查，誰都不能繞過職務限制。
    let role_id = request
        .role
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| role_for_skill(skill_id))
        .to_owned();
    let member = find_member(&team, &role_id)
        .cloned()
        .ok_or_else(|| ApiError::bad_request(format!("找不到職務角色：{role_id}")))?;
    if !member.permissions.iter().any(|item| item == &task) {
        return Err(ApiError::bad_request(format!(
            "權限不足：{}（{}・{}）無權執行「{}」。請切換對應職務的 Skill，或到「工作室編制」調整職務權限。",
            member.name,
            member.department,
            member.title,
            task_label(&task)
        )));
    }
    let role_member: Option<TeamMember> = Some(member);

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
        .or(role_member.as_ref().map(|member| member.temperature))
        .or(settings.temperature)
        .unwrap_or(0.8)
        .clamp(0.1, 1.5);
    let repeat_penalty = request
        .repeat_penalty
        .or(settings.repeat_penalty)
        .unwrap_or(1.1)
        .clamp(0.8, 2.0);
    let top_p = request.top_p.or(settings.top_p).unwrap_or(0.92).clamp(0.1, 1.0);

    let (bible_limit, context_limit, skill_limit) = prompt_budget(ctx_size);
    let bible = read_bible(&state.book_root()).await;
    // Keep prompt compact for 8GB VRAM local models and strip any historical CLI noise.
    let cleaned_context = clean_llama_output(&safe_context);
    let context_clean = if matches!(task.as_str(), "draft" | "dialogue" | "revise" | "proofread") {
        sanitize_bible_for_prompt(&strip_persona_leak(&cleaned_context, &[]))
    } else {
        cleaned_context.clone()
    };
    let context_trimmed = strip_placeholder_dialogue(&char_slice_tail(
        context_clean.trim(),
        context_limit,
    ));
    let (lang_label, lang_rule) = language_spec(request.language.as_deref());

    // 若帶了 chapter_id，自動注入三級大綱（所屬卷綱＋章綱＋已拍板走向＋場景細綱），主筆不必靠猜。
    let outline_text = match request
        .chapter_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
    {
        Some(chapter_id) => outline_block(&read_outline(&state.book_root()).await, chapter_id),
        None => String::new(),
    };
    let outline_trimmed = truncate_chars(outline_text.trim(), (bible_limit / 2).max(400));
    let auto_brief = request.brief.trim().is_empty();
    if auto_brief && outline_trimmed.trim().is_empty() {
        return Err(ApiError::bad_request(
            "請先輸入本次創作的核心構想，或先到「三級大綱」填好本章章綱。",
        ));
    }
    let brief_text = if auto_brief {
        "請依本章三級大綱與已拍板走向撰寫本節場景；依序完成標記為 [ ] 的場景細綱，[x] 代表前文已寫過的拍，只供銜接、不要重寫。".to_owned()
    } else {
        request.brief.trim().to_owned()
    };
    let role_text = role_member.as_ref().map(role_block).unwrap_or_default();
    let skill_text = truncate_chars(skill.trim(), skill_limit);
    let lore = if bible.trim().is_empty() {
        LoreInjection {
            text: "（尚未設定；請遵守既有內容與使用者指示）".to_owned(),
            ..Default::default()
        }
    } else {
        let lore_scan = format!(
            "{}\n{}\n{}\n{}",
            request.title.trim(),
            request.brief.trim(),
            outline_trimmed.as_str(),
            char_slice_tail(cleaned_context.trim(), 1200)
        );
        inject_bible_lore(bible.trim(), &lore_scan, bible_limit)
    };
    let bible_block = lore.text.clone();
    let retrieval_scan = format!(
        "{}\n{}\n{}\n{}",
        request.title.trim(),
        brief_text.as_str(),
        outline_trimmed.as_str(),
        char_slice_tail(cleaned_context.trim(), 1200)
    );
    let retrieval = rag::retrieve_for(
        &state,
        &settings,
        &retrieval_scan,
        rag::prompt_retrieval_budget(ctx_size),
    )
    .await;

    let mut prompt = String::new();
    prompt.push_str(
        "請依下列規格直接產出交付內容；你可以用員工的內在工作人格思考，但只輸出故事正文：不要自稱員工、不要扮演員工對讀者說話，也不要輸出問候、口頭禪、內心話或與交付內容無關的旁白。不要解釋、不要 Markdown 圍欄、不要重複指令。\n",
    );
    prompt.push_str(&format!("{lang_rule}\n[輸出語言]{lang_label}\n"));
    if !role_text.is_empty() {
        prompt.push_str(&format!("{role_text}\n"));
    }
    prompt.push_str(&format!("[內容分級]{rating}\n[任務指示]\n{skill_text}\n"));
    prompt.push_str(&format!(
        "[章節]{}\n[階段]{stage}\n[目標字數]約{target_len}字（可略少但要完整）\n",
        request.title.trim()
    ));
    prompt.push_str(&format!("[故事聖經／不可違背]\n{}\n", bible_block.trim()));
    if !outline_trimmed.is_empty() {
        prompt.push_str(&format!(
            "[本章三級大綱／必須遵守]\n{}\n",
            outline_trimmed.trim()
        ));
        if matches!(task.as_str(), "draft" | "dialogue") {
            prompt.push_str(
                "大綱使用規則：採用「已拍板劇情走向」；依序完成 [ ] 待寫的場景細綱，[x] 已完成的拍只供銜接、不要重寫；卷綱是本卷的長線方向，不可提前透支卷尾高潮。\n",
            );
        }
    }
    if !retrieval.block.trim().is_empty() {
        prompt.push_str(retrieval.block.trim_end());
        prompt.push('\n');
    }
    prompt.push_str(&format!(
        "[本次指示]\n{}\n[前文／草稿（僅供銜接，嚴禁重複輸出）]\n{}\n",
        brief_text,
        context_trimmed.trim()
    ));
    prompt.push_str(&format!(
        "再次提醒：只輸出「{lang_label}」的新內容，從前文最後一句之後直接續寫；不要重複前文、不要輸出任何思考過程、英文分析、員工自白、口頭禪或對指令的解說。\n[輸出]\n"
    ));

    let mut draft = run_llama(&state, &settings, &prompt, n_predict, temperature, ctx_size).await?;
    draft = strip_repeated_context(&draft, &safe_context);
    draft = strip_placeholder_dialogue(&draft);
    if matches!(task.as_str(), "draft" | "dialogue" | "revise" | "proofread") {
        let leak_phrases = persona_leak_phrases(role_member.as_ref());
        draft = strip_persona_leak(&draft, &leak_phrases);
        if draft.trim().is_empty() {
            return Err(ApiError::bad_request(
                "模型只輸出了員工角色扮演台詞或提示佔位字（已由防外洩守門員攔截），請再生成一次。",
            ));
        }
    }
    let mut meta = json!({
        "n_predict": n_predict,
        "ctx_size": ctx_size,
        "temperature": temperature,
        "repeat_penalty": repeat_penalty,
        "top_p": top_p,
        "language": lang_label,
        "role": role_member.as_ref().map(|member| member.id.clone()),
        "role_name": role_member.as_ref().map(|member| format!("{}・{}", member.title, member.name)),
        "task": task,
        "outline_injected": !outline_trimmed.is_empty(),
        "auto_brief": auto_brief,
        "lore_keyword_mode": lore.keyword_mode,
        "lore_focus": lore.matched,
        "lore_omitted": lore.omitted,
    });
    if let (Some(target), Value::Object(extra)) = (meta.as_object_mut(), retrieval.meta()) {
        target.extend(extra);
    }
    Ok(Json(json!({
        "draft": draft,
        "meta": meta,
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
    *state.rag_index.lock().await = None;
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
    let stem = canonical
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("Obsidian 筆記");
    let (title, content) = rag::note_to_chapter(&content, stem);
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

/// 找出 YAML frontmatter 內文（第一個 `---` 行與結尾 `---` 行之間）的位元組範圍。
fn frontmatter_range(content: &str) -> Option<(usize, usize)> {
    let bom = if content.starts_with('\u{feff}') { 3 } else { 0 };
    let after_bom = &content[bom..];
    let first_nl = after_bom.find('\n')?;
    if after_bom[..first_nl].trim_end_matches('\r').trim() != "---" {
        return None;
    }
    let start = bom + first_nl + 1;
    let mut offset = start;
    for line in content[start..].split_inclusive('\n') {
        let text = line.trim_end_matches(['\r', '\n']).trim();
        if text == "---" || text == "..." {
            return Some((start, offset));
        }
        offset += line.len();
    }
    None
}

fn yaml_unquote(value: &str) -> String {
    let value = value.trim();
    if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        let inner = &value[1..value.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(ch);
            }
        }
        return out;
    }
    if value.len() >= 2 && value.starts_with('\'') && value.ends_with('\'') {
        return value[1..value.len() - 1].replace("''", "'");
    }
    value.to_owned()
}

/// 解析 SKILL.md 的 YAML frontmatter：回傳（名稱、描述、installed_from）。
/// 支援單行純量、引號字串、`|` / `>` 區塊純量（含縮排續行）。
fn parse_skill_meta(content: &str) -> (Option<String>, Option<String>, Option<String>) {
    let mut name: Option<String> = None;
    let mut description: Option<String> = None;
    let mut installed_from: Option<String> = None;
    let Some((start, end)) = frontmatter_range(content) else {
        return (name, description, installed_from);
    };
    let lines: Vec<&str> = content[start..end].lines().collect();
    let mut index = 0usize;
    while index < lines.len() {
        let line = lines[index].trim_end_matches('\r');
        index += 1;
        if line.trim().is_empty() || line.starts_with(' ') || line.starts_with('\t') {
            continue;
        }
        let Some((key, raw)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        if !matches!(key.as_str(), "name" | "description" | "installed_from") {
            continue;
        }
        let raw_trim = raw.trim();
        let value = if raw_trim.starts_with('|') || raw_trim.starts_with('>') {
            let folded = raw_trim.starts_with('>');
            let mut parts: Vec<String> = Vec::new();
            while index < lines.len() {
                let next = lines[index].trim_end_matches('\r');
                if next.trim().is_empty() {
                    parts.push(String::new());
                    index += 1;
                    continue;
                }
                let indented = next.starts_with(' ') || next.starts_with('\t');
                if !indented {
                    break;
                }
                parts.push(next.trim().to_owned());
                index += 1;
            }
            while parts.last().is_some_and(|part| part.is_empty()) {
                parts.pop();
            }
            if folded {
                let mut out = String::new();
                for part in parts {
                    if part.is_empty() {
                        out.push('\n');
                    } else {
                        if !out.is_empty() && !out.ends_with('\n') {
                            out.push(' ');
                        }
                        out.push_str(&part);
                    }
                }
                out
            } else {
                parts.join("\n")
            }
        } else {
            let mut pieces = vec![raw_trim.to_owned()];
            while index < lines.len() {
                let next = lines[index].trim_end_matches('\r');
                if next.trim().is_empty() || !(next.starts_with(' ') || next.starts_with('\t')) {
                    break;
                }
                pieces.push(next.trim().to_owned());
                index += 1;
            }
            yaml_unquote(&pieces.join(" "))
        };
        let value = value.trim().to_owned();
        if value.is_empty() {
            continue;
        }
        match key.as_str() {
            "name" => name = Some(value),
            "description" => description = Some(value),
            _ => installed_from = Some(value),
        }
    }
    (name, description, installed_from)
}

/// 在 frontmatter 結尾前插入一個欄位；沒有 frontmatter 時自動建立。
fn add_frontmatter_field(content: &str, key: &str, value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    let line = format!("{key}: \"{escaped}\"\n");
    if let Some((_, end)) = frontmatter_range(content) {
        let mut out = String::with_capacity(content.len() + line.len() + 1);
        out.push_str(&content[..end]);
        if !out.ends_with('\n') {
            out.push('\n');
        }
        out.push_str(&line);
        out.push_str(&content[end..]);
        out
    } else {
        let body = content.strip_prefix('\u{feff}').unwrap_or(content);
        format!("---\n{line}---\n\n{body}")
    }
}

fn sanitize_slug_part(value: &str) -> String {
    let mut out = String::new();
    let mut pending_sep = false;
    for ch in value.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            if pending_sep && !out.is_empty() && !out.ends_with('-') {
                out.push('-');
            }
            pending_sep = false;
            out.extend(ch.to_lowercase());
        } else if ch == '-' || ch == '.' {
            if !out.is_empty() && !out.ends_with('-') {
                out.push(ch);
            }
            pending_sep = false;
        } else {
            pending_sep = true;
        }
    }
    out.trim_matches(|ch| ch == '-' || ch == '.').to_owned()
}

async fn read_skill_head(path: &FsPath, limit: u64) -> Result<String, ApiError> {
    let file = fs::File::open(path).await.map_err(ApiError::internal)?;
    let mut bytes = Vec::new();
    file.take(limit)
        .read_to_end(&mut bytes)
        .await
        .map_err(ApiError::internal)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

async fn skills(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    let directory = state.root.join("skills");
    fs::create_dir_all(&directory)
        .await
        .map_err(ApiError::internal)?;
    let mut entries = fs::read_dir(&directory).await.map_err(ApiError::internal)?;
    let mut custom = Vec::new();
    while let Some(entry) = entries.next_entry().await.map_err(ApiError::internal)? {
        let path = entry.path();
        if !path.extension().is_some_and(|ext| ext == "md") {
            continue;
        }
        if !entry
            .file_type()
            .await
            .map_err(ApiError::internal)?
            .is_file()
        {
            continue;
        }
        let id = entry.file_name().to_string_lossy().into_owned();
        let content = read_skill_head(&path, 400_000).await?;
        let (name, description, installed_from) = parse_skill_meta(&content);
        let title = name
            .map(|value| truncate_chars(&one_line(&value), 80))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| id.trim_end_matches(".md").to_owned());
        let desc = description
            .map(|value| truncate_chars(&one_line(&value), 240))
            .unwrap_or_default();
        custom.push(json!({
            "id": id,
            "name": title,
            "description": desc,
            "custom": true,
            "installed": installed_from.is_some(),
            "installed_from": installed_from,
            "size": content.len(),
        }));
    }
    custom.sort_by(|left, right| {
        let key = |value: &Value| {
            value
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_lowercase()
        };
        key(left)
            .cmp(&key(right))
            .then_with(|| left["id"].as_str().cmp(&right["id"].as_str()))
    });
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

/// 掃描 `studio-data/skills/**/SKILL.md`（略過 `_archived`、點開頭目錄與建置目錄），
/// 把每個技能安裝成頂層 `<slug>.md`（含 `installed_from` 來源標記）；已存在者不覆蓋。
pub(crate) async fn install_skills(State(state): State<AppState>) -> Result<Json<Value>, ApiError> {
    const MAX_DEPTH: usize = 5;
    const MAX_BYTES: u64 = 400_000;
    const SKIP_DIRS: &[&str] = &["node_modules", "target", "dist", "build", "__pycache__"];
    let directory = state.root.join("skills");
    fs::create_dir_all(&directory)
        .await
        .map_err(ApiError::internal)?;
    let mut stack: Vec<(PathBuf, usize)> = vec![(directory.clone(), 0)];
    let mut found: Vec<PathBuf> = Vec::new();
    while let Some((dir, depth)) = stack.pop() {
        let mut entries = fs::read_dir(&dir).await.map_err(ApiError::internal)?;
        let mut child_dirs: Vec<PathBuf> = Vec::new();
        while let Some(entry) = entries.next_entry().await.map_err(ApiError::internal)? {
            let path = entry.path();
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let file_type = entry.file_type().await.map_err(ApiError::internal)?;
            if file_type.is_dir() {
                if depth >= MAX_DEPTH
                    || file_name.starts_with('.')
                    || file_name.starts_with('_')
                    || SKIP_DIRS.contains(&file_name.as_str())
                {
                    continue;
                }
                child_dirs.push(path);
            } else if file_type.is_file() && file_name.eq_ignore_ascii_case("SKILL.md") {
                found.push(path);
            }
        }
        child_dirs.sort();
        child_dirs.reverse();
        for child in child_dirs {
            stack.push((child, depth + 1));
        }
    }
    found.sort();
    let mut installed = 0u32;
    let mut skipped = 0u32;
    let mut items: Vec<Value> = Vec::new();
    for (index, path) in found.iter().enumerate() {
        let rel = path.strip_prefix(&directory).unwrap_or(path);
        let mut parts: Vec<String> = Vec::new();
        if let Some(parent) = rel.parent() {
            for component in parent.components() {
                if let Component::Normal(part) = component {
                    let text = part.to_string_lossy().into_owned();
                    if text.eq_ignore_ascii_case("skills") {
                        continue;
                    }
                    let cleaned = sanitize_slug_part(&text);
                    if !cleaned.is_empty() {
                        parts.push(cleaned);
                    }
                }
            }
        }
        let mut slug = parts.join("__");
        if slug.is_empty() {
            slug = format!("skill-{}", index + 1);
        }
        let id = format!("{slug}.md");
        let from = rel.to_string_lossy().replace('\\', "/");
        let dest = directory.join(&id);
        let existed = fs::metadata(&dest).await.is_ok();
        let content = read_skill_head(path, MAX_BYTES).await?;
        let (name, _, _) = parse_skill_meta(&content);
        let title = name
            .map(|value| truncate_chars(&one_line(&value), 80))
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| slug.replace("__", " / "));
        if existed {
            skipped += 1;
        } else {
            let with_meta = add_frontmatter_field(&content, "installed_from", &from);
            fs::write(&dest, with_meta)
                .await
                .map_err(ApiError::internal)?;
            installed += 1;
        }
        items.push(json!({
            "id": id,
            "name": title,
            "from": from,
            "installed": !existed,
        }));
    }
    Ok(Json(json!({
        "ok": true,
        "scanned": found.len(),
        "installed": installed,
        "skipped": skipped,
        "skills": items,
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

#[derive(Debug)]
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
    fn public_settings_redacts_api_key_and_reports_readiness() {
        let mut settings = Settings::default();
        settings.api_enabled = Some(true);
        settings.api_base_url = Some("https://api.openai.com/v1".to_owned());
        settings.api_model = Some("gpt-4o-mini".to_owned());
        settings.api_key = Some("sk-super-secret-12345".to_owned());
        let stored = serde_json::to_value(&settings).unwrap();
        assert_eq!(stored["api_key"], json!("sk-super-secret-12345"));

        let value = public_settings(&settings);
        assert!(value.get("api_key").is_none());
        assert!(!value.to_string().contains("sk-super-secret-12345"));
        assert_eq!(value["api_key_set"], json!(true));
        assert_eq!(value["api_key_hint"], json!("sk-…2345"));
        assert_eq!(value["api_ready"], json!(true));
        assert_eq!(value["api_host"], json!("api.openai.com"));

        settings.api_key = None;
        let value = public_settings(&settings);
        assert_eq!(value["api_key_set"], json!(false));
        assert_eq!(value["api_ready"], json!(false));
        assert!(value["api_ready_error"]
            .as_str()
            .unwrap()
            .contains("API Key"));
    }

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
    fn drops_unmarked_thinking_process_prefix() {
        let raw = "Thinking Process:\n\n1. **Analyze the Request:** write a rainy street scene.\n2. Still thinking...";
        assert_eq!(clean_llama_output(raw), "");
    }

    #[test]
    fn disables_reasoning_mode_when_cli_supports_it() {
        let help = "  --single-turn\n  --no-display-prompt\n  -rea,  --reasoning [on|off|auto] (default: auto)\n  --reasoning-budget N\n";
        let flags = llama_flags_from_help(help);
        assert!(flags.extra.contains(&"--single-turn".to_owned()));
        assert!(flags.extra.contains(&"--no-display-prompt".to_owned()));
        let rea_at = flags.extra.iter().position(|arg| arg == "-rea").expect("-rea flag");
        assert_eq!(flags.extra[rea_at + 1], "off");
        assert!(!flags.extra.contains(&"--reasoning-budget".to_owned()));
    }

    #[test]
    fn falls_back_to_reasoning_budget_for_older_cli() {
        let help = "  -no-cnv\n  --reasoning-budget N  token budget for thinking (default: -1)\n";
        let flags = llama_flags_from_help(help);
        assert!(flags.extra.contains(&"-no-cnv".to_owned()));
        let budget_at = flags
            .extra
            .iter()
            .position(|arg| arg == "--reasoning-budget")
            .expect("budget flag");
        assert_eq!(flags.extra[budget_at + 1], "0");
    }

    #[test]
    fn strips_truncated_prompt_echo_directly_followed_by_answer() {
        let raw = "Loading model...\n\nbuild : b13709\navailable commands:\n  /exit stop\n\n\n> 你是紙鳶工作室的專業審稿團隊成員。\n【語言強制規定】…\n[輸出語言]繁體中文\n[職務角色] 月縞澪・毒舌責編 ... (truncated)\n{\n\"verdict\": \"revise\"\n}\n\n[ Prompt: 725.6 t/s | Generation: 28.5 t/s ]\n\nExiting...";
        assert_eq!(clean_llama_output(raw), "{\n\"verdict\": \"revise\"\n}");
    }

    #[test]
    fn strips_full_prompt_echo_when_prompt_lines_known() {
        let prompt = "第一行\n第二行\n\n第四行";
        let raw = "Loading model...\n\navailable commands:\n  /exit stop\n\n> 第一行\n第二行\n\n第四行\n{\n\"ok\": true\n}\n\nExiting...";
        assert_eq!(
            clean_llama_output_against_prompt(raw, prompt),
            "{\n\"ok\": true\n}"
        );
    }

    #[test]
    fn preserves_plain_story_text() {
        let raw = "晨光穿過窗簾。\n\n他站起身。";
        assert_eq!(clean_llama_output(raw), "晨光穿過窗簾。\n\n他站起身。");
    }

    #[test]
    fn strips_repeated_draft_before_continuation() {
        let context = "【本章目前已寫草稿】：\n北境的風像利刃。\n\n「伏擊。」";
        let draft = "北境的風像利刃。\n\n伏擊。灰潮的前鋒從兩翼湧來。\n\n薇蕾塔拔劍。";
        assert_eq!(
            strip_repeated_context(draft, context),
            "灰潮的前鋒從兩翼湧來。\n\n薇蕾塔拔劍。"
        );
    }

    #[test]
    fn role_block_uses_controlled_roleplay_and_masks_catchphrases() {
        let writer = default_team()
            .into_iter()
            .find(|member| member.id == "lead_writer")
            .expect("lead_writer default");
        let block = role_block(&writer);
        assert!(block.contains("[職務規範／受控員工角色扮演]"));
        assert!(block.contains("本職務為紙鳶工作室主筆（創作部）"));
        assert!(block.contains("[內在工作人格"));
        assert!(block.contains("人格特質"));
        assert!(block.contains("寫作／審稿文風"));
        assert!(block.contains("說話風格"));
        assert!(block.contains("句長有節奏"));
        assert!(!block.contains("口頭禪略"));
        assert!(!block.contains("讓我再寫一句就好"));
        assert!(block.contains("[交付檢核表]"));
        assert!(!block.starts_with("你是"));
    }

    #[test]
    fn legacy_permissions_are_normalized_to_current_schema() {
        let legacy = vec![
            "outline".to_owned(),
            "plot_options".to_owned(),
            "hook_review".to_owned(),
            "write_scene".to_owned(),
            "revise".to_owned(),
            "review".to_owned(),
            "recheck".to_owned(),
            "proofread".to_owned(),
        ];
        assert_eq!(
            normalize_permissions(&legacy),
            vec![
                "outline",
                "plot",
                "hook_review",
                "draft",
                "dialogue",
                "revise",
                "review",
                "proofread",
            ]
        );
        assert_eq!(canonical_permission("write_scene"), Some("draft"));
        assert_eq!(canonical_permission("dialogue"), Some("dialogue"));
        assert_eq!(canonical_permission("unknown"), None);
    }

    #[test]
    fn skill_task_mapping_matches_frontend_schema() {
        assert_eq!(task_for_skill("chapter"), "draft");
        assert_eq!(task_for_skill("dialogue"), "dialogue");
        assert_eq!(task_for_skill("outline"), "outline");
        assert_eq!(task_for_skill("review"), "review");
        assert_eq!(task_for_skill("revision"), "revise");
        assert_eq!(task_for_skill("proofread"), "proofread");
        assert_eq!(task_label("draft"), "撰寫正文");
        assert_eq!(task_label("dialogue"), "對話強化");
    }

    #[test]
    fn masks_quoted_catchphrases_before_prompt_injection() {
        let masked = mask_catchphrases("直率、帶點撒嬌，常說「斷在這裡？我會睡不著」。");
        assert_eq!(masked, "直率、帶點撒嬌。");
        assert!(!masked.contains("口頭禪略"));
        assert!(!masked.contains("斷在這裡"));
        assert_eq!(
            mask_catchphrases("句長有節奏，畫面感強，常低聲自語「讓我再寫一句就好」。"),
            "句長有節奏，畫面感強。"
        );
        assert_eq!(
            mask_catchphrases("口語化、帶情緒，常說「這裡我心跳漏一拍」或「這段我滑過去了」。"),
            "口語化、帶情緒。"
        );
        assert_eq!(mask_catchphrases("冷靜、結果導向。"), "冷靜、結果導向。");
    }

    #[test]
    fn extracts_quoted_catchphrases_from_employee_persona() {
        let mut writer = default_team()
            .into_iter()
            .find(|member| member.id == "lead_writer")
            .expect("lead_writer default");
        writer.style = "畫面派，常說「先讓場景呼吸」。".to_owned();
        writer.voice = "句長有節奏，常低聲自語「讓我再寫一句就好」。".to_owned();
        let phrases = persona_leak_phrases(Some(&writer));
        assert_eq!(
            phrases,
            vec![
                "先讓場景呼吸".to_owned(),
                "讓我再寫一句就好".to_owned()
            ]
        );
        assert!(persona_leak_phrases(None).is_empty());
    }

    #[test]
    fn strips_catchphrase_sentences_and_keeps_real_prose() {
        let phrases = vec!["讓我再寫一句就好".to_owned()];
        let standalone = "「讓我再寫一句就好。」\n\n又是這片荒蕪的南坡嗎？";
        assert_eq!(strip_persona_leak(standalone, &phrases), "又是這片荒蕪的南坡嗎？");
        let wrapped = "林安抬眼打量四周，眉頭深鎖。\n\n他輕聲自語了一句：「讓我再寫一句就好。」";
        assert_eq!(strip_persona_leak(wrapped, &phrases), "林安抬眼打量四周，眉頭深鎖。");
        let mixed = "他握緊門把。他低聲說：「讓我再寫一句就好。」走廊的燈熄滅了。";
        assert_eq!(strip_persona_leak(mixed, &phrases), "他握緊門把。走廊的燈熄滅了。");
        assert_eq!(strip_persona_leak("走廊的燈熄滅了。", &phrases), "走廊的燈熄滅了。");
    }

    #[test]
    fn strips_prompt_placeholder_and_template_leaks_from_output() {
        let leaked = "蕾娜塔沒有回答，只是輕聲自語：「口頭禪略。」\n\n海浪拍上船殼。";
        assert_eq!(strip_persona_leak(leaked, &[]), "海浪拍上船殼。");
        let template = "櫻桃歪著頭。\n- 說話習慣 / 口頭禪：\n她跳上甲板。";
        assert_eq!(strip_persona_leak(template, &[]), "櫻桃歪著頭。\n她跳上甲板。");
    }

    #[test]
    fn bible_template_placeholders_are_not_injected() {
        let bible = "# 故事聖經\n\n## 世界觀\n- 魔法有代價。\n\n## 角色卡\n- 姓名 / 年齡：蕾娜塔 / 60 歲\n- 外在目標：魔法師\n- 說話習慣 / 口頭禪：\n- 絕對不會做的事：\n\n## 角色卡\n- 姓名 / 年齡：\n- 外在目標：\n- 內在缺口：\n- 說話習慣 / 口頭禪：（依人格特質補一句，讓對話一聽就知道是他）\n- 絕對不會做的事：（補一項角色底線，防止 OOC）\n";
        let lore = inject_bible_lore(bible, "蕾娜塔", 1800);
        assert!(lore.text.contains("蕾娜塔 / 60 歲"));
        assert!(lore.text.contains("魔法有代價"));
        assert!(!lore.text.contains("說話習慣 / 口頭禪"));
        assert!(!lore.text.contains("依人格特質補一句"));
        assert!(!lore.text.contains("補一項角色底線"));
        assert!(!lore.text.contains("絕對不會做的事"));
    }

    #[test]
    fn context_bible_sanitizer_drops_blank_template_fields_without_marker() {
        let context = "# 設定\n\n## 世界觀｜異世界\n- 世界規則：魔法有代價。\n\n## 角色卡\n- 姓名 / 年齡：蕾娜塔 / 60 歲\n- 說話習慣 / 口頭禪：\n- 絕對不會做的事：\n\n## 角色卡\n- 姓名 / 年齡：\n- 外在目標：\n- 說話習慣 / 口頭禪：（依人格特質補一句，讓對話一聽就知道是他）\n";
        let cleaned = sanitize_bible_for_prompt(context);
        assert!(cleaned.contains("蕾娜塔 / 60 歲"));
        assert!(cleaned.contains("魔法有代價"));
        assert!(!cleaned.contains("說話習慣 / 口頭禪"));
        assert!(!cleaned.contains("絕對不會做的事："));
        assert!(!cleaned.contains("姓名 / 年齡：\n"));
        assert!(!cleaned.contains("依人格特質補一句"));
    }

    #[test]
    fn previous_context_skips_bible_like_chapter() {
        let make = |id: &str, title: &str, body: &str| Chapter {
            id: id.to_owned(),
            title: title.to_owned(),
            content: body.to_owned(),
            words: body.chars().count(),
            updated: Some(1),
            status: "draft".to_owned(),
            order: None,
            pov: String::new(),
            scene_time: String::new(),
            location: String::new(),
            notes: String::new(),
        };
        let bible_chapter = make(
            "setting",
            "設定",
            "# 設定\n\n故事聖經\n\n簡介: 冒險故事\n\n## 世界觀｜異世界\n- 世界規則。\n\n## 故事基調｜搞笑\n- 輕鬆。\n\n## 主角卡｜山田太郎\n- 外在目標：保護夥伴。\n\n## 推進模式｜探索冒險\n- 推進單元。\n\n## 商業章節規格\n- 每章 1,500–2,500 字\n\n## 文風與禁忌\n- 不要 OOC\n\n## 角色卡\n- 說話習慣 / 口頭禪：\n",
        );
        let chapters = vec![
            make("c1", "第一章", "# 第一章\n\n第一章正文尾句。"),
            bible_chapter,
            make("c3", "第二話", "# 第二話\n\n第二話正文。"),
        ];
        let (context, titles) = format_previous_context(&chapters, "c3", 3, 500);
        assert_eq!(titles, vec!["第一章".to_owned()]);
        assert!(context.contains("第一章正文尾句"));
        assert!(!context.contains("說話習慣 / 口頭禪"));
        assert!(!context.contains("設定"));
    }

    #[test]
    fn detects_legacy_bible_chapter_without_logline_heading() {
        let legacy = "# 設定\n\n故事聖經\n\n簡介:\n冒險。\n\n## 世界觀｜異世界\n- 世界規則\n\n## 故事基調｜搞笑\n- 輕鬆\n\n## 推進模式｜探索冒險（成長冒險）\n- 推進單元\n\n## 商業章節規格\n- 每章 1,500 字\n\n## 文風與禁忌\n- 不要說教\n\n## 角色卡\n- 姓名 / 年齡：蕾娜塔\n";
        assert!(looks_like_bible(legacy));
        let normal = "# 第一章\n\n主角看著牆上的地圖。\n\n## 世界觀\n這只是角色口中所說的一段傳聞。\n\n故事繼續推進。";
        assert!(!looks_like_bible(normal));
    }

    #[test]
    fn neutralizes_roleplay_prefix_in_duty_prompt() {
        assert_eq!(
            neutralize_duty_prompt("你是紙鳶工作室主筆（創作部），只寫正文。"),
            "本職務為紙鳶工作室主筆（創作部），只寫正文。"
        );
        assert_eq!(
            neutralize_duty_prompt("你是校稿專員，只檢查錯字。"),
            "本職務範圍：校稿專員，只檢查錯字。"
        );
    }

    #[test]
    fn previous_context_takes_ordered_tails_before_current_chapter() {
        let make = |id: &str, title: &str, body: &str| Chapter {
            id: id.to_owned(),
            title: title.to_owned(),
            content: format!("# {title}\n\n{body}"),
            words: body.chars().count(),
            updated: Some(1),
            status: "draft".to_owned(),
            order: None,
            pov: String::new(),
            scene_time: String::new(),
            location: String::new(),
            notes: String::new(),
        };
        let chapters = vec![
            make("c1", "第一章", "第一章的前文內容。"),
            make("c2", "第二章", &format!("第二章開頭。{}", "中間段落。".repeat(40))),
            make("c3", "第三章", &format!("第三章開頭。{}", "尾聲內容。".repeat(40))),
            make("c4", "第四章", "本章正文。"),
        ];
        let (context, titles) = format_previous_context(&chapters, "c4", 2, 240);
        assert_eq!(titles, vec!["第二章".to_owned(), "第三章".to_owned()]);
        assert!(context.contains("〈第二章〉尾段"));
        assert!(context.contains("〈第三章〉尾段"));
        assert!(context.contains("尾聲內容。"));
        assert!(!context.contains("第一章的前文內容"));
        assert!(!context.contains("本章正文"));
        assert!(context.chars().count() < 500);

        let (first_context, first_titles) = format_previous_context(&chapters, "c1", 3, 240);
        assert!(first_context.is_empty());
        assert!(first_titles.is_empty());
    }

    #[test]
    fn injects_keyword_matched_lore_and_keeps_core_rules() {
        let padding = "這是一段用來撐開預算的冗長背景敘述，不應該在聚焦注入時出現。".repeat(8);
        let bible = format!(
            "# 故事聖經\n\n## 世界觀｜異世界\n- 魔法有等價代價，不能無詠唱量產。\n\n## 主角卡｜山田太郎\n- 外在目標：保護重要的人與夥伴。\n- 內在缺口：衝動行事。\n\n## 角色卡\n- 姓名 / 年齡：蕾娜塔 / 60 歲 / 長耳族\n- 背景：{padding}\n\n## 道具｜霜鐵夜誓\n- 觸發關鍵字：霜鐵、夜誓印記\n- 是一枚誓言印記，能記錄持有者的誓言。\n- 過度使用會消耗記憶。\n\n## 角色卡｜櫻桃\n- 姓名 / 年齡：櫻桃 / 15 歲\n- 背景：{padding}\n"
        );
        let lore = inject_bible_lore(&bible, "山田太郎帶著霜鐵走進冒險者公會。", 400);
        assert!(lore.keyword_mode);
        assert!(lore.omitted >= 1);
        assert!(lore.text.contains("魔法有等價代價"));
        assert!(lore.text.contains("山田太郎"));
        assert!(lore.text.contains("霜鐵夜誓"));
        assert!(!lore.text.contains("蕾娜塔"));
        assert!(!lore.text.contains("櫻桃"));
        assert!(!lore.text.contains("觸發關鍵字"));
        assert!(lore.text.contains("關鍵字聚焦"));
        assert_eq!(lore.matched.len(), 2);
        assert!(lore.text.chars().count() <= 400);
    }

    #[test]
    fn lore_derives_character_name_from_generic_card() {
        let padding = "其餘設定內容。".repeat(40);
        let bible = format!(
            "## 世界觀\n- 世界規則。\n\n## 角色卡\n- 姓名 / 年齡：蕾娜塔 / 60 歲\n- 背景：{padding}\n\n## 角色卡\n- 姓名 / 年齡：艾歐。莉莉 / 45 歲\n- 背景：{padding}\n"
        );
        let lore = inject_bible_lore(&bible, "蕾娜塔在公會大廳翻開名冊。", 300);
        assert!(lore.keyword_mode);
        assert!(lore.text.contains("蕾娜塔"));
        assert!(!lore.text.contains("艾歐。莉莉"));
    }

    #[test]
    fn short_bible_is_injected_whole_without_keyword_mode() {
        let bible = "## 世界觀\n- 魔法有代價。\n\n## 道具｜霜鐵夜誓\n- 觸發關鍵字：霜鐵\n- 一枚印記。\n";
        let lore = inject_bible_lore(bible, "完全沒提到的內容", 1800);
        assert!(!lore.keyword_mode);
        assert_eq!(lore.text, bible.trim());
        assert!(lore.matched.is_empty());
    }

    #[test]
    fn books_registry_defaults_to_legacy_workspace_root() {
        let registry = normalize_registry(BooksRegistry::default());
        assert_eq!(registry.active, DEFAULT_BOOK_ID);
        assert_eq!(registry.books.len(), 1);
        assert!(registry.books[0].legacy);
        assert_eq!(
            book_root_for(FsPath::new("studio-data"), &registry.active),
            PathBuf::from("studio-data")
        );
        assert_eq!(
            book_root_for(FsPath::new("studio-data"), "book-42"),
            PathBuf::from("studio-data").join("books").join("book-42")
        );
    }

    #[test]
    fn books_registry_sanitizes_invalid_entries_and_active() {
        let registry = normalize_registry(BooksRegistry {
            active: "missing".to_owned(),
            books: vec![
                BookMeta {
                    id: "../escape".to_owned(),
                    title: "bad".to_owned(),
                    created_at: None,
                    legacy: false,
                },
                BookMeta {
                    id: "book-1".to_owned(),
                    title: "   ".to_owned(),
                    created_at: None,
                    legacy: false,
                },
                BookMeta {
                    id: "book-1".to_owned(),
                    title: "dup".to_owned(),
                    created_at: None,
                    legacy: false,
                },
            ],
        });
        assert_eq!(registry.active, DEFAULT_BOOK_ID);
        assert_eq!(
            registry
                .books
                .iter()
                .map(|book| book.id.as_str())
                .collect::<Vec<_>>(),
            vec![DEFAULT_BOOK_ID, "book-1"]
        );
        assert_eq!(registry.books[1].title, "未命名作品");
    }

    #[tokio::test]
    async fn creates_isolated_book_storage_without_touching_legacy_files() {
        let base = std::env::temp_dir().join(format!("studio-book-test-{}", now_millis()));
        fs::create_dir_all(base.join("chapters")).await.unwrap();
        fs::write(base.join("bible.md"), "# Legacy\n").await.unwrap();
        let book_root = create_book_storage(&base, "book-test", "霜鐵夜誓")
            .await
            .unwrap();
        assert!(book_root.join("chapters").is_dir());
        let seed = fs::read_to_string(book_root.join("bible.md")).await.unwrap();
        assert!(seed.contains("霜鐵夜誓"));
        assert_eq!(
            fs::read_to_string(base.join("bible.md")).await.unwrap(),
            "# Legacy\n"
        );
        assert_eq!(book_root, base.join("books").join("book-test"));
        let _ = fs::remove_dir_all(&base).await;
    }

    fn test_state_for_book(root: &FsPath, active_id: &str) -> AppState {
        AppState {
            root: root.to_path_buf(),
            active_book: Arc::new(std::sync::RwLock::new(ActiveBook {
                id: active_id.to_owned(),
                root: book_root_for(root, active_id),
            })),
            books_lock: Arc::new(tokio::sync::Mutex::new(())),
            settings: Arc::new(Mutex::new(Settings::default())),
            cli_flags: Arc::new(Mutex::new(std::collections::HashMap::new())),
            inference: Arc::new(tokio::sync::Mutex::new(())),
            chat_lock: Arc::new(tokio::sync::Mutex::new(())),
            memory_lock: Arc::new(tokio::sync::Mutex::new(())),
            rag_index: Arc::new(tokio::sync::Mutex::new(None)),
            engine_stats: Arc::new(Mutex::new(None)),
        }
    }

    #[tokio::test]
    async fn rename_book_updates_registry_and_validates_title() {
        let base = std::env::temp_dir().join(format!("studio-book-rename-{}", now_millis()));
        create_book_storage(&base, "book-a", "舊名稱").await.unwrap();
        let registry = BooksRegistry {
            active: "book-a".to_owned(),
            books: vec![
                default_book_meta(),
                BookMeta {
                    id: "book-a".to_owned(),
                    title: "舊名稱".to_owned(),
                    created_at: Some(1),
                    legacy: false,
                },
            ],
        };
        persist_books_registry(&base, &registry).await.unwrap();
        let state = test_state_for_book(&base, "book-a");

        let response = rename_book(
            State(state.clone()),
            Path("book-a".to_owned()),
            Json(RenameBookRequest {
                title: "  霜鐵夜誓  ".to_owned(),
            }),
        )
        .await
        .unwrap();
        assert_eq!(response.0["book"]["title"], "霜鐵夜誓");
        let stored = read_books_registry(&base).await;
        assert_eq!(stored.active, "book-a");
        assert_eq!(
            stored
                .books
                .iter()
                .find(|book| book.id == "book-a")
                .unwrap()
                .title,
            "霜鐵夜誓"
        );
        assert!(rename_book(
            State(state.clone()),
            Path("book-a".to_owned()),
            Json(RenameBookRequest {
                title: "   ".to_owned(),
            }),
        )
        .await
        .is_err());
        assert!(rename_book(
            State(state.clone()),
            Path("missing".to_owned()),
            Json(RenameBookRequest {
                title: "新名稱".to_owned(),
            }),
        )
        .await
        .is_err());
        let _ = fs::remove_dir_all(&base).await;
    }

    #[tokio::test]
    async fn delete_book_protects_default_and_removes_new_books() {
        let base = std::env::temp_dir().join(format!("studio-book-delete-{}", now_millis()));
        fs::create_dir_all(base.join("chapters")).await.unwrap();
        create_book_storage(&base, "book-a", "作用中作品")
            .await
            .unwrap();
        create_book_storage(&base, "book-b", "備用作品")
            .await
            .unwrap();
        fs::write(base.join("books").join("book-a").join("chapters").join("01.md"), "內容")
            .await
            .unwrap();
        let registry = BooksRegistry {
            active: "book-a".to_owned(),
            books: vec![
                default_book_meta(),
                BookMeta {
                    id: "book-a".to_owned(),
                    title: "作用中作品".to_owned(),
                    created_at: Some(1),
                    legacy: false,
                },
                BookMeta {
                    id: "book-b".to_owned(),
                    title: "備用作品".to_owned(),
                    created_at: Some(2),
                    legacy: false,
                },
            ],
        };
        persist_books_registry(&base, &registry).await.unwrap();
        let state = test_state_for_book(&base, "book-a");

        assert!(delete_book(State(state.clone()), Path(DEFAULT_BOOK_ID.to_owned()))
            .await
            .is_err());
        assert!(base.join("chapters").is_dir());

        let removed_backup = delete_book(State(state.clone()), Path("book-b".to_owned()))
            .await
            .unwrap();
        assert_eq!(removed_backup.0["deleted"], "book-b");
        assert_eq!(removed_backup.0["active"], "book-a");
        assert!(!base.join("books").join("book-b").exists());
        assert_eq!(state.active_book_id(), "book-a");

        let removed_active = delete_book(State(state.clone()), Path("book-a".to_owned()))
            .await
            .unwrap();
        assert_eq!(removed_active.0["deleted"], "book-a");
        assert_eq!(removed_active.0["active"], DEFAULT_BOOK_ID);
        assert!(!base.join("books").join("book-a").exists());
        assert_eq!(state.active_book_id(), DEFAULT_BOOK_ID);
        assert_eq!(state.book_root(), base);
        let stored = read_books_registry(&base).await;
        assert_eq!(stored.active, DEFAULT_BOOK_ID);
        assert_eq!(
            stored.books.iter().map(|book| book.id.as_str()).collect::<Vec<_>>(),
            vec![DEFAULT_BOOK_ID]
        );
        let mut leftovers = fs::read_dir(base.join("books")).await.unwrap();
        while let Some(entry) = leftovers.next_entry().await.unwrap() {
            let name = entry.file_name();
            assert!(!name.to_string_lossy().starts_with(".trash-"));
        }
        assert!(delete_book(State(state.clone()), Path("book-a".to_owned()))
            .await
            .is_err());
        let _ = fs::remove_dir_all(&base).await;
    }

    #[test]
    fn cli_parses_web_demo_and_default_address() {
        let to_args = |items: &[&str]| items.iter().map(|item| (*item).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            parse_cli(&to_args(&[])).unwrap(),
            (LaunchMode::Web, "127.0.0.1:3000".to_owned())
        );
        assert_eq!(
            parse_cli(&to_args(&["web", "0.0.0.0:8080"])).unwrap(),
            (LaunchMode::Web, "0.0.0.0:8080".to_owned())
        );
        assert_eq!(
            parse_cli(&to_args(&["demo", "http://127.0.0.1:3100/"])).unwrap(),
            (LaunchMode::Demo, "127.0.0.1:3100".to_owned())
        );
        assert_eq!(
            parse_cli(&to_args(&["--unknown"])).unwrap_err(),
            "未知選項：--unknown"
        );
        assert_eq!(
            parse_cli(&to_args(&["web", "127.0.0.1:3000", "extra"])).unwrap_err(),
            "多餘的參數：extra"
        );
    }

    #[tokio::test]
    async fn seed_demo_populates_workspace_without_overwriting_edits() {
        let base = std::env::temp_dir().join(format!("studio-demo-seed-{}", now_millis()));
        assert!(seed_demo(&base).await.unwrap());
        let bible = fs::read_to_string(base.join("bible.md")).await.unwrap();
        assert!(bible.contains("燈芯街"));
        assert!(base.join("chapters").join("chapter-demo-01.md").is_file());

        fs::write(base.join("bible.md"), "我的修改").await.unwrap();
        assert!(!seed_demo(&base).await.unwrap());
        assert_eq!(
            fs::read_to_string(base.join("bible.md")).await.unwrap(),
            "我的修改"
        );
        let _ = fs::remove_dir_all(&base).await;
    }

    #[test]
    fn deadline_validation_accepts_iso_dates_and_rejects_invalid_values() {
        assert_eq!(validate_deadline("").unwrap(), "");
        assert_eq!(validate_deadline(" 2027-03-31 ").unwrap(), "2027-03-31");
        assert!(validate_deadline("2027/03/31").is_err());
        assert!(validate_deadline("2027-13-01").is_err());
        assert!(validate_deadline("2027-00-10").is_err());
        assert!(validate_deadline("2027-02-32").is_err());
        assert!(validate_deadline("1969-12-31").is_err());
        assert!(validate_deadline("abcd-ef-gh").is_err());
    }

    #[test]
    fn imported_tracker_deadline_is_sanitized() {
        let valid = sanitize_imported_tracker(&json!({ "deadline": "2027-06-30" }));
        assert_eq!(valid.deadline, "2027-06-30");
        let invalid = sanitize_imported_tracker(&json!({ "deadline": "tomorrow" }));
        assert_eq!(invalid.deadline, "");
        let missing = sanitize_imported_tracker(&json!({}));
        assert_eq!(missing.deadline, "");
    }
}
