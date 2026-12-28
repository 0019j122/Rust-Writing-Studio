import { isGeminiConfigured } from "./gemini-engine.ts";
import {
  countNonWs,
  nowSeconds,
  personaLeakPhrases,
  truncateChars,
} from "./studio.ts";
import type {
  Chapter,
  LoreData,
  OutlineData,
  ReviewsData,
  Settings,
  TeamMember,
  TrackerData,
} from "./studio.ts";

export interface AuditCheck {
  id: string;
  category: string;
  title: string;
  ok: boolean;
  severity: "pass" | "info" | "warn" | "error";
  detail: string;
  chapter_id: string | null;
  action: { label: string; page: string } | null;
}

function makePass(
  id: string,
  category: string,
  title: string,
  detail: string,
  actionLabel = "",
  actionPage = ""
): AuditCheck {
  return {
    id,
    category,
    title,
    ok: true,
    severity: "pass",
    detail,
    chapter_id: null,
    action: actionPage ? { label: actionLabel, page: actionPage } : null,
  };
}

function makeIssue(
  id: string,
  category: string,
  severity: "info" | "warn" | "error",
  title: string,
  detail: string,
  actionLabel: string,
  actionPage: string,
  chapterId: string | null = null
): AuditCheck {
  return {
    id,
    category,
    title,
    ok: false,
    severity,
    detail,
    chapter_id: chapterId,
    action: actionPage ? { label: actionLabel, page: actionPage } : null,
  };
}

function looksLikeBible(content: string): boolean {
  return (
    content.includes("## 一句話賣點") &&
    (content.includes("## 世界觀") || content.includes("## 商業章節規格"))
  );
}

function repeatedParagraphs(content: string): number {
  const seen = new Map<string, number>();
  for (const block of content.replace(/\r\n/g, "\n").split(/\n{2,}/)) {
    const key = block.replace(/\s+/g, "");
    if (Array.from(key).length < 18) continue;
    seen.set(key, (seen.get(key) || 0) + 1);
  }
  let dups = 0;
  for (const count of seen.values()) {
    if (count > 1) dups += count - 1;
  }
  return dups;
}

export function buildAuditReport(input: {
  settings: Settings;
  bible: string;
  chapters: Chapter[];
  team: TeamMember[];
  outline: OutlineData;
  reviews: ReviewsData;
  lore: LoreData;
  tracker: TrackerData;
  llamaServerOnline?: boolean;
}) {
  const { settings, bible, chapters, team, outline, reviews, lore, tracker, llamaServerOnline } = input;
  const checks: AuditCheck[] = [];

  // 1. Engine readiness
  const geminiReady = isGeminiConfigured();
  const localBackend = settings.local_backend === "cli" ? "cli" : "server";
  const localModelSet = Boolean(settings.model_path && settings.model_path.trim());
  const engineMode = settings.ai_engine === "local" ? "local" : "gemini";
  if (engineMode === "gemini" && geminiReady) {
    checks.push(
      makePass("engine-ready", "產線準備", "Gemini 雲端引擎就緒", `目前啟用伺服器端 Gemini（${settings.gemini_model || "gemini-helium"}）雙層路由。`, "管理引擎", "integrations")
    );
  } else if (engineMode === "local" && localBackend === "server" && llamaServerOnline) {
    checks.push(
      makePass("engine-ready", "產線準備", "llama-server 常駐引擎就緒", `已連線至 ${settings.llama_server_url || "http://127.0.0.1:8080"}（支援 KV Cache 重用）。`, "管理引擎", "integrations")
    );
  } else if (engineMode === "local" && localBackend === "cli" && localModelSet) {
    checks.push(
      makePass("engine-ready", "產線準備", "本機 llama-cli 模型就緒", `已設定 GGUF：${settings.model_path}`, "管理引擎", "integrations")
    );
  } else if (engineMode === "local" && localBackend === "server") {
    checks.push(
      makeIssue(
        "engine-ready",
        "產線準備",
        "error",
        "尚未連線至本機 llama-server",
        `無法連線 ${settings.llama_server_url || "http://127.0.0.1:8080"}。請先啟動 llama-server，或於「模型與硬體」改用 llama-cli / 雲端 Gemini 引擎。`,
        "前往設定",
        "integrations"
      )
    );
  } else {
    checks.push(
      makeIssue(
        "engine-ready",
        "產線準備",
        "error",
        engineMode === "gemini" ? "Gemini 金鑰尚未設定" : "尚未設定本機 GGUF 模型",
        engineMode === "gemini"
          ? "請在 AI Studio Settings > Secrets 設定 GEMINI_API_KEY，或於「模型與硬體」切換至本機 llama-server / GGUF。"
          : "請在「模型與硬體」選擇 GGUF 模型路徑，或切換至 llama-server / 雲端 Gemini 模式。",
        "前往設定",
        "integrations"
      )
    );
  }

  // 2. Story bible readiness
  const bibleTrim = bible.trim();
  const bibleWords = countNonWs(bibleTrim);
  if (bibleWords < 40 || bibleTrim.includes("作品聖經（模板）")) {
    checks.push(
      makeIssue("bible-ready", "產線準備", "warn", "故事聖經尚未完成", `目前約 ${bibleWords} 字，建議補齊世界觀、主角與商業章節規格。`, "編輯聖經", "bible")
    );
  } else {
    checks.push(
      makePass("bible-ready", "產線準備", "故事聖經已就緒", `共 ${bibleWords} 字，生成與審稿會自動聚焦注入。`, "查看聖經", "bible")
    );
  }

  // 3. Chapter quality & persona leak checks
  const leakPhrases = personaLeakPhrases(team);
  let dupTotal = 0;
  let leakTotal = 0;
  let bibleInChapter = 0;
  for (const ch of chapters) {
    if (looksLikeBible(ch.content)) {
      bibleInChapter++;
      checks.push(
        makeIssue(`bible-misplaced-${ch.id}`, "內容品質", "warn", `章節「${truncateChars(ch.title, 20)}」疑似是故事聖經`, "偵測到「一句話賣點／世界觀」等聖經標題，建議移回故事聖經頁。", "開啟章節", "write", ch.id)
      );
    }
    const dups = repeatedParagraphs(ch.content);
    if (dups > 0) {
      dupTotal += dups;
      checks.push(
        makeIssue(`dup-${ch.id}`, "內容品質", "warn", `「${truncateChars(ch.title, 20)}」含 ${dups} 處重複段落`, "建議檢查並移除重複生成或複製的段落。", "前往修稿", "write", ch.id)
      );
    }
    const hitLeaks = leakPhrases.filter((p) => p && ch.content.includes(p));
    if (hitLeaks.length > 0) {
      leakTotal += hitLeaks.length;
      checks.push(
        makeIssue(`leak-${ch.id}`, "內容品質", "error", `「${truncateChars(ch.title, 20)}」疑似外洩員工口頭禪`, `命中：${hitLeaks.join("、")}`, "前往清除", "write", ch.id)
      );
    }
    if (ch.status === "final" && ch.words < 800) {
      checks.push(
        makeIssue(`short-final-${ch.id}`, "內容品質", "info", `定稿「${truncateChars(ch.title, 20)}」字數偏少`, `僅 ${ch.words} 字，商業輕小說單章建議 1,500–2,500 字。`, "檢查章節", "write", ch.id)
      );
    }
  }
  if (dupTotal === 0) checks.push(makePass("dup-none", "內容品質", "無重複段落", "所有章節均未偵測到重複段落。"));
  if (leakTotal === 0) checks.push(makePass("leak-none", "內容品質", "無員工口頭禪外洩", "正文均未發現角色口頭禪殘留。"));

  // 4. Outline coverage
  const outlinedCount = chapters.filter((ch) => {
    const o = outline.chapters[ch.id];
    return o && (o.goal || o.turn || o.hook || (o.beats && o.beats.length > 0));
  }).length;
  if (chapters.length > 0 && outlinedCount < chapters.length) {
    checks.push(
      makeIssue("outline-gap", "檢討流程", "info", `尚有 ${chapters.length - outlinedCount} 章未填寫章綱`, "建議先補章綱，生成時才會自動注入目標、轉折與鉤子。", "前往大綱", "outline")
    );
  } else if (chapters.length > 0) {
    checks.push(makePass("outline-full", "檢討流程", "章綱覆蓋完整", `全部 ${chapters.length} 章皆有章綱。`, "檢視大綱", "outline"));
  }

  // 5. Unresolved tickets
  let unresolvedCount = 0;
  for (const ch of chapters) {
    const rec = reviews.latest[ch.id];
    if (!rec) continue;
    const resolved = new Set(rec.resolved_ids || []);
    const open = (rec.tickets || []).filter((t) => t.id === 0 || !resolved.has(t.id)).length;
    unresolvedCount += open;
  }
  if (unresolvedCount > 0) {
    checks.push(
      makeIssue("tickets-open", "檢討流程", "warn", `尚有 ${unresolvedCount} 筆未解退修單`, "請到讀稿室勾選局部重寫並複核後再定稿。", "開啟讀稿室", "review")
    );
  } else {
    checks.push(makePass("tickets-clear", "檢討流程", "退修單已清零", "目前無待處理的退修項目。", "開啟讀稿室", "review"));
  }

  // 6. Lore suggestions
  const pendingLore = (lore.suggestions || []).filter((s) => s.status === "pending").length;
  if (pendingLore > 0) {
    checks.push(
      makeIssue("lore-pending", "資料一致性", "info", `設定師有 ${pendingLore} 筆待審提案`, "請至故事聖經頁審核並決定是否回寫。", "前往審核", "bible")
    );
  }

  // 7. Governance checks
  const coreIds = ["chief_editor", "lead_writer", "lore_keeper", "harsh_editor"];
  const missingCore = coreIds.filter((id) => !team.some((m) => m.id === id));
  if (missingCore.length > 0) {
    checks.push(
      makeIssue("core-missing", "公司治理", "error", "缺少核心職務", `缺少：${missingCore.join("、")}`, "調整編制", "team")
    );
  } else {
    checks.push(makePass("core-ok", "公司治理", "核心四部編制齊全", "總編、主筆、設定師、毒舌責編皆在線。", "檢視編制", "team"));
  }
  const juryCount = team.filter((m) => !m.core && m.permissions.includes("review")).length;
  if (juryCount < 2) {
    checks.push(
      makeIssue("jury-low", "公司治理", "info", "讀者陪審團人數偏少", `目前僅 ${juryCount} 位非核心審稿員，建議至少 2–4 位。`, "擴充陪審團", "team")
    );
  } else {
    checks.push(makePass("jury-ok", "公司治理", "陪審團人數充足", `目前共 ${juryCount} 位可參與陪審團獨立審稿。`, "檢視編制", "team"));
  }
  const conflictMembers = team.filter(
    (m) => !m.core && m.permissions.includes("draft") && m.permissions.includes("review")
  );
  if (conflictMembers.length > 0) {
    checks.push(
      makeIssue(
        "player-ref",
        "公司治理",
        "warn",
        "發現「球員兼裁判」權限風險",
        `非核心成員同時擁有撰稿與審稿權：${conflictMembers.map((m) => m.name).join("、")}`,
        "調整權限",
        "team"
      )
    );
  }

  const errors = checks.filter((c) => c.severity === "error").length;
  const warnings = checks.filter((c) => c.severity === "warn").length;
  const infos = checks.filter((c) => c.severity === "info").length;
  const passed = checks.filter((c) => c.ok).length;
  const total = checks.length;
  const score = Math.max(0, Math.min(100, 100 - errors * 18 - warnings * 8 - infos * 3));
  const grade = score >= 90 ? "A" : score >= 75 ? "B" : score >= 60 ? "C" : score >= 45 ? "D" : "E";

  return {
    score,
    grade,
    generated_at: nowSeconds(),
    summary: { total, passed, errors, warnings, infos },
    metrics: {
      chapters: chapters.length,
      finals: chapters.filter((c) => c.status === "final").length,
      bible_words: bibleWords,
      outlined_chapters: outlinedCount,
      unresolved_tickets: unresolvedCount,
      pending_lore: pendingLore,
      repeated_paragraphs: dupTotal,
      persona_leaks: leakTotal,
      misplaced_bibles: bibleInChapter,
      open_foreshadowing: (tracker.foreshadowing || []).filter((f) => f.status === "open").length,
    },
    checks,
  };
}
