//! 紙鳶 Studio 的「工作室制度」模組：
//! 職務權限、三級大綱與劇情推演、退修單與局部重寫、設定師提案、營運追蹤。
//! 所有 LLM 呼叫都共用 main.rs 的 `run_llama`（含 8GB 排隊鎖與 300 秒逾時）。

use super::*;

// ---------------------------------------------------------------------------
// 職務設定
// ---------------------------------------------------------------------------

pub(crate) async fn update_team_member(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdateTeamRequest>,
) -> Result<Json<Value>, ApiError> {
    let mut team = read_team(&state.root).await;
    let index = team
        .iter()
        .position(|member| member.id == id)
        .ok_or_else(|| ApiError::bad_request(format!("找不到成員職務：{id}")))?;
    let member = &mut team[index];
    if let Some(name) = request.name {
        let name = name.trim().to_owned();
        if name.is_empty() || name.chars().count() > 40 {
            return Err(ApiError::bad_request("成員名稱必填，且需在 40 字以內。"));
        }
        member.name = name;
    }
    if let Some(title) = request.title {
        let title = title.trim().to_owned();
        if title.is_empty() || title.chars().count() > 30 {
            return Err(ApiError::bad_request("職稱必填，且需在 30 字以內。"));
        }
        member.title = title;
    }
    if let Some(focus) = request.focus {
        member.focus = truncate_chars(focus.trim(), 300);
    }
    if let Some(prompt) = request.system_prompt {
        let prompt = prompt.trim().to_owned();
        if prompt.is_empty() || prompt.chars().count() > 4000 {
            return Err(ApiError::bad_request("系統提示詞必填，且最多 4,000 字。"));
        }
        member.system_prompt = prompt;
    }
    if let Some(checklist) = request.checklist {
        member.checklist = checklist
            .into_iter()
            .map(|item| truncate_chars(item.trim(), 160))
            .filter(|item| !item.is_empty())
            .take(16)
            .collect();
    }
    if let Some(permissions) = request.permissions {
        if member.core && permissions.is_empty() {
            return Err(ApiError::bad_request("核心職務至少需要一項權限。"));
        }
        let mut cleaned: Vec<String> = Vec::new();
        for permission in permissions {
            if !PERMISSIONS.contains(&permission.as_str()) {
                return Err(ApiError::bad_request(format!("未知的權限：{permission}")));
            }
            if !cleaned.contains(&permission) {
                cleaned.push(permission);
            }
        }
        member.permissions = cleaned;
    }
    if let Some(temperature) = request.temperature {
        member.temperature = temperature.clamp(0.05, 1.5);
    }
    persist_team(&state.root, &team).await?;
    let saved = team[index].clone();
    Ok(Json(json!({"ok": true, "member": saved, "team": team})))
}

async fn require_chapter(state: &AppState, id: &str) -> Result<(), ApiError> {
    if !chapter_exists(state, id).await? {
        return Err(ApiError::bad_request(format!("找不到章節：{id}")));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 三級大綱：卷綱 / 章綱 / 場景細綱
// ---------------------------------------------------------------------------

pub(crate) async fn save_volume(
    State(state): State<AppState>,
    Json(request): Json<VolumeRequest>,
) -> Result<Json<Value>, ApiError> {
    let title = request.title.trim().to_owned();
    if title.is_empty() || title.chars().count() > 120 {
        return Err(ApiError::bad_request("卷名必填，且需在 120 字以內。"));
    }
    let mut outline = read_outline(&state.root).await;
    let volume = match request.id.as_deref().map(str::trim).filter(|id| !id.is_empty()) {
        Some(id) => {
            let existing = outline
                .volumes
                .iter_mut()
                .find(|volume| volume.id == id)
                .ok_or_else(|| ApiError::bad_request("找不到要更新的卷。"))?;
            existing.title = title;
            existing.summary = truncate_chars(request.summary.trim(), 600);
            existing.goal = truncate_chars(request.goal.trim(), 600);
            existing.mid = truncate_chars(request.mid.trim(), 600);
            existing.climax = truncate_chars(request.climax.trim(), 600);
            existing.hook = truncate_chars(request.hook.trim(), 600);
            existing.clone()
        }
        None => {
            let order = outline
                .volumes
                .iter()
                .map(|volume| volume.order)
                .max()
                .map(|value| value + 1)
                .unwrap_or(0);
            outline.volumes.push(Volume {
                id: format!("vol-{}", now_millis()),
                title,
                summary: truncate_chars(request.summary.trim(), 600),
                goal: truncate_chars(request.goal.trim(), 600),
                mid: truncate_chars(request.mid.trim(), 600),
                climax: truncate_chars(request.climax.trim(), 600),
                hook: truncate_chars(request.hook.trim(), 600),
                order,
            });
            outline.volumes.last().cloned().unwrap_or_default()
        }
    };
    outline.volumes.sort_by_key(|volume| volume.order);
    persist_outline(&state.root, &outline).await?;
    Ok(Json(json!({"ok": true, "volume": volume, "volumes": outline.volumes})))
}

pub(crate) async fn delete_volume(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let mut outline = read_outline(&state.root).await;
    let before = outline.volumes.len();
    outline.volumes.retain(|volume| volume.id != id);
    if outline.volumes.len() == before {
        return Err(ApiError::bad_request("找不到要刪除的卷。"));
    }
    for chapter_outline in outline.chapters.values_mut() {
        if chapter_outline.volume_id == id {
            chapter_outline.volume_id.clear();
        }
    }
    persist_outline(&state.root, &outline).await?;
    Ok(Json(json!({"ok": true, "volumes": outline.volumes})))
}

pub(crate) async fn save_chapter_outline(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<ChapterOutlineRequest>,
) -> Result<Json<Value>, ApiError> {
    require_chapter(&state, &id).await?;
    let mut outline = read_outline(&state.root).await;
    let existing = outline.chapters.get(&id).cloned().unwrap_or_default();
    let beats: Vec<Beat> = request
        .beats
        .into_iter()
        .enumerate()
        .filter_map(|(index, beat)| {
            let text = truncate_chars(beat.text.trim(), 400);
            if text.is_empty() {
                return None;
            }
            let beat_id = beat
                .id
                .filter(|value| {
                    !value.trim().is_empty()
                        && value
                            .chars()
                            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-')
                })
                .unwrap_or_else(|| format!("beat-{}-{index}", now_millis()));
            Some(Beat {
                id: beat_id,
                text,
                done: beat.done,
            })
        })
        .collect();
    let entry = ChapterOutline {
        volume_id: request.volume_id.trim().to_owned(),
        goal: truncate_chars(request.goal.trim(), 500),
        obstacle: truncate_chars(request.obstacle.trim(), 500),
        turn: truncate_chars(request.turn.trim(), 500),
        cost: truncate_chars(request.cost.trim(), 500),
        hook: truncate_chars(request.hook.trim(), 500),
        beats,
        chosen_option: request.chosen_option.or(existing.chosen_option),
        hook_review: request
            .hook_review
            .map(|value| truncate_chars(value.trim(), 4000))
            .unwrap_or(existing.hook_review),
    };
    outline.chapters.insert(id.clone(), entry.clone());
    persist_outline(&state.root, &outline).await?;
    Ok(Json(json!({"ok": true, "chapter_id": id, "outline": entry})))
}

// ---------------------------------------------------------------------------
// 劇情推演：總編先給 3 個「下一幕走向」，由老闆拍板
// ---------------------------------------------------------------------------

fn json_slice<'a>(raw: &'a str, open: char, close: char) -> Option<&'a str> {
    let start = raw.find(open)?;
    let end = raw.rfind(close)?;
    (end > start).then(|| &raw[start..=end])
}

fn value_to_string(value: &Value, keys: &[&str]) -> String {
    for key in keys {
        if let Some(text) = value.get(*key).and_then(|item| item.as_str()) {
            let text = text.trim();
            if !text.is_empty() {
                return text.to_owned();
            }
        }
    }
    String::new()
}

fn normalize_plot_option(value: &Value, index: usize) -> PlotOption {
    PlotOption {
        id: format!("opt-{}", index + 1),
        title: truncate_chars(&value_to_string(value, &["title", "name", "label"]), 40),
        direction: truncate_chars(
            &value_to_string(value, &["direction", "summary", "plot", "desc", "description"]),
            200,
        ),
        conflict: truncate_chars(&value_to_string(value, &["conflict", "obstacle", "stake"]), 120),
        hook: truncate_chars(
            &value_to_string(value, &["hook", "ending", "cliffhanger", "twist"]),
            120,
        ),
    }
}

/// 寬容解析 4B 模型輸出：JSON 陣列、包在物件裡的陣列、或條列式文字都接受。
fn parse_plot_options(raw: &str) -> Vec<PlotOption> {
    let mut options: Vec<PlotOption> = Vec::new();
    if let Some(slice) = json_slice(raw, '[', ']') {
        if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(slice) {
            for (index, item) in items.iter().enumerate().take(4) {
                if item.is_object() {
                    options.push(normalize_plot_option(item, index));
                }
            }
        }
    }
    if options.is_empty() {
        if let Some(slice) = json_slice(raw, '{', '}') {
            if let Ok(value) = serde_json::from_str::<Value>(slice) {
                for key in ["options", "plot_options", "directions", "choices"] {
                    if let Some(items) = value.get(key).and_then(|item| item.as_array()) {
                        for (index, item) in items.iter().enumerate().take(4) {
                            if item.is_object() {
                                options.push(normalize_plot_option(item, index));
                            }
                        }
                        if !options.is_empty() {
                            break;
                        }
                    }
                }
            }
        }
    }
    if options.is_empty() {
        let mut blocks: Vec<String> = Vec::new();
        for line in raw.lines() {
            let trimmed = line.trim();
            let starts_block = trimmed.starts_with("1.")
                || trimmed.starts_with("2.")
                || trimmed.starts_with("3.")
                || trimmed.starts_with("選項一")
                || trimmed.starts_with("選項二")
                || trimmed.starts_with("選項三")
                || trimmed.starts_with("走向一")
                || trimmed.starts_with("走向二")
                || trimmed.starts_with("走向三")
                || trimmed.starts_with("### ");
            if starts_block {
                blocks.push(trimmed.to_owned());
            } else if let Some(last) = blocks.last_mut() {
                last.push('\n');
                last.push_str(trimmed);
            }
        }
        for (index, block) in blocks.iter().take(3).enumerate() {
            let mut lines = block.lines();
            let first = lines
                .next()
                .unwrap_or("")
                .trim_start_matches(|ch: char| {
                    ch.is_ascii_digit() || matches!(ch, '.' | '、' | ')' | ' ' | '-' | '*' | '#')
                })
                .trim()
                .to_owned();
            let body_text = lines.collect::<Vec<_>>().join(" ").trim().to_owned();
            let (title, direction) = if body_text.is_empty() {
                (format!("走向 {}", index + 1), first)
            } else {
                (first, body_text)
            };
            options.push(PlotOption {
                id: format!("opt-{}", index + 1),
                title: truncate_chars(&title, 40),
                direction: truncate_chars(&direction, 200),
                conflict: String::new(),
                hook: String::new(),
            });
        }
    }
    options.retain(|option| !(option.title.is_empty() && option.direction.is_empty()));
    options.truncate(3);
    for (index, option) in options.iter_mut().enumerate() {
        option.id = format!("opt-{}", index + 1);
        if option.title.is_empty() {
            option.title = format!("走向 {}", index + 1);
        }
    }
    options
}

pub(crate) async fn generate_plot_options(
    State(state): State<AppState>,
    Json(request): Json<PlotOptionsRequest>,
) -> Result<Json<Value>, ApiError> {
    let (title, body) = load_chapter_file(&state, &request.chapter_id).await?;
    let settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    let ctx_size = settings.ctx_size.unwrap_or(8192).clamp(2048, 32768);
    let team = read_team(&state.root).await;
    let chief = member_or_default(&team, "chief_editor");
    let outline = read_outline(&state.root).await;
    let chapter_outline = outline
        .chapters
        .get(&request.chapter_id)
        .cloned()
        .unwrap_or_default();
    let outline_text = outline_block(&chapter_outline);
    let bible = read_bible(&state.root).await;
    let (bible_limit, context_limit, _) = prompt_budget(ctx_size);
    let raw_context = if request.context.trim().is_empty() {
        body
    } else {
        request.context.clone()
    };
    let context = clean_llama_output(&raw_context);
    let context_trimmed = char_slice_tail(context.trim(), context_limit);
    let (lang_label, lang_rule) = language_spec(request.language.as_deref());

    let mut prompt = String::new();
    prompt.push_str("你是紙鳶工作室的專業創作團隊成員。直接輸出結果，不要解釋、不要 Markdown 圍欄。\n");
    prompt.push_str(&format!(
        "{lang_rule}\n[輸出語言]{lang_label}\n{}\n",
        role_block(&chief)
    ));
    prompt.push_str("[任務] 劇情推演：根據章綱、故事聖經與前文尾段，提出 3 個「下一幕劇情走向」選項。\n");
    prompt.push_str("要求：每個選項必須有明確的衝突點與代價；三個選項要有明顯差異（例如：正面衝突／情報反轉／關係破裂）；不要寫正文，只寫走向。\n");
    prompt.push_str("[只輸出 JSON 陣列] 格式：\n[{\"title\":\"8字內標題\",\"direction\":\"40字內走向\",\"conflict\":\"20字內衝突點\",\"hook\":\"20字內留下的鉤子\"}]\n");
    prompt.push_str(&format!(
        "[章節]{title}\n[章綱]\n{}\n",
        if outline_text.trim().is_empty() {
            "（尚未填寫；請依故事聖經與前文合理推演）"
        } else {
            outline_text.trim()
        }
    ));
    prompt.push_str(&format!(
        "[故事聖經節選]\n{}\n",
        truncate_chars(bible.trim(), bible_limit)
    ));
    prompt.push_str(&format!(
        "[前文與本章草稿尾段]\n{}\n",
        if context_trimmed.trim().is_empty() {
            "（本章尚未動筆）"
        } else {
            context_trimmed.trim()
        }
    ));
    if !request.brief.trim().is_empty() {
        prompt.push_str(&format!(
            "[使用者補充]\n{}\n",
            truncate_chars(request.brief.trim(), 400)
        ));
    }
    prompt.push_str("再次提醒：只輸出 3 個選項的 JSON 陣列，不要任何其他文字。\n[輸出]\n");

    let raw = run_llama(
        &state,
        &settings,
        &prompt,
        560,
        chief.temperature.clamp(0.5, 0.95),
        ctx_size,
    )
    .await?;
    let options = parse_plot_options(&raw);
    if options.is_empty() {
        return Err(ApiError::bad_request(format!(
            "總編沒有回傳可解析的劇情選項（JSON）。原始輸出節錄：{}",
            truncate_chars(raw.trim(), 240)
        )));
    }
    let created = now_seconds();
    let mut outline = read_outline(&state.root).await;
    outline.options.insert(
        request.chapter_id.clone(),
        PlotOptions {
            created,
            options: options.clone(),
            raw: truncate_chars(raw.trim(), 2000),
        },
    );
    persist_outline(&state.root, &outline).await?;
    Ok(Json(json!({
        "ok": true,
        "chapter_id": request.chapter_id,
        "options": options,
        "created": created,
    })))
}

pub(crate) async fn choose_plot_option(
    State(state): State<AppState>,
    Json(request): Json<PlotChooseRequest>,
) -> Result<Json<Value>, ApiError> {
    require_chapter(&state, &request.chapter_id).await?;
    let mut outline = read_outline(&state.root).await;
    let option = outline
        .options
        .get(&request.chapter_id)
        .and_then(|record| {
            record
                .options
                .iter()
                .find(|option| option.id == request.option_id)
        })
        .cloned()
        .ok_or_else(|| ApiError::bad_request("找不到這個劇情選項，請重新推演。"))?;
    let entry = outline
        .chapters
        .entry(request.chapter_id.clone())
        .or_default();
    entry.chosen_option = Some(option.clone());
    let saved = entry.clone();
    persist_outline(&state.root, &outline).await?;
    Ok(Json(json!({"ok": true, "chapter_id": request.chapter_id, "chosen_option": option, "outline": saved})))
}

// ---------------------------------------------------------------------------
// 毒舌責編：結構化退修單
// ---------------------------------------------------------------------------

fn normalize_severity(value: &str) -> String {
    let lower = value.trim().to_lowercase();
    if lower.contains("high") || lower.contains("高") || lower.contains("嚴重") || lower.contains("critical")
    {
        "high".to_owned()
    } else if lower.contains("low") || lower.contains("低") || lower.contains("minor") {
        "low".to_owned()
    } else {
        "medium".to_owned()
    }
}

fn parse_review_record(
    raw: &str,
    chapter_id: &str,
    chapter_title: &str,
    round: u32,
) -> Result<ReviewRecord, String> {
    let preview = || truncate_chars(raw.trim(), 200);
    let mut verdict_raw = String::new();
    let mut score_value: i64 = -1;
    let mut summary = String::new();
    let mut items: Vec<Value> = Vec::new();
    let parsed_object = json_slice(raw, '{', '}')
        .and_then(|slice| serde_json::from_str::<Value>(slice).ok())
        .filter(|value| value.is_object());
    if let Some(value) = parsed_object {
        verdict_raw = value_to_string(&value, &["verdict", "result", "decision"]);
        score_value = value
            .get("score")
            .and_then(|item| {
                item.as_i64()
                    .or_else(|| item.as_str().and_then(|text| text.trim().parse::<i64>().ok()))
            })
            .unwrap_or(-1);
        summary = value_to_string(&value, &["summary", "comment", "overall"]);
        for key in ["tickets", "issues", "items", "revisions", "problems"] {
            if let Some(array) = value.get(key).and_then(|item| item.as_array()) {
                items = array.clone();
                break;
            }
        }
    } else {
        // 少數模型會直接輸出 tickets 陣列，沒有外層物件。
        let slice = json_slice(raw, '[', ']').ok_or_else(preview)?;
        items = serde_json::from_str::<Vec<Value>>(slice).map_err(|_| preview())?;
    }

    let verdict_lower = verdict_raw.trim().to_lowercase();
    let pass = if !verdict_lower.is_empty() {
        matches!(
            verdict_lower.as_str(),
            "pass" | "passed" | "approve" | "approved" | "ok" | "publish" | "通過" | "通过" | "複核通過" | "复核通过" | "可出貨"
        )
    } else {
        items.is_empty() && (score_value < 0 || score_value >= 80)
    };
    let verdict = if pass { "pass" } else { "revise" }.to_owned();
    let score = if score_value < 0 {
        if pass { 82 } else { 55 }
    } else {
        score_value.clamp(0, 100) as i32
    };

    let mut tickets: Vec<Ticket> = Vec::new();
    for item in &items {
        if !item.is_object() {
            continue;
        }
        let kind = value_to_string(item, &["type", "category", "kind", "dimension"]);
        let severity = normalize_severity(&value_to_string(item, &["severity", "level", "priority"]));
        let location = value_to_string(item, &["location", "position", "paragraph", "where", "target"]);
        let quote = value_to_string(item, &["quote", "excerpt", "evidence", "text"]);
        let issue = value_to_string(item, &["issue", "problem", "description", "detail", "reason"]);
        let instruction = value_to_string(
            item,
            &["instruction", "fix", "suggestion", "advice", "revision", "action"],
        );
        if issue.is_empty() && instruction.is_empty() {
            continue;
        }
        tickets.push(Ticket {
            id: tickets.len() as u32 + 1,
            kind: if kind.is_empty() {
                "其他".to_owned()
            } else {
                truncate_chars(kind.trim(), 20)
            },
            severity,
            location: truncate_chars(location.trim(), 40),
            quote: truncate_chars(quote.trim(), 120),
            issue: truncate_chars(issue.trim(), 300),
            instruction: truncate_chars(instruction.trim(), 300),
        });
    }

    Ok(ReviewRecord {
        id: format!("rev-{}", now_millis()),
        chapter_id: chapter_id.to_owned(),
        chapter_title: chapter_title.to_owned(),
        created: now_seconds(),
        round,
        verdict,
        score,
        summary: truncate_chars(summary.trim(), 300),
        tickets,
        resolved_ids: Vec::new(),
        raw: truncate_chars(raw.trim(), 3000),
    })
}

#[allow(clippy::too_many_arguments)]
fn build_review_prompt(
    editor: &TeamMember,
    chapter_title: &str,
    body: &str,
    bible: &str,
    outline_text: &str,
    previous: Option<&ReviewRecord>,
    round: u32,
    lang_label: &str,
    lang_rule: &str,
    ctx_size: u32,
) -> String {
    let (body_limit, bible_limit) = review_budget(ctx_size);
    let body_block = if body.chars().count() > body_limit {
        format!(
            "{}\n…（後段省略，請只針對提供的內容審稿）",
            truncate_chars(body.trim(), body_limit)
        )
    } else {
        body.trim().to_owned()
    };
    let mut prompt = String::new();
    prompt.push_str("你是紙鳶工作室的專業審稿團隊成員。只輸出規定的 JSON，不要 markdown 圍欄、不要解釋。\n");
    prompt.push_str(&format!(
        "{lang_rule}\n[輸出語言]{lang_label}\n{}\n",
        role_block(editor)
    ));
    if round >= 2 {
        prompt.push_str("[任務] 修訂複核：這是依上一輪退修單修訂後的稿件。先逐一確認上一輪退修點是否真的解決；仍未解決者保留，並在 issue 開頭加「未解決：」；新出現的問題另列。\n");
        if let Some(previous) = previous.filter(|record| !record.tickets.is_empty()) {
            let previous_text = previous
                .tickets
                .iter()
                .map(|ticket| {
                    format!(
                        "- #{} [{}／{}] {}（段落：{}；修改指令：{}）",
                        ticket.id, ticket.kind, ticket.severity, ticket.issue, ticket.location, ticket.instruction
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            let rewritten = if previous.resolved_ids.is_empty() {
                "無".to_owned()
            } else {
                previous
                    .resolved_ids
                    .iter()
                    .map(|id| format!("#{id}"))
                    .collect::<Vec<_>>()
                    .join("、")
            };
            prompt.push_str(&format!(
                "[上一輪退修單]\n{}\n（已由主筆局部重寫的項目：{}）\n",
                truncate_chars(&previous_text, 900),
                rewritten
            ));
        }
    } else {
        prompt.push_str("[任務] 退修單：以毒舌責編標準審查以下章節。至少列出 3 個具體缺點（除非真的完美）；每個缺點都要有類型、嚴重度、段落位置、原文引用、問題、可執行修改指令。禁止只給籠統讚美。若章節開頭或結尾出現「等等…」等不承上啟下的佔位說詞，一律列為「文筆」問題，並以「刪除該段佔位說詞」為修改指令。\n");
    }
    prompt.push_str("[只輸出 JSON] 格式：{\"verdict\":\"revise\",\"score\":58,\"summary\":\"30字內總評\",\"tickets\":[{\"type\":\"節奏\",\"severity\":\"high\",\"location\":\"第2段\",\"quote\":\"原文10到30字\",\"issue\":\"具體問題\",\"instruction\":\"可直接執行的修改指令\"}]}\n");
    prompt.push_str("verdict 只填 revise 或 pass（可出貨才填 pass，pass 時 tickets 可為空陣列）；type 用：節奏／設定衝突／角色OOC／因果／鉤子／文筆／錯字／資訊量；severity 用 high／medium／low。\n");
    prompt.push_str("location 必須用「第N段」（以空行分段計算）或「開頭」「結尾」；quote 必須是正文中真實存在的原文。\n");
    prompt.push_str(&format!("[章節]{chapter_title}\n"));
    prompt.push_str(&format!(
        "[故事聖經節選]\n{}\n",
        truncate_chars(bible.trim(), bible_limit)
    ));
    if !outline_text.trim().is_empty() {
        prompt.push_str(&format!(
            "[本章章綱]\n{}\n",
            truncate_chars(outline_text.trim(), 600)
        ));
    }
    prompt.push_str(&format!("[待審正文（以空行分段）]\n{body_block}\n"));
    prompt.push_str("再次提醒：只輸出 JSON 物件，不要 markdown 圍欄或任何解釋。\n[輸出]\n");
    prompt
}

pub(crate) async fn review_tickets(
    State(state): State<AppState>,
    Json(request): Json<ReviewTicketsRequest>,
) -> Result<Json<Value>, ApiError> {
    let (chapter_title, file_body) = load_chapter_file(&state, &request.chapter_id).await?;
    let body = match request.content.as_deref() {
        Some(content) if !content.trim().is_empty() => strip_heading(content),
        _ => file_body,
    };
    if body.trim().is_empty() {
        return Err(ApiError::bad_request(
            "章節目前沒有正文，請先生成或寫下初稿。",
        ));
    }
    let settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    let ctx_size = settings.ctx_size.unwrap_or(8192).clamp(2048, 32768);
    let team = read_team(&state.root).await;
    let editor = member_or_default(&team, "harsh_editor");
    let round = request.round.clamp(1, 3);
    let previous = read_reviews(&state.root)
        .await
        .latest
        .get(&request.chapter_id)
        .cloned();
    let outline = read_outline(&state.root).await;
    let outline_text = outline
        .chapters
        .get(&request.chapter_id)
        .map(outline_block)
        .unwrap_or_default();
    let bible = read_bible(&state.root).await;
    let (lang_label, lang_rule) = language_spec(request.language.as_deref());
    let prompt = build_review_prompt(
        &editor,
        &chapter_title,
        &body,
        &bible,
        &outline_text,
        previous.as_ref(),
        round,
        &lang_label,
        &lang_rule,
        ctx_size,
    );
    let raw = run_llama(
        &state,
        &settings,
        &prompt,
        1100,
        editor.temperature.clamp(0.2, 0.7),
        ctx_size,
    )
    .await?;
    let record = parse_review_record(&raw, &request.chapter_id, &chapter_title, round)
        .map_err(|preview| {
            ApiError::bad_request(format!(
                "毒舌責編沒有回傳可解析的退修單（JSON）。原始輸出節錄：{preview}"
            ))
        })?;
    let mut reviews = read_reviews(&state.root).await;
    reviews
        .latest
        .insert(request.chapter_id.clone(), record.clone());
    reviews.history.push(record.clone());
    if reviews.history.len() > 300 {
        let overflow = reviews.history.len() - 300;
        reviews.history.drain(0..overflow);
    }
    persist_reviews(&state.root, &reviews).await?;
    Ok(Json(json!({
        "ok": true,
        "record": record,
        "review_summary": review_summary(&reviews),
    })))
}

// ---------------------------------------------------------------------------
// 主筆：依退修單「局部重寫」指定段落，其餘原文不動
// ---------------------------------------------------------------------------

fn split_paragraphs(body: &str) -> Vec<String> {
    let normalized = body.replace("\r\n", "\n");
    let mut paragraphs: Vec<String> = Vec::new();
    let mut current: Vec<&str> = Vec::new();
    for line in normalized.lines() {
        if line.trim().is_empty() {
            if !current.is_empty() {
                paragraphs.push(current.join("\n").trim().to_owned());
                current.clear();
            }
        } else {
            current.push(line.trim_end());
        }
    }
    if !current.is_empty() {
        paragraphs.push(current.join("\n").trim().to_owned());
    }
    paragraphs
        .into_iter()
        .filter(|paragraph| !paragraph.trim().is_empty())
        .collect()
}

fn normalize_for_match(text: &str) -> String {
    text.chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(|ch| ch.to_lowercase())
        .collect()
}

/// 解析「十一」「二十三」這類中文數字（只用於段落編號）。
fn cn_number(text: &str) -> Option<usize> {
    let mut total = 0usize;
    let mut current = 0usize;
    let mut any = false;
    for ch in text.chars() {
        let digit = match ch {
            '一' => 1,
            '二' | '兩' => 2,
            '三' => 3,
            '四' => 4,
            '五' => 5,
            '六' => 6,
            '七' => 7,
            '八' => 8,
            '九' => 9,
            _ => 0,
        };
        if ch == '十' {
            total += if current == 0 { 10 } else { current * 10 };
            current = 0;
            any = true;
        } else if digit > 0 {
            current = digit;
            any = true;
        }
    }
    any.then_some(total + current).filter(|value| *value > 0)
}

fn find_paragraph_number(location: &str) -> Option<usize> {
    if let Some(start) = location.find('第') {
        let rest = &location[start + '第'.len_utf8()..];
        if let Some(end) = rest.find('段') {
            let inner = &rest[..end];
            let digits: String = inner.chars().filter(|ch| ch.is_ascii_digit()).collect();
            if let Ok(number) = digits.parse::<usize>() {
                if number > 0 {
                    return Some(number);
                }
            }
            if let Some(number) = cn_number(inner) {
                return Some(number);
            }
        }
    }
    let lower = location.to_lowercase();
    for marker in ["段落", "paragraph", "para", "p"] {
        if let Some(position) = lower.find(marker) {
            if marker == "p"
                && position > 0
                && lower[..position]
                    .chars()
                    .last()
                    .is_some_and(|ch| ch.is_ascii_alphabetic())
            {
                continue;
            }
            let tail = &lower[position + marker.len()..];
            let digits: String = tail
                .trim_start_matches(|ch: char| {
                    ch.is_whitespace() || matches!(ch, ':' | '.' | '#' | '-' | '第' | ' ')
                })
                .chars()
                .take_while(|ch| ch.is_ascii_digit())
                .collect();
            if let Ok(number) = digits.parse::<usize>() {
                if number > 0 {
                    return Some(number);
                }
            }
        }
    }
    None
}

/// 用「第N段」與「原文引用」把退修單對應到真正的段落索引。
fn resolve_paragraph(paragraphs: &[String], ticket: &Ticket) -> Option<usize> {
    if paragraphs.is_empty() {
        return None;
    }
    let location = ticket.location.trim();
    let quote_norm = normalize_for_match(&ticket.quote);
    let located = find_paragraph_number(location).filter(|number| *number >= 1 && *number <= paragraphs.len());
    if let Some(number) = located {
        // 引用與第N段完全對不上時，先不信任段落編號，改用引用比對。
        let quote_matches = quote_norm.chars().count() < 4
            || normalize_for_match(&paragraphs[number - 1]).contains(&quote_norm);
        if quote_matches {
            return Some(number - 1);
        }
    }
    if quote_norm.chars().count() >= 4 {
        if let Some(index) = paragraphs
            .iter()
            .position(|paragraph| normalize_for_match(paragraph).contains(&quote_norm))
        {
            return Some(index);
        }
        let chars: Vec<char> = quote_norm.chars().collect();
        if chars.len() >= 6 {
            let grams: Vec<String> = chars
                .windows(4)
                .map(|window| window.iter().collect())
                .collect();
            let mut best: Option<(usize, usize)> = None;
            for (index, paragraph) in paragraphs.iter().enumerate() {
                let normalized = normalize_for_match(paragraph);
                let score = grams
                    .iter()
                    .filter(|gram| normalized.contains(gram.as_str()))
                    .count();
                if score >= 2 && best.is_none_or(|(_, best_score)| score > best_score) {
                    best = Some((index, score));
                }
            }
            if let Some((index, _)) = best {
                return Some(index);
            }
        }
    }
    if let Some(number) = located {
        return Some(number - 1);
    }
    let lower = location.to_lowercase();
    if location.contains("開頭") || lower.starts_with("start") {
        return Some(0);
    }
    if location.contains("結尾")
        || location.contains("章尾")
        || location.contains("結局")
        || lower.contains("end")
    {
        return Some(paragraphs.len() - 1);
    }
    None
}

fn strip_output_wrapper(raw: &str) -> String {
    let mut text = raw.trim().to_owned();
    if text.starts_with("```") {
        if let Some(position) = text.find('\n') {
            text = text[position + 1..].to_owned();
        }
        if let Some(position) = text.rfind("```") {
            text = text[..position].to_owned();
        }
    }
    let mut text = text.trim().to_owned();
    for prefix in [
        "修訂稿：",
        "修訂後：",
        "重寫後：",
        "修改後：",
        "重寫段落：",
        "修訂段落：",
        "輸出：",
    ] {
        while let Some(rest) = text.strip_prefix(prefix) {
            text = rest.trim_start().to_owned();
        }
    }
    text.trim().to_owned()
}

pub(crate) async fn review_revise(
    State(state): State<AppState>,
    Json(request): Json<ReviewReviseRequest>,
) -> Result<Json<Value>, ApiError> {
    let (chapter_title, _) = load_chapter_file(&state, &request.chapter_id).await?;
    let reviews = read_reviews(&state.root).await;
    let latest = reviews
        .latest
        .get(&request.chapter_id)
        .cloned()
        .ok_or_else(|| ApiError::bad_request("此章還沒有退修單，請先執行毒舌責編審稿。"))?;
    let resolved = latest.resolved_ids.clone();
    let wanted = request.ticket_ids.clone().filter(|ids| !ids.is_empty());
    let selected: Vec<Ticket> = latest
        .tickets
        .iter()
        .filter(|ticket| match &wanted {
            Some(ids) => ids.contains(&ticket.id),
            None => !resolved.contains(&ticket.id),
        })
        .cloned()
        .collect();
    if selected.is_empty() {
        return Err(ApiError::bad_request(
            "沒有可處理的退修點（可能已全部修過，或尚未勾選）。",
        ));
    }
    let body = strip_heading(&request.content);
    let mut paragraphs = split_paragraphs(&body);
    if paragraphs.is_empty() {
        return Err(ApiError::bad_request("章節目前沒有正文，無法局部重寫。"));
    }

    let mut targets: BTreeMap<usize, Vec<Ticket>> = BTreeMap::new();
    let mut skipped: Vec<Value> = Vec::new();
    for ticket in &selected {
        match resolve_paragraph(&paragraphs, ticket) {
            Some(index) => targets.entry(index).or_default().push(ticket.clone()),
            None => skipped.push(json!({
                "ticket_id": ticket.id,
                "issue": ticket.issue,
                "reason": "退修單沒有可定位的「第N段」或原文引用，找不到對應段落。"
            })),
        }
    }
    if targets.is_empty() {
        let first_issue = skipped
            .first()
            .and_then(|item| item["issue"].as_str())
            .map(|issue| format!("第一條：{issue}"))
            .unwrap_or_default();
        return Err(ApiError::bad_request(format!(
            "退修單的段落位置與原文引用都無法對應到正文段落，請重新產生退修單（需含『第N段』或原文引用）。{first_issue}"
        )));
    }

    let settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    let ctx_size = settings.ctx_size.unwrap_or(8192).clamp(2048, 32768);
    let team = read_team(&state.root).await;
    let writer = member_or_default(&team, "lead_writer");
    let bible = read_bible(&state.root).await;
    let outline = read_outline(&state.root).await;
    let outline_text = outline
        .chapters
        .get(&request.chapter_id)
        .map(outline_block)
        .unwrap_or_default();
    let (bible_limit, context_limit, _) = prompt_budget(ctx_size);
    let (lang_label, lang_rule) = language_spec(request.language.as_deref());

    let mut changes: Vec<Value> = Vec::new();
    let mut failures: Vec<Value> = Vec::new();
    let mut applied_ids: Vec<u32> = Vec::new();
    for (index, tickets) in &targets {
        let index = *index;
        let original = paragraphs[index].clone();
        let neighbor_limit = (context_limit / 3).max(250);
        let previous = if index > 0 {
            format!(
                "【前一段（只讀，不要重寫）】\n{}\n",
                char_slice_tail(paragraphs[index - 1].trim(), neighbor_limit)
            )
        } else {
            String::new()
        };
        let next = if index + 1 < paragraphs.len() {
            format!(
                "【下一段（只讀，不要重寫）】\n{}\n",
                truncate_chars(paragraphs[index + 1].trim(), neighbor_limit)
            )
        } else {
            String::new()
        };
        let ticket_lines = tickets
            .iter()
            .map(|ticket| {
                format!(
                    "- #{} [{}／{}] 問題：{}；修改指令：{}",
                    ticket.id,
                    if ticket.kind.is_empty() { "其他" } else { &ticket.kind },
                    ticket.severity,
                    ticket.issue,
                    ticket.instruction
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        let mut prompt = String::new();
        prompt.push_str("你是紙鳶工作室的專業創作團隊成員。直接輸出重寫後的段落，不要解釋、不要 Markdown 圍欄。\n");
        prompt.push_str(&format!(
            "{lang_rule}\n[輸出語言]{lang_label}\n{}\n",
            role_block(&writer)
        ));
        prompt.push_str("[任務] 局部重寫：只重寫被退修的那一段，解決退修單指出的問題。保留角色、視角、時態、情節功能與段落長度（與原段相近）；不要輸出整章、不要輸出其他段落、不要解釋。\n");
        prompt.push_str(&format!(
            "[故事聖經節選]\n{}\n",
            truncate_chars(bible.trim(), bible_limit.min(1000))
        ));
        if !outline_text.trim().is_empty() {
            prompt.push_str(&format!(
                "[本章章綱]\n{}\n",
                truncate_chars(outline_text.trim(), 500)
            ));
        }
        prompt.push_str(&format!(
            "[待重寫段落位置] 第{}段（共{}段）\n{}{}[退修單]\n{}\n[原段落]\n{}\n",
            index + 1,
            paragraphs.len(),
            previous,
            next,
            ticket_lines,
            original
        ));
        prompt.push_str("再次提醒：只輸出重寫後的這一段正文，不要標題、不要解釋、不要引號。\n[輸出]\n");

        let n_predict = ((count_non_ws(&original) as f32) * 1.9 + 140.0)
            .round()
            .clamp(220.0, 1000.0) as i32;
        let temperature = (writer.temperature - 0.12).clamp(0.35, 0.9);
        match run_llama(&state, &settings, &prompt, n_predict, temperature, ctx_size).await {
            Ok(raw) => {
                let revised = strip_output_wrapper(&raw);
                if revised.is_empty() {
                    failures.push(json!({
                        "paragraph_index": index,
                        "ticket_ids": tickets.iter().map(|ticket| ticket.id).collect::<Vec<_>>(),
                        "reason": "模型沒有輸出重寫段落。"
                    }));
                    continue;
                }
                paragraphs[index] = revised.clone();
                let ids: Vec<u32> = tickets.iter().map(|ticket| ticket.id).collect();
                applied_ids.extend(ids.iter().copied());
                changes.push(json!({
                    "paragraph_index": index,
                    "ticket_ids": ids,
                    "before": original,
                    "after": revised,
                }));
            }
            Err(error) => {
                failures.push(json!({
                    "paragraph_index": index,
                    "ticket_ids": tickets.iter().map(|ticket| ticket.id).collect::<Vec<_>>(),
                    "reason": error.message,
                }));
            }
        }
    }
    if applied_ids.is_empty() {
        let reason = failures
            .first()
            .and_then(|item| item["reason"].as_str())
            .unwrap_or("未知錯誤")
            .to_owned();
        return Err(ApiError::bad_request(format!("局部重寫全部失敗：{reason}")));
    }

    let revision = strip_placeholder_dialogue(&paragraphs.join("\n\n"));
    let mut updated_record = latest.clone();
    for id in &applied_ids {
        if !updated_record.resolved_ids.contains(id) {
            updated_record.resolved_ids.push(*id);
        }
    }
    let mut latest_reviews = read_reviews(&state.root).await;
    if let Some(entry) = latest_reviews.latest.get_mut(&request.chapter_id) {
        if entry.id == updated_record.id {
            *entry = updated_record.clone();
        }
    }
    if let Some(entry) = latest_reviews
        .history
        .iter_mut()
        .rev()
        .find(|record| record.id == updated_record.id)
    {
        *entry = updated_record.clone();
    }
    persist_reviews(&state.root, &latest_reviews).await?;

    let mut all_skipped = skipped;
    all_skipped.extend(failures);
    Ok(Json(json!({
        "ok": true,
        "revision": revision,
        "changes": changes,
        "skipped": all_skipped,
        "applied_ticket_ids": applied_ids,
        "title": chapter_title,
        "record": updated_record,
    })))
}

// ---------------------------------------------------------------------------
// 設定師：從章節提取新設定，產出「建議更新檔」而不是直接改聖經
// ---------------------------------------------------------------------------

fn normalize_lore_category(value: &str) -> String {
    let trimmed = value.trim();
    let lower = trimmed.to_lowercase();
    if trimmed.is_empty() {
        "設定".to_owned()
    } else if trimmed.contains("伏筆") || lower.contains("foreshadow") {
        "伏筆".to_owned()
    } else if trimmed.contains("時間") || lower.contains("time") {
        "時間線".to_owned()
    } else if trimmed.contains("人物") || trimmed.contains("角色") || lower.contains("char") {
        "人物".to_owned()
    } else if trimmed.contains("道具") || trimmed.contains("物品") || lower.contains("item") {
        "道具".to_owned()
    } else if trimmed.contains("地點") || trimmed.contains("場景") || lower.contains("place") || lower.contains("location") {
        "地點".to_owned()
    } else if trimmed.contains("規則") || trimmed.contains("設定") || lower.contains("rule") {
        "規則".to_owned()
    } else {
        truncate_chars(trimmed, 12)
    }
}

fn parse_lore_response(raw: &str) -> Result<(String, Vec<LoreEntry>), String> {
    let preview = || truncate_chars(raw.trim(), 200);
    let mut summary = String::new();
    let mut items: Vec<Value> = Vec::new();
    let object = json_slice(raw, '{', '}')
        .and_then(|slice| serde_json::from_str::<Value>(slice).ok())
        .filter(|value| value.is_object());
    if let Some(value) = object {
        summary = value_to_string(&value, &["summary", "overview", "comment"]);
        for key in ["entries", "updates", "items", "settings", "lore"] {
            if let Some(array) = value.get(key).and_then(|item| item.as_array()) {
                items = array.clone();
                break;
            }
        }
    } else {
        let slice = json_slice(raw, '[', ']').ok_or_else(preview)?;
        items = serde_json::from_str::<Vec<Value>>(slice).map_err(|_| preview())?;
    }
    let mut entries: Vec<LoreEntry> = Vec::new();
    for item in &items {
        if !item.is_object() {
            continue;
        }
        let category = value_to_string(item, &["category", "type", "kind"]);
        let name = value_to_string(item, &["name", "subject", "who", "title"]);
        let fact = value_to_string(item, &["fact", "change", "description", "content", "detail"]);
        let evidence = value_to_string(item, &["evidence", "quote", "source", "basis"]);
        if fact.is_empty() {
            continue;
        }
        entries.push(LoreEntry {
            category: normalize_lore_category(&category),
            name: truncate_chars(name.trim(), 40),
            fact: truncate_chars(fact.trim(), 240),
            evidence: truncate_chars(evidence.trim(), 120),
        });
    }
    entries.truncate(10);
    Ok((truncate_chars(summary.trim(), 120), entries))
}

pub(crate) async fn extract_lore(
    State(state): State<AppState>,
    Json(request): Json<LoreExtractRequest>,
) -> Result<Json<Value>, ApiError> {
    let (title, file_body) = load_chapter_file(&state, &request.chapter_id).await?;
    let body = match request.content.as_deref() {
        Some(content) if !content.trim().is_empty() => strip_heading(content),
        _ => file_body,
    };
    if body.trim().is_empty() {
        return Err(ApiError::bad_request("章節目前沒有正文，無法提取設定。"));
    }
    let settings = state.settings.lock().map_err(ApiError::internal)?.clone();
    let ctx_size = settings.ctx_size.unwrap_or(8192).clamp(2048, 32768);
    let team = read_team(&state.root).await;
    let keeper = member_or_default(&team, "lore_keeper");
    let bible = read_bible(&state.root).await;
    let (bible_limit, _, _) = prompt_budget(ctx_size);
    let (body_limit, _) = review_budget(ctx_size);
    let (lang_label, lang_rule) = language_spec(request.language.as_deref());
    let body_block = truncate_chars(body.trim(), body_limit);

    let mut prompt = String::new();
    prompt.push_str("你是紙鳶工作室的專業團隊成員。只輸出規定的 JSON，不要 markdown 圍欄、不要解釋。\n");
    prompt.push_str(&format!(
        "{lang_rule}\n[輸出語言]{lang_label}\n{}\n",
        role_block(&keeper)
    ));
    prompt.push_str("[任務] 設定提取：閱讀章節正文，只提取「故事聖經尚未記載或需要更新」的新設定。category 限：人物／道具／地點／時間線／規則／伏筆；name 寫名稱；fact 用 30 字內寫出對後續有約束力的新事實；evidence 引用原文 10 到 25 字。沒有新設定就回傳空陣列，不要硬湊。\n");
    prompt.push_str("[只輸出 JSON] 格式：{\"summary\":\"30字內摘要\",\"entries\":[{\"category\":\"人物\",\"name\":\"名稱\",\"fact\":\"新事實\",\"evidence\":\"原文引用\"}]}\n");
    prompt.push_str(&format!("[章節]{title}\n"));
    prompt.push_str(&format!(
        "[故事聖經節錄]\n{}\n",
        truncate_chars(bible.trim(), bible_limit)
    ));
    prompt.push_str(&format!("[章節正文]\n{body_block}\n"));
    prompt.push_str("再次提醒：只輸出 JSON 物件，entries 最多 8 條。\n[輸出]\n");

    let raw = run_llama(
        &state,
        &settings,
        &prompt,
        900,
        keeper.temperature.clamp(0.15, 0.5),
        ctx_size,
    )
    .await?;
    let (summary, entries) = parse_lore_response(&raw).map_err(|preview| {
        ApiError::bad_request(format!(
            "設定師沒有回傳可解析的 JSON。原始輸出節錄：{preview}"
        ))
    })?;
    if entries.is_empty() {
        return Ok(Json(json!({
            "ok": true,
            "suggestion": Value::Null,
            "message": "設定師沒有找到需要新增的設定（可能都已在故事聖經中）。",
        })));
    }
    let suggestion = LoreSuggestion {
        id: format!("lore-{}", now_millis()),
        chapter_id: request.chapter_id.clone(),
        chapter_title: title,
        created: now_seconds(),
        status: "pending".to_owned(),
        summary,
        entries,
        raw: truncate_chars(raw.trim(), 3000),
    };
    let mut lore = read_lore(&state.root).await;
    lore.suggestions.push(suggestion.clone());
    while lore.suggestions.len() > 60 {
        if let Some(position) = lore
            .suggestions
            .iter()
            .position(|item| item.status != "pending")
        {
            lore.suggestions.remove(position);
        } else {
            lore.suggestions.remove(0);
        }
    }
    persist_lore(&state.root, &lore).await?;
    let pending: Vec<LoreSuggestion> = lore
        .suggestions
        .into_iter()
        .filter(|item| item.status == "pending")
        .collect();
    Ok(Json(json!({
        "ok": true,
        "suggestion": suggestion,
        "lore_pending": pending,
    })))
}

pub(crate) async fn apply_lore(
    State(state): State<AppState>,
    Json(request): Json<LoreApplyRequest>,
) -> Result<Json<Value>, ApiError> {
    let mut lore = read_lore(&state.root).await;
    let index = lore
        .suggestions
        .iter()
        .position(|item| item.id == request.id)
        .ok_or_else(|| ApiError::bad_request("找不到這筆設定提案（可能已處理）。"))?;
    if lore.suggestions[index].status != "pending" {
        return Err(ApiError::bad_request("這筆設定提案已處理過。"));
    }
    let suggestion = lore.suggestions[index].clone();
    let chosen: Vec<LoreEntry> = match request.indexes {
        Some(indexes) if !indexes.is_empty() => indexes
            .into_iter()
            .filter_map(|entry_index| suggestion.entries.get(entry_index).cloned())
            .collect(),
        _ => suggestion.entries.clone(),
    };
    if chosen.is_empty() {
        return Err(ApiError::bad_request("請至少勾選一條要寫入故事聖經的設定。"));
    }

    let mut bible = read_bible(&state.root).await;
    if !bible.trim_end().is_empty() {
        bible = format!("{}\n", bible.trim_end());
    }
    let chapter_title = if suggestion.chapter_title.trim().is_empty() {
        "未命名章節"
    } else {
        suggestion.chapter_title.trim()
    };
    bible.push_str(&format!(
        "\n## 設定補充｜{}（{}）\n",
        chapter_title,
        date_key_from_secs(suggestion.created)
    ));
    if !suggestion.summary.trim().is_empty() {
        bible.push_str(&format!("> 設定師摘要：{}\n", suggestion.summary.trim()));
    }
    for entry in &chosen {
        let name = if entry.name.trim().is_empty() {
            "未命名".to_owned()
        } else {
            entry.name.trim().to_owned()
        };
        let evidence = if entry.evidence.trim().is_empty() {
            String::new()
        } else {
            format!("（依據：{}）", entry.evidence.trim())
        };
        bible.push_str(&format!(
            "- **【{}】{}**：{}{}\n",
            entry.category, name, entry.fact, evidence
        ));
    }
    fs::write(state.root.join("bible.md"), &bible)
        .await
        .map_err(ApiError::internal)?;
    lore.suggestions[index].status = "applied".to_owned();
    persist_lore(&state.root, &lore).await?;
    let pending: Vec<LoreSuggestion> = lore
        .suggestions
        .into_iter()
        .filter(|item| item.status == "pending")
        .collect();
    Ok(Json(json!({
        "ok": true,
        "bible": bible,
        "applied": chosen.len(),
        "lore_pending": pending,
    })))
}

pub(crate) async fn dismiss_lore(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let mut lore = read_lore(&state.root).await;
    let entry = lore
        .suggestions
        .iter_mut()
        .find(|item| item.id == id)
        .ok_or_else(|| ApiError::bad_request("找不到這筆設定提案（可能已處理）。"))?;
    entry.status = "dismissed".to_owned();
    persist_lore(&state.root, &lore).await?;
    let pending: Vec<LoreSuggestion> = lore
        .suggestions
        .into_iter()
        .filter(|item| item.status == "pending")
        .collect();
    Ok(Json(json!({"ok": true, "lore_pending": pending})))
}

// ---------------------------------------------------------------------------
// 營運追蹤 KPI：目標、伏筆追蹤、角色狀態
// ---------------------------------------------------------------------------

pub(crate) async fn save_tracker_goals(
    State(state): State<AppState>,
    Json(request): Json<GoalsRequest>,
) -> Result<Json<Value>, ApiError> {
    let mut tracker = read_tracker(&state.root).await;
    tracker.daily_goal = request.daily_goal.clamp(300, 20_000);
    tracker.book_goal = request.book_goal.clamp(1_000, 10_000_000);
    persist_tracker(&state.root, &tracker).await?;
    Ok(Json(json!({
        "ok": true,
        "daily_goal": tracker.daily_goal,
        "book_goal": tracker.book_goal,
        "tracker": tracker,
    })))
}

pub(crate) async fn save_foreshadow(
    State(state): State<AppState>,
    Json(request): Json<ForeshadowRequest>,
) -> Result<Json<Value>, ApiError> {
    let title = request.title.trim().to_owned();
    if title.is_empty() || title.chars().count() > 120 {
        return Err(ApiError::bad_request("伏筆標題必填，且需在 120 字以內。"));
    }
    let mut tracker = read_tracker(&state.root).await;
    let now = now_seconds();
    let id = request
        .id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let existing = id
        .as_ref()
        .and_then(|wanted| tracker.foreshadowing.iter().position(|item| &item.id == wanted));
    let normalized_status = request
        .status
        .as_deref()
        .map(|value| match value.trim() {
            "paid" | "已回收" | "回收" => "paid",
            "dropped" | "棄置" | "放棄" => "dropped",
            _ => "open",
        }
        .to_owned());
    let saved = if let Some(index) = existing {
        let item = &mut tracker.foreshadowing[index];
        item.title = title;
        item.planted_chapter = truncate_chars(request.planted_chapter.trim(), 120);
        item.planted_chapter_id = request.planted_chapter_id.trim().to_owned();
        item.note = truncate_chars(request.note.trim(), 800);
        item.payoff_chapter = truncate_chars(request.payoff_chapter.trim(), 120);
        if let Some(status) = normalized_status {
            item.status = status;
        }
        item.updated = now;
        item.clone()
    } else {
        let item = Foreshadow {
            id: format!("fs-{}", now_millis()),
            title,
            planted_chapter: truncate_chars(request.planted_chapter.trim(), 120),
            planted_chapter_id: request.planted_chapter_id.trim().to_owned(),
            note: truncate_chars(request.note.trim(), 800),
            status: normalized_status.unwrap_or_else(|| "open".to_owned()),
            payoff_chapter: truncate_chars(request.payoff_chapter.trim(), 120),
            created: now,
            updated: now,
        };
        tracker.foreshadowing.push(item.clone());
        item
    };
    persist_tracker(&state.root, &tracker).await?;
    Ok(Json(json!({
        "ok": true,
        "item": saved,
        "foreshadowing": tracker.foreshadowing,
    })))
}

pub(crate) async fn delete_foreshadow(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let mut tracker = read_tracker(&state.root).await;
    let before = tracker.foreshadowing.len();
    tracker.foreshadowing.retain(|item| item.id != id);
    if tracker.foreshadowing.len() == before {
        return Err(ApiError::bad_request(format!("找不到伏筆：{id}")));
    }
    persist_tracker(&state.root, &tracker).await?;
    Ok(Json(json!({
        "ok": true,
        "foreshadowing": tracker.foreshadowing,
    })))
}

pub(crate) async fn save_tracker_character(
    State(state): State<AppState>,
    Json(request): Json<CharacterRequest>,
) -> Result<Json<Value>, ApiError> {
    let name = request.name.trim().to_owned();
    if name.is_empty() || name.chars().count() > 60 {
        return Err(ApiError::bad_request("角色名稱必填，且需在 60 字以內。"));
    }
    let mut tracker = read_tracker(&state.root).await;
    let now = now_seconds();
    let id = request
        .id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned);
    let existing = id
        .as_ref()
        .and_then(|wanted| tracker.characters.iter().position(|item| &item.id == wanted));
    let affection = request.affection.clamp(-100, 100);
    let saved = if let Some(index) = existing {
        let item = &mut tracker.characters[index];
        item.name = name;
        item.role = truncate_chars(request.role.trim(), 80);
        item.status = truncate_chars(request.status.trim(), 200);
        item.affection = affection;
        item.notes = truncate_chars(request.notes.trim(), 800);
        item.updated = now;
        item.clone()
    } else {
        let item = TrackerCharacter {
            id: format!("char-{}", now_millis()),
            name,
            role: truncate_chars(request.role.trim(), 80),
            status: truncate_chars(request.status.trim(), 200),
            affection,
            notes: truncate_chars(request.notes.trim(), 800),
            updated: now,
        };
        tracker.characters.push(item.clone());
        item
    };
    persist_tracker(&state.root, &tracker).await?;
    Ok(Json(json!({
        "ok": true,
        "item": saved,
        "characters": tracker.characters,
    })))
}

pub(crate) async fn delete_tracker_character(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let mut tracker = read_tracker(&state.root).await;
    let before = tracker.characters.len();
    tracker.characters.retain(|item| item.id != id);
    if tracker.characters.len() == before {
        return Err(ApiError::bad_request(format!("找不到角色：{id}")));
    }
    persist_tracker(&state.root, &tracker).await?;
    Ok(Json(json!({
        "ok": true,
        "characters": tracker.characters,
    })))
}


