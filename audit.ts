import {
  listChapters,
  readBible,
  readChatRooms,
  readLorePending,
  readOutlines,
  readSettings,
  readTeam,
  readTracker,
  latestReviewsSummary,
  nowSec,
} from "./studio.js";
import { getExternalApiStatus, isGeminiConfigured } from "./gemini-engine.js";

export interface AuditCheck {
  id: string;
  category: string;
  severity: "error" | "warning" | "info";
  ok: boolean;
  title: string;
  detail: string;
  chapter_id?: string;
  action?: { page: string; label: string };
}

export function runStudioAudit(bookId?: string) {
  const chapters = listChapters(bookId);
  const bible = readBible(bookId).trim();
  const team = readTeam();
  const tracker = readTracker(bookId);
  const lorePending = readLorePending(bookId);
  const outline = readOutlines(bookId);
  const chatRooms = readChatRooms(bookId);
  const settings = readSettings();
  const externalApi = getExternalApiStatus({
    enabled: settings.api_enabled,
    base_url: settings.api_base_url,
    model: settings.api_model,
  });
  const aiReady = isGeminiConfigured() || externalApi.configured;
  const { latest } = latestReviewsSummary(bookId);

  const words = chapters.reduce((acc, ch) => acc + ch.words, 0);
  const finals = chapters.filter((c) => c.status === "final").length;
  const unresolvedTickets = Object.values(latest).reduce(
    (sum, rec) => sum + (rec.tickets || []).filter((t) => !(rec.resolved_ids || []).includes(t.id)).length,
    0,
  );
  const coreStaff = team.filter((m) => m.core).length;
  const readers = team.filter((m) => m.group.includes("閱讀") || m.department.includes("讀者")).length;
  const openForeshadowing = tracker.foreshadowing.filter((f) => f.status !== "paid").length;
  const chapterIds = new Set(chapters.map((c) => c.id));
  const orphanForeshadowing = tracker.foreshadowing.filter(
    (f) => f.planted_chapter_id && !chapterIds.has(f.planted_chapter_id),
  ).length;
  const misplacedBibleChapters = chapters.filter((c) => /聖經|設定集|世界觀總表/.test(c.title)).length;
  const emptyChapters = chapters.filter((c) => c.words < 80).length;
  const outlineCovered = chapters.filter((c) => {
    const co = outline.chapters?.[c.id];
    return Boolean(co && ((co.goal || "").trim() || (co.hook || "").trim() || (co.beats || []).length > 0));
  }).length;
  const povTagged = chapters.filter((c) => Boolean((c.pov || "").trim() || (c.scene_time || "").trim() || (c.location || "").trim())).length;

  const checks: AuditCheck[] = [];

  checks.push({
    id: "ai-engine",
    category: "產線準備",
    severity: "error",
    ok: aiReady,
    title: "AI 引擎連線憑證",
    detail: isGeminiConfigured() && externalApi.configured
      ? "Gemini 雲端與外部 OpenAI 相容 API 雙軌皆已就緒。"
      : isGeminiConfigured()
        ? "已偵測到 GEMINI_API_KEY，雲端生成與審稿引擎就緒。"
        : externalApi.configured
          ? `已就緒外部相容 API（${externalApi.model}）。`
          : "尚未偵測到 GEMINI_API_KEY 或 OPENAI_API_KEY；仍可自由編輯章節、聖經與大綱，或連接本機 llama-server。",
    action: { page: "integrations", label: "前往模型與 API" },
  });

  checks.push({
    id: "chat-rooms",
    category: "協作討論",
    severity: "info",
    ok: chatRooms.length > 0,
    title: "職員角色扮演討論室",
    detail: chatRooms.length > 0
      ? `已建立 ${chatRooms.length} 間討論室，可隨時與團隊腦力激盪。`
      : "尚未開啟職員討論室；卡關時可邀請總編與主筆一起開圓桌會議。",
    action: { page: "chat", label: "前往職員聊天室" },
  });

  checks.push({
    id: "bible-ready",
    category: "內容品質",
    severity: "warning",
    ok: bible.length >= 100,
    title: "故事聖經基礎完整度",
    detail: bible.length >= 100
      ? `故事聖經已建立（約 ${bible.length} 字），可穩定提供角色與世界觀約束。`
      : "故事聖經內容過少，建議先補充世界規則、主角慾望與基調。",
    action: { page: "bible", label: "編輯故事聖經" },
  });

  checks.push({
    id: "has-chapters",
    category: "內容品質",
    severity: "info",
    ok: chapters.length > 0,
    title: "正文章節數量",
    detail: chapters.length > 0 ? `目前共有 ${chapters.length} 章，累計 ${words.toLocaleString()} 字。` : "尚未建立正文章節，可先在寫作台新增第一章。",
    action: { page: "write", label: "前往寫作台" },
  });

  checks.push({
    id: "team-core",
    category: "公司治理",
    severity: "warning",
    ok: coreStaff >= 4,
    title: "核心編制分工齊全",
    detail: coreStaff >= 4 ? `核心職務已達 ${coreStaff} 位（總編／主筆／設定師／責編）。` : `目前核心職務僅 ${coreStaff} 位，建議補齊分工。`,
    action: { page: "team", label: "管理編制" },
  });

  checks.push({
    id: "review-tickets",
    category: "檢討流程",
    severity: "warning",
    ok: unresolvedTickets === 0,
    title: "待解退修單",
    detail: unresolvedTickets === 0 ? "目前沒有積壓的退修單。" : `尚有 ${unresolvedTickets} 張退修單未處理，建議回讀稿室局部重寫或複核。`,
    action: { page: "review", label: "前往讀稿室" },
  });

  checks.push({
    id: "lore-pending",
    category: "資料一致性",
    severity: "info",
    ok: lorePending.length === 0,
    title: "待審設定提案",
    detail: lorePending.length === 0 ? "所有設定提案已處理完畢。" : `尚有 ${lorePending.length} 筆設定提案待審核寫入故事聖經。`,
    action: { page: "bible", label: "審核提案" },
  });

  checks.push({
    id: "misplaced-bible",
    category: "資料一致性",
    severity: "warning",
    ok: misplacedBibleChapters === 0,
    title: "誤存為章節的聖經內容",
    detail: misplacedBibleChapters === 0 ? "未偵測到誤存為正文章節的故事聖經。" : `偵測到 ${misplacedBibleChapters} 章標題疑似故事聖經，建議移至聖經分頁。`,
    action: { page: "write", label: "檢視章節" },
  });

  checks.push({
    id: "orphan-foreshadow",
    category: "資料一致性",
    severity: "warning",
    ok: orphanForeshadowing === 0,
    title: "孤兒伏筆檢查",
    detail: orphanForeshadowing === 0 ? "所有伏筆連結章節皆有效。" : `有 ${orphanForeshadowing} 筆伏筆指向已刪除的章節。`,
    action: { page: "sop", label: "前往追蹤看板" },
  });

  checks.push({
    id: "outline-coverage",
    category: "企劃結構",
    severity: "info",
    ok: chapters.length === 0 || outlineCovered >= Math.ceil(chapters.length * 0.7),
    title: "三級大綱覆蓋率",
    detail: chapters.length === 0
      ? "尚無章節需檢查大綱覆蓋率。"
      : `已有 ${outlineCovered}/${chapters.length} 章具備章綱目標、鉤子或細綱（${Math.round((outlineCovered / chapters.length) * 100)}%）。`,
    action: { page: "outline", label: "補齊章綱" },
  });

  checks.push({
    id: "empty-chapters",
    category: "內容品質",
    severity: "warning",
    ok: emptyChapters === 0,
    title: "空白或過短章節",
    detail: emptyChapters === 0
      ? "所有章節皆有實質正文內容。"
      : `偵測到 ${emptyChapters} 章字數低於 80 字，建議補寫初稿或清理佔位章節。`,
    action: { page: "write", label: "前往補稿" },
  });

  checks.push({
    id: "scene-metadata",
    category: "企劃結構",
    severity: "info",
    ok: chapters.length === 0 || povTagged >= Math.ceil(chapters.length * 0.5),
    title: "章節 POV／場景中繼資訊",
    detail: chapters.length === 0
      ? "尚無章節需標記視角與時間地點。"
      : `已有 ${povTagged}/${chapters.length} 章標記視角（POV）、時間或地點，方便長篇多線對照。`,
    action: { page: "write", label: "補上場景資訊" },
  });

  const errors = checks.filter((c) => !c.ok && c.severity === "error").length;
  const warnings = checks.filter((c) => !c.ok && c.severity === "warning").length;
  const infos = checks.filter((c) => !c.ok && c.severity === "info").length;
  const passed = checks.filter((c) => c.ok).length;
  const score = Math.max(0, Math.min(100, 100 - errors * 15 - warnings * 6 - infos * 1));
  const grade = score >= 90 ? "A" : score >= 75 ? "B" : score >= 60 ? "C" : score >= 40 ? "D" : "E";

  return {
    score,
    grade,
    generated_at: nowSec(),
    summary: {
      total: checks.length,
      errors,
      warnings,
      infos,
      passed,
    },
    metrics: {
      chapters: chapters.length,
      words,
      finals,
      unresolved_tickets: unresolvedTickets,
      pending_lore: lorePending.length,
      staff: team.length,
      core_staff: coreStaff,
      readers,
      open_foreshadowing: openForeshadowing,
      orphan_foreshadowing: orphanForeshadowing,
      misplaced_bible_chapters: misplacedBibleChapters,
      outline_covered: outlineCovered,
      empty_chapters: emptyChapters,
      pov_tagged: povTagged,
    },
    checks,
  };
}
