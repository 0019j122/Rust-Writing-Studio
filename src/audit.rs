//! 工作室健檢：以 deterministic 規則檢查產線準備、內容品質、檢討流程、
//! 公司治理與資料一致性，讓老闆一眼看出整間工作室哪裡卡住。

use super::{
    Chapter, LoreData, OutlineData, PERSONA_META_LEAKS, ReviewRecord, ReviewsData, Settings,
    TeamMember, Tracker, looks_like_bible, persona_leak_phrases, provider,
};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashSet};

struct AuditCheck {
    id: String,
    category: &'static str,
    title: String,
    ok: bool,
    severity: &'static str,
    detail: String,
    action_label: &'static str,
    action_page: &'static str,
    chapter_id: Option<String>,
}

impl AuditCheck {
    fn pass(
        id: impl Into<String>,
        category: &'static str,
        title: impl Into<String>,
        detail: impl Into<String>,
        action_label: &'static str,
        action_page: &'static str,
    ) -> Self {
        Self {
            id: id.into(),
            category,
            title: title.into(),
            ok: true,
            severity: "pass",
            detail: detail.into(),
            action_label,
            action_page,
            chapter_id: None,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn issue(
        id: impl Into<String>,
        category: &'static str,
        severity: &'static str,
        title: impl Into<String>,
        detail: impl Into<String>,
        action_label: &'static str,
        action_page: &'static str,
        chapter_id: Option<String>,
    ) -> Self {
        Self {
            id: id.into(),
            category,
            title: title.into(),
            ok: false,
            severity,
            detail: detail.into(),
            action_label,
            action_page,
            chapter_id,
        }
    }

    fn to_json(&self) -> Value {
        let action = if self.action_page.is_empty() {
            Value::Null
        } else {
            json!({ "label": self.action_label, "page": self.action_page })
        };
        json!({
            "id": self.id,
            "category": self.category,
            "title": self.title,
            "ok": self.ok,
            "severity": self.severity,
            "detail": self.detail,
            "chapter_id": self.chapter_id,
            "action": action,
        })
    }
}

fn non_ws_count(text: &str) -> usize {
    text.chars().filter(|ch| !ch.is_whitespace()).count()
}

fn truncate(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max {
        return trimmed.to_owned();
    }
    let mut out: String = trimmed.chars().take(max).collect();
    out.push('…');
    out
}

fn unresolved_tickets(record: &ReviewRecord) -> usize {
    let resolved: HashSet<u32> = record.resolved_ids.iter().copied().collect();
    record
        .tickets
        .iter()
        .filter(|ticket| ticket.id == 0 || !resolved.contains(&ticket.id))
        .count()
}

fn repeated_paragraphs(content: &str) -> Vec<(String, usize)> {
    let normalized = content.replace("\r\n", "\n");
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    for block in normalized.split("\n\n") {
        let compressed: String = block.chars().filter(|ch| !ch.is_whitespace()).collect();
        if compressed.chars().count() < 25 {
            continue;
        }
        *counts.entry(compressed).or_insert(0) += 1;
    }
    counts.into_iter().filter(|(_, count)| *count > 1).collect()
}

pub(crate) fn build_report(
    chapters: &[Chapter],
    team: &[TeamMember],
    bible: &str,
    settings: &Settings,
    reviews: &ReviewsData,
    tracker: &Tracker,
    lore: &LoreData,
    outline: &OutlineData,
    model_exists: Option<bool>,
) -> Value {
    let mut checks: Vec<AuditCheck> = Vec::new();

    // 1. 模型與聖經：產線是否可開工
    if provider::is_enabled(settings) {
        match provider::readiness(settings) {
            Ok(()) => {
                let base = settings.api_base_url.as_deref().unwrap_or("");
                let model = settings.api_model.as_deref().unwrap_or("");
                checks.push(AuditCheck::pass(
                    "model",
                    "產線準備",
                    "外部 API 已設定",
                    format!(
                        "外部 API：{}（模型：{}）",
                        truncate(base, 60),
                        truncate(model, 48)
                    ),
                    "查看 API 設定",
                    "integrations",
                ));
            }
            Err(reason) => {
                checks.push(AuditCheck::issue(
                    "model",
                    "產線準備",
                    "error",
                    "外部 API 尚未就緒",
                    reason,
                    "前往 API 設定",
                    "integrations",
                    None,
                ));
            }
        }
    } else {
        let model_path = settings.model_path.as_deref().map(str::trim).unwrap_or("");
        if model_path.is_empty() {
            checks.push(AuditCheck::issue(
                "model",
                "產線準備",
                "error",
                "本機模型尚未設定",
                "尚未選擇 GGUF 模型，生成與修訂功能無法執行。",
                "前往模型設定",
                "integrations",
                None,
            ));
        } else if model_exists == Some(false) {
            checks.push(AuditCheck::issue(
                "model",
                "產線準備",
                "error",
                "模型檔案不存在",
                format!("設定的模型檔案找不到：{}", truncate(model_path, 72)),
                "重新選擇模型",
                "integrations",
                None,
            ));
        } else {
            checks.push(AuditCheck::pass(
                "model",
                "產線準備",
                "本機模型已設定",
                format!("使用模型：{}", truncate(model_path, 72)),
                "查看模型設定",
                "integrations",
            ));
        }
    }

    if non_ws_count(bible) < 100 || bible.contains("作品聖經（模板）") {
        checks.push(AuditCheck::issue(
            "bible",
            "產線準備",
            "error",
            "故事聖經尚未就緒",
            "聖經內容過短或仍是模板，生成時沒有足夠的世界規則與角色約束。",
            "補寫故事聖經",
            "bible",
            None,
        ));
    } else {
        let placeholders: Vec<&str> = [
            "（替主角取個名字）",
            "（依人格特質補一句",
            "（補一項角色底線",
            "（補一項",
        ]
        .into_iter()
        .filter(|marker| bible.contains(marker))
        .collect();
        if placeholders.is_empty() {
            checks.push(AuditCheck::pass(
                "bible",
                "產線準備",
                "故事聖經已就緒",
                format!("故事聖經共 {} 字，沒有未填的範本欄位。", non_ws_count(bible)),
                "檢視故事聖經",
                "bible",
            ));
        } else {
            checks.push(AuditCheck::issue(
                "bible",
                "產線準備",
                "warning",
                "故事聖經仍有範本佔位字",
                format!(
                    "偵測到 {} 處未填欄位（如「{}」），主角名字、口頭禪或底線尚未定案。",
                    placeholders.len(),
                    placeholders[0]
                ),
                "補寫故事聖經",
                "bible",
                None,
            ));
        }
    }

    // 2. 章節基本盤
    let bible_like: HashSet<&str> = chapters
        .iter()
        .filter(|chapter| looks_like_bible(&chapter.content))
        .map(|chapter| chapter.id.as_str())
        .collect();
    for chapter in chapters
        .iter()
        .filter(|chapter| bible_like.contains(chapter.id.as_str()))
    {
        checks.push(AuditCheck::issue(
            format!("misplaced-bible-{}", chapter.id),
            "內容品質",
            "error",
            "故事聖經被存成了章節",
            format!(
                "〈{}〉的內容其實是故事聖經而非正文，會混進字數統計、前文上下文與匯出合稿。",
                chapter.title
            ),
            "前往章節處理",
            "write",
            Some(chapter.id.clone()),
        ));
    }
    let real_chapters: Vec<&Chapter> = chapters
        .iter()
        .filter(|chapter| !bible_like.contains(chapter.id.as_str()))
        .collect();

    if real_chapters.is_empty() {
        checks.push(AuditCheck::issue(
            "manuscript",
            "內容品質",
            "error",
            "尚無正文章節",
            "目前沒有可出貨的正文內容，請先建立章節或補回稿件。",
            "前往寫作台",
            "write",
            None,
        ));
    } else {
        let words: usize = real_chapters.iter().map(|chapter| chapter.words).sum();
        checks.push(AuditCheck::pass(
            "manuscript",
            "內容品質",
            "正文章節存在",
            format!("共 {} 章、{} 字（不含誤存為章節的聖經）。", real_chapters.len(), words),
            "開啟寫作台",
            "write",
        ));
    }

    let finals: Vec<&Chapter> = real_chapters
        .iter()
        .copied()
        .filter(|chapter| chapter.status == "final")
        .collect();
    if finals.is_empty() && !real_chapters.is_empty() {
        checks.push(AuditCheck::issue(
            "finals",
            "產線準備",
            "warning",
            "尚無定稿章節",
            "目前沒有狀態為「定稿」的章節，完成檢討後記得把成品標為定稿。",
            "查看章節狀態",
            "write",
            None,
        ));
    } else if !finals.is_empty() {
        checks.push(AuditCheck::pass(
            "finals",
            "產線準備",
            "已有定稿章節",
            format!("目前有 {} 章定稿。", finals.len()),
            "查看章節狀態",
            "write",
        ));
    }

    // 3. 定稿品質與檢討狀態
    let mut final_length_issues = 0;
    for chapter in &finals {
        let words = non_ws_count(&chapter.content);
        if words < 1_500 {
            final_length_issues += 1;
            checks.push(AuditCheck::issue(
                format!("final-length-{}", chapter.id),
                "內容品質",
                "warning",
                "定稿字數低於規格",
                format!(
                    "〈{}〉正文 {} 字，低於商業章節規格 1,500 字。",
                    chapter.title, words
                ),
                "前往調整",
                "write",
                Some(chapter.id.clone()),
            ));
        }
    }
    if final_length_issues == 0 && !finals.is_empty() {
        checks.push(AuditCheck::pass(
            "final-length",
            "內容品質",
            "定稿字數達標",
            format!("{} 章定稿皆達 1,500 字以上。", finals.len()),
            "開啟寫作台",
            "write",
        ));
    }

    let mut final_review_issues = 0;
    for chapter in &finals {
        match reviews.latest.get(&chapter.id) {
            None => {
                final_review_issues += 1;
                checks.push(AuditCheck::issue(
                    format!("final-review-{}", chapter.id),
                    "檢討流程",
                    "warning",
                    "定稿尚未經檢討",
                    format!("〈{}〉已是定稿，但沒有檢討紀錄。", chapter.title),
                    "前往檢討",
                    "review",
                    Some(chapter.id.clone()),
                ));
            }
            Some(record) => {
                let open = unresolved_tickets(record);
                if open > 0 {
                    final_review_issues += 1;
                    checks.push(AuditCheck::issue(
                        format!("final-review-{}", chapter.id),
                        "檢討流程",
                        "warning",
                        "定稿仍有未解退修單",
                        format!(
                            "〈{}〉最新檢討（第 {} 輪）仍有 {} 張未解決退修單，直接定稿有品質風險。",
                            chapter.title, record.round, open
                        ),
                        "前往檢討",
                        "review",
                        Some(chapter.id.clone()),
                    ));
                } else if record.verdict != "pass" {
                    final_review_issues += 1;
                    checks.push(AuditCheck::issue(
                        format!("final-review-{}", chapter.id),
                        "檢討流程",
                        "warning",
                        "定稿尚未複核通過",
                        format!(
                            "〈{}〉最新檢討結論仍是「{}」，尚未取得 pass 就定稿。",
                            chapter.title,
                            if record.verdict.trim().is_empty() { "revise" } else { record.verdict.as_str() }
                        ),
                        "前往檢討",
                        "review",
                        Some(chapter.id.clone()),
                    ));
                }
            }
        }
    }
    if final_review_issues == 0 && !finals.is_empty() {
        checks.push(AuditCheck::pass(
            "final-review",
            "檢討流程",
            "定稿檢討狀態正常",
            "所有定稿章節皆已複核通過，或最新退修單皆已解決。",
            "前往讀稿室",
            "review",
        ));
    }

    let review_chapters: Vec<&Chapter> = real_chapters
        .iter()
        .copied()
        .filter(|chapter| chapter.status == "review")
        .collect();
    let mut review_backlog_ok = true;
    for chapter in &review_chapters {
        match reviews.latest.get(&chapter.id) {
            None => {
                review_backlog_ok = false;
                checks.push(AuditCheck::issue(
                    format!("review-backlog-{}", chapter.id),
                    "檢討流程",
                    "warning",
                    "待檢討章節尚未產出退修單",
                    format!("〈{}〉狀態為待檢討，但還沒有任何檢討紀錄。", chapter.title),
                    "前往檢討",
                    "review",
                    Some(chapter.id.clone()),
                ));
            }
            Some(record) => {
                let open = unresolved_tickets(record);
                if open > 0 {
                    review_backlog_ok = false;
                    checks.push(AuditCheck::issue(
                        format!("review-backlog-{}", chapter.id),
                        "檢討流程",
                        "warning",
                        "待檢討章節仍有未解退修單",
                        format!(
                            "〈{}〉最新檢討（第 {} 輪）還有 {} 張未解決退修單，可勾選後進行局部重寫。",
                            chapter.title, record.round, open
                        ),
                        "前往重寫",
                        "review",
                        Some(chapter.id.clone()),
                    ));
                } else if record.verdict != "pass" {
                    review_backlog_ok = false;
                    checks.push(AuditCheck::issue(
                        format!("review-backlog-{}", chapter.id),
                        "檢討流程",
                        "info",
                        "修訂已處理，等待複核",
                        format!(
                            "〈{}〉退修單已全部解決，但檢討結論仍是「{}」，可再跑一次複核後定稿。",
                            chapter.title,
                            if record.verdict.trim().is_empty() { "revise" } else { record.verdict.as_str() }
                        ),
                        "前往複核",
                        "review",
                        Some(chapter.id.clone()),
                    ));
                }
            }
        }
    }
    if review_backlog_ok {
        let detail = if review_chapters.is_empty() {
            "目前沒有卡在待檢討的章節。".to_owned()
        } else {
            format!("{} 章待檢討章節皆已通過複核。", review_chapters.len())
        };
        checks.push(AuditCheck::pass(
            "review-backlog",
            "檢討流程",
            "待檢討佇列正常",
            detail,
            "前往讀稿室",
            "review",
        ));
    }

    let empty_drafts: Vec<&Chapter> = real_chapters
        .iter()
        .copied()
        .filter(|chapter| chapter.status == "draft" && non_ws_count(&chapter.content) < 80)
        .collect();
    if empty_drafts.is_empty() {
        checks.push(AuditCheck::pass(
            "draft-content",
            "內容品質",
            "草稿皆有內容",
            "目前沒有空白或過短的草稿章節。",
            "開啟寫作台",
            "write",
        ));
    } else {
        let names = empty_drafts
            .iter()
            .take(3)
            .map(|chapter| format!("〈{}〉", chapter.title))
            .collect::<Vec<_>>()
            .join("、");
        checks.push(AuditCheck::issue(
            "draft-content",
            "內容品質",
            "warning",
            "有空白或過短的草稿",
            format!("{} 章草稿內容少於 80 字：{}。", empty_drafts.len(), names),
            "開啟寫作台",
            "write",
            empty_drafts.first().map(|chapter| chapter.id.clone()),
        ));
    }

    // 4. 重複段落與員工口頭禪外洩
    let mut duplicate_chapters = 0;
    for chapter in chapters {
        let duplicates = repeated_paragraphs(&chapter.content);
        if duplicates.is_empty() {
            continue;
        }
        duplicate_chapters += 1;
        let repeated: usize = duplicates.iter().map(|(_, count)| count - 1).sum();
        checks.push(AuditCheck::issue(
            format!("duplicate-paragraphs-{}", chapter.id),
            "內容品質",
            "warning",
            "章節有重複段落",
            format!(
                "〈{}〉偵測到 {} 組重複段落（多出 {} 段），例：「{}」。",
                chapter.title,
                duplicates.len(),
                repeated,
                truncate(&duplicates[0].0, 28)
            ),
            "前往整理",
            "write",
            Some(chapter.id.clone()),
        ));
    }
    if duplicate_chapters == 0 {
        checks.push(AuditCheck::pass(
            "duplicate-paragraphs",
            "內容品質",
            "章節無整段重複",
            "未偵測到重複的長段落。",
            "開啟寫作台",
            "write",
        ));
    }

    let mut leaks: Vec<(String, String)> = Vec::new();
    for member in team {
        for phrase in persona_leak_phrases(Some(member)) {
            if !leaks.iter().any(|(item, _)| item == &phrase) {
                leaks.push((phrase, member.name.clone()));
            }
        }
    }
    for marker in PERSONA_META_LEAKS {
        if !leaks.iter().any(|(item, _)| item == marker) {
            leaks.push(((*marker).to_owned(), "提示佔位字".to_owned()));
        }
    }
    let mut leak_chapters = 0;
    for chapter in chapters {
        let hits: Vec<String> = leaks
            .iter()
            .filter(|(phrase, _)| chapter.content.contains(phrase.as_str()))
            .map(|(phrase, owner)| format!("「{}」（{}）", phrase, owner))
            .collect();
        if hits.is_empty() {
            continue;
        }
        leak_chapters += 1;
        checks.push(AuditCheck::issue(
            format!("persona-leak-{}", chapter.id),
            "內容品質",
            "error",
            "章節含員工口頭禪外洩",
            format!(
                "〈{}〉出現員工人設台詞或提示佔位字：{}。請局部重寫或刪除該句。",
                chapter.title,
                hits.join("、")
            ),
            "前往整理",
            "write",
            Some(chapter.id.clone()),
        ));
    }
    if leak_chapters == 0 {
        checks.push(AuditCheck::pass(
            "persona-leak",
            "內容品質",
            "無員工口頭禪外洩",
            format!(
                "已比對 {} 位成員的 {} 條口頭禪與提示佔位字，正文未發現外洩。",
                team.len(),
                leaks.len()
            ),
            "查看員工編制",
            "team",
        ));
    }

    // 5. 大綱與資料一致性
    let missing_outline: Vec<&Chapter> = real_chapters
        .iter()
        .copied()
        .filter(|chapter| {
            outline
                .chapters
                .get(&chapter.id)
                .map(|item| item.goal.trim().is_empty() || item.hook.trim().is_empty())
                .unwrap_or(true)
        })
        .collect();
    if !real_chapters.is_empty() {
        if missing_outline.is_empty() {
            checks.push(AuditCheck::pass(
                "outline-coverage",
                "產線準備",
                "章綱覆蓋完整",
                "所有正文章節都有章綱目標與章尾鉤子。",
                "開啟三級大綱",
                "outline",
            ));
        } else {
            let names = missing_outline
                .iter()
                .take(3)
                .map(|chapter| format!("〈{}〉", chapter.title))
                .collect::<Vec<_>>()
                .join("、");
            checks.push(AuditCheck::issue(
                "outline-coverage",
                "產線準備",
                "warning",
                "章綱覆蓋不足",
                format!(
                    "{} 章尚未建立完整章綱（目標／阻礙／轉折／代價／鉤子）：{}。",
                    missing_outline.len(),
                    names
                ),
                "前往補章綱",
                "outline",
                missing_outline.first().map(|chapter| chapter.id.clone()),
            ));
        }
    }

    let orphan_outlines = outline
        .chapters
        .keys()
        .filter(|id| !chapters.iter().any(|chapter| &chapter.id == *id))
        .count();
    if orphan_outlines == 0 {
        checks.push(AuditCheck::pass(
            "outline-orphans",
            "資料一致性",
            "章綱無孤兒資料",
            "所有章綱都對應到現有章節。",
            "開啟三級大綱",
            "outline",
        ));
    } else {
        checks.push(AuditCheck::issue(
            "outline-orphans",
            "資料一致性",
            "info",
            "章綱指向不存在的章節",
            format!("{} 筆章綱掛在已刪除的章節 ID 上，可到大綱頁清理。", orphan_outlines),
            "清理大綱",
            "outline",
            None,
        ));
    }

    let chapter_ids: HashSet<&str> = chapters.iter().map(|chapter| chapter.id.as_str()).collect();
    let orphan_foreshadowing = tracker
        .foreshadowing
        .iter()
        .filter(|item| {
            let id = item.planted_chapter_id.trim();
            !id.is_empty() && !chapter_ids.contains(id)
        })
        .count();
    if orphan_foreshadowing == 0 {
        checks.push(AuditCheck::pass(
            "foreshadow-orphans",
            "資料一致性",
            "伏筆來源章節正常",
            "所有伏筆的來源章節都還存在。",
            "查看營運看板",
            "sop",
        ));
    } else {
        checks.push(AuditCheck::issue(
            "foreshadow-orphans",
            "資料一致性",
            "warning",
            "伏筆連到不存在的章節",
            format!(
                "{} 筆伏筆的來源章節 ID 已找不到（可能章節被重建或匯入），請到營運看板重新指定來源章節。",
                orphan_foreshadowing
            ),
            "更新伏筆",
            "sop",
            None,
        ));
    }

    if tracker.characters.is_empty() {
        checks.push(AuditCheck::issue(
            "tracker-characters",
            "資料一致性",
            "info",
            "尚未建立角色狀態追蹤",
            "營運看板還沒有角色狀態與好感度紀錄，長期連載容易忘記角色進度。",
            "前往建立角色",
            "sop",
            None,
        ));
    } else {
        checks.push(AuditCheck::pass(
            "tracker-characters",
            "資料一致性",
            "角色狀態追蹤正常",
            format!("已追蹤 {} 位角色。", tracker.characters.len()),
            "查看角色追蹤",
            "sop",
        ));
    }

    let pending_lore = lore
        .suggestions
        .iter()
        .filter(|item| item.status == "pending")
        .count();
    if pending_lore == 0 {
        checks.push(AuditCheck::pass(
            "pending-lore",
            "資料一致性",
            "沒有待審設定提案",
            "設定師目前沒有累積未審的聖經更新提案。",
            "檢視故事聖經",
            "bible",
        ));
    } else {
        checks.push(AuditCheck::issue(
            "pending-lore",
            "資料一致性",
            "info",
            "有設定提案等待老闆審核",
            format!("{} 筆設定更新提案等待審核，套用後才會寫入故事聖經。", pending_lore),
            "前往審核",
            "bible",
            None,
        ));
    }

    // 6. 公司治理：核心職務、陪審團與職務分工
    let required_roles: [(&str, &str, &[&str]); 4] = [
        ("chief_editor", "總編", &["outline", "plot", "hook_review"]),
        ("lead_writer", "主筆", &["draft", "dialogue", "revise"]),
        ("lore_keeper", "設定師", &["lore"]),
        ("harsh_editor", "毒舌責編", &["review", "proofread"]),
    ];
    let mut staffing_problems: Vec<String> = Vec::new();
    for (id, label, permissions) in required_roles {
        match team.iter().find(|member| member.id == id && member.core) {
            None => staffing_problems.push(format!("缺少核心職務 {label}（{id}）")),
            Some(member) => {
                let missing: Vec<&str> = permissions
                    .iter()
                    .filter(|permission| {
                        !member
                            .permissions
                            .iter()
                            .any(|item| item == *permission)
                    })
                    .copied()
                    .collect();
                if !missing.is_empty() {
                    staffing_problems.push(format!(
                        "{}（{}）缺少必要權限：{}",
                        member.name,
                        label,
                        missing.join("、")
                    ));
                }
            }
        }
    }
    if staffing_problems.is_empty() {
        checks.push(AuditCheck::pass(
            "staffing-core",
            "公司治理",
            "核心職務與權限齊備",
            "企劃部、創作部、資料部、品管部四個核心職務皆在位且具備必要權限。",
            "查看工作室編制",
            "team",
        ));
    } else {
        checks.push(AuditCheck::issue(
            "staffing-core",
            "公司治理",
            "error",
            "核心職務或權限有缺口",
            staffing_problems.join("；"),
            "前往補齊編制",
            "team",
            None,
        ));
    }

    let readers = team
        .iter()
        .filter(|member| {
            !member.core
                && (member.title.contains("讀者")
                    || member.department.contains("閱讀")
                    || member.group.contains("閱讀"))
        })
        .count();
    if readers >= 3 {
        checks.push(AuditCheck::pass(
            "staffing-jury",
            "公司治理",
            "陪審團人數充足",
            format!("閱讀檢討組有 {} 位讀者，加上毒舌責編可組成 4–5 組專業視角。", readers),
            "查看閱讀檢討組",
            "team",
        ));
    } else {
        checks.push(AuditCheck::issue(
            "staffing-jury",
            "公司治理",
            "warning",
            "陪審團人數不足",
            format!(
                "閱讀檢討組目前只有 {} 位讀者（建議至少 3 位，加上責編可組成 4–5 組視角）。",
                readers
            ),
            "前往招聘讀者",
            "team",
            None,
        ));
    }

    let conflicts: Vec<String> = team
        .iter()
        .filter(|member| !member.core)
        .filter(|member| {
            let writes = member
                .permissions
                .iter()
                .any(|permission| matches!(permission.as_str(), "draft" | "dialogue" | "revise"));
            let reviews = member.permissions.iter().any(|permission| {
                matches!(permission.as_str(), "review" | "proofread")
            });
            writes && reviews
        })
        .map(|member| format!("{}（{}）", member.name, member.title))
        .collect();
    if conflicts.is_empty() {
        checks.push(AuditCheck::pass(
            "duty-separation",
            "公司治理",
            "職務分工獨立",
            "沒有非核心成員同時握有撰稿與審稿權限。",
            "查看權限矩陣",
            "team",
        ));
    } else {
        checks.push(AuditCheck::issue(
            "duty-separation",
            "公司治理",
            "warning",
            "職務分工有球員兼裁判風險",
            format!(
                "{} 同時擁有撰寫與審稿權限；建議拆成不同員工，維持品管獨立性。",
                conflicts.join("、")
            ),
            "調整職務權限",
            "team",
            None,
        ));
    }

    let errors = checks
        .iter()
        .filter(|check| !check.ok && check.severity == "error")
        .count();
    let warnings = checks
        .iter()
        .filter(|check| !check.ok && check.severity == "warning")
        .count();
    let infos = checks
        .iter()
        .filter(|check| !check.ok && check.severity == "info")
        .count();
    let passed = checks.iter().filter(|check| check.ok).count();
    let penalty = errors * 15 + warnings * 6 + infos;
    let score = 100u32.saturating_sub(penalty as u32);
    let grade = match score {
        90..=100 => "A",
        75..=89 => "B",
        60..=74 => "C",
        45..=59 => "D",
        _ => "E",
    };

    let unresolved_total: usize = real_chapters
        .iter()
        .filter_map(|chapter| reviews.latest.get(&chapter.id))
        .map(unresolved_tickets)
        .sum();
    let draft_count = real_chapters
        .iter()
        .filter(|chapter| chapter.status == "draft")
        .count();
    let review_count = review_chapters.len();
    let open_foreshadowing = tracker
        .foreshadowing
        .iter()
        .filter(|item| item.status != "paid" && item.status != "dropped")
        .count();
    let production_words: usize = real_chapters.iter().map(|chapter| chapter.words).sum();

    let check_values: Vec<Value> = checks.iter().map(AuditCheck::to_json).collect();
    json!({
        "generated_at": super::now_seconds(),
        "score": score,
        "grade": grade,
        "summary": {
            "total": checks.len(),
            "passed": passed,
            "errors": errors,
            "warnings": warnings,
            "infos": infos,
        },
        "metrics": {
            "chapters": real_chapters.len(),
            "misplaced_bible_chapters": bible_like.len(),
            "words": production_words,
            "finals": finals.len(),
            "reviews": review_count,
            "drafts": draft_count,
            "unresolved_tickets": unresolved_total,
            "pending_lore": pending_lore,
            "staff": team.len(),
            "core_staff": team.iter().filter(|member| member.core).count(),
            "readers": readers,
            "open_foreshadowing": open_foreshadowing,
            "orphan_foreshadowing": orphan_foreshadowing,
            "model_file_exists": model_exists,
        },
        "checks": check_values,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        default_team, ChapterOutline, Foreshadow, LoreSuggestion, Ticket, TrackerCharacter,
    };

    fn chapter(id: &str, title: &str, status: &str, content: &str) -> Chapter {
        Chapter {
            id: id.to_owned(),
            title: title.to_owned(),
            content: content.to_owned(),
            words: non_ws_count(content),
            updated: Some(1),
            status: status.to_owned(),
            order: None,
            pov: String::new(),
            scene_time: String::new(),
            location: String::new(),
            notes: String::new(),
        }
    }

    fn clean_fixture() -> (Vec<Chapter>, Vec<TeamMember>, String, Settings, ReviewsData, Tracker, LoreData, OutlineData) {
        let body = "林安在清晨踏入藥圃，露水沾濕了衣角。他蹲下身查看新芽，指尖傳來泥土微涼的溫度，心裡盤算著今日要先把東側的雜草除盡，再替靈田補上防蟲的藥粉。".repeat(35);
        let chapters = vec![
            chapter("ch1", "第01話・藥圃清晨", "final", &format!("# 第01話\n\n{body}")),
        ];
        let team = default_team();
        let bible = "# 故事聖經\n\n## 一句話賣點\n- 主角在修仙世界裡靠種田站穩腳步。\n\n## 世界觀\n- 境界分明，越階挑戰必須付出代價；靈根與功法各有上限；心魔與因果會在突破時反噬。\n\n## 文風與禁忌\n- 第三人稱有限視角，不要 OOC，不要說教。\n";
        let mut settings = Settings::default();
        settings.model_path = Some("model.gguf".to_owned());
        let mut reviews = ReviewsData::default();
        reviews.latest.insert(
            "ch1".to_owned(),
            ReviewRecord {
                id: "rev-1".to_owned(),
                chapter_id: "ch1".to_owned(),
                round: 2,
                verdict: "pass".to_owned(),
                score: 88,
                tickets: Vec::new(),
                resolved_ids: Vec::new(),
                ..Default::default()
            },
        );
        let mut tracker = Tracker {
            daily_goal: 2000,
            book_goal: 30000,
            ..Default::default()
        };
        tracker.foreshadowing.push(Foreshadow {
            id: "fs-1".to_owned(),
            title: "靈田異變".to_owned(),
            planted_chapter_id: "ch1".to_owned(),
            status: "open".to_owned(),
            ..Default::default()
        });
        tracker.characters.push(TrackerCharacter {
            id: "char-1".to_owned(),
            name: "林安".to_owned(),
            ..Default::default()
        });
        let lore = LoreData {
            suggestions: vec![LoreSuggestion {
                id: "lore-1".to_owned(),
                status: "applied".to_owned(),
                ..Default::default()
            }],
        };
        let mut outline = OutlineData::default();
        let mut chapter_outline = ChapterOutline::default();
        chapter_outline.goal = "整理藥圃".to_owned();
        chapter_outline.hook = "土裡傳來震動".to_owned();
        outline.chapters.insert("ch1".to_owned(), chapter_outline);
        (chapters, team, bible.to_owned(), settings, reviews, tracker, lore, outline)
    }

    #[test]
    fn clean_workspace_scores_full_marks() {
        let (chapters, team, bible, settings, reviews, tracker, lore, outline) = clean_fixture();
        let report = build_report(
            &chapters,
            &team,
            &bible,
            &settings,
            &reviews,
            &tracker,
            &lore,
            &outline,
            Some(true),
        );
        let summary = &report["summary"];
        assert_eq!(summary["errors"], 0, "report: {report}");
        assert_eq!(summary["warnings"], 0, "report: {report}");
        assert_eq!(report["score"], 100);
        assert_eq!(report["grade"], "A");
    }

    #[test]
    fn report_flags_bible_chapter_duplicates_leaks_and_orphans() {
        let (mut chapters, mut team, bible, settings, mut reviews, mut tracker, mut lore, outline) =
            clean_fixture();
        let bible_chapter = chapter(
            "ch0",
            "00",
            "draft",
            "# 00\n\n故事聖經\n\n## 一句話賣點\n- 測試\n\n## 世界觀\n- 測試\n",
        );
        let repeated = "這是一段會被重複貼上的長段落，長度足夠讓健檢機制辨識出重複內容，並且應該被標記起來提醒老闆清理。";
        let leak = "他低聲自語：「讓我再寫一句就好。」";
        let bad_chapter = chapter(
            "ch2",
            "第02話・虫災",
            "final",
            &format!("# 第02話\n\n{repeated}\n\n{repeated}\n\n{leak}\n\n這段是新的內容，沒有重覆。"),
        );
        chapters.push(bible_chapter);
        chapters.push(bad_chapter);
        team.push(TeamMember {
            id: "staff-all".to_owned(),
            name: "全能打雜".to_owned(),
            title: "主筆".to_owned(),
            department: "創作部".to_owned(),
            group: "創作部".to_owned(),
            focus: String::new(),
            style: String::new(),
            personality: "可靠".to_owned(),
            voice: String::new(),
            quirks: String::new(),
            taboo: String::new(),
            system_prompt: String::new(),
            checklist: Vec::new(),
            permissions: vec![
                "draft".to_owned(),
                "revise".to_owned(),
                "review".to_owned(),
            ],
            temperature: 0.8,
            core: false,
        });
        reviews.latest.insert(
            "ch2".to_owned(),
            ReviewRecord {
                id: "rev-2".to_owned(),
                chapter_id: "ch2".to_owned(),
                round: 2,
                verdict: "revise".to_owned(),
                tickets: vec![Ticket {
                    id: 1,
                    ..Default::default()
                }],
                ..Default::default()
            },
        );
        tracker.foreshadowing.push(Foreshadow {
            id: "fs-orphan".to_owned(),
            planted_chapter_id: "deleted-chapter".to_owned(),
            status: "open".to_owned(),
            ..Default::default()
        });
        lore.suggestions.push(LoreSuggestion {
            id: "lore-pending".to_owned(),
            status: "pending".to_owned(),
            ..Default::default()
        });

        let report = build_report(
            &chapters,
            &team,
            &bible,
            &settings,
            &reviews,
            &tracker,
            &lore,
            &outline,
            Some(true),
        );
        let ids: Vec<&str> = report["checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|check| check["ok"] == false)
            .filter_map(|check| check["id"].as_str())
            .collect();
        assert!(ids.contains(&"misplaced-bible-ch0"), "{ids:?}");
        assert!(ids.contains(&"duplicate-paragraphs-ch2"), "{ids:?}");
        assert!(ids.contains(&"persona-leak-ch2"), "{ids:?}");
        assert!(ids.contains(&"final-review-ch2"), "{ids:?}");
        assert!(ids.contains(&"foreshadow-orphans"), "{ids:?}");
        assert!(ids.contains(&"duty-separation"), "{ids:?}");
        assert!(ids.contains(&"pending-lore"), "{ids:?}");
        assert!(report["summary"]["errors"].as_u64().unwrap() >= 2);
        assert!(report["score"].as_u64().unwrap() < 100);
    }
}
