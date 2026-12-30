import fs from "node:fs";
import os from "node:os";
import path from "node:path";
import express, { type Request, type Response } from "express";
import Busboy from "busboy";
import {
  BUILTIN_SKILLS,
  DATA_DIR,
  MAX_CHAT_MESSAGE_CHARS,
  MAX_CHAT_ROOMS,
  ROOT_DIR,
  type ChapterStatus,
  type ChatMessage,
  type ChatRoom,
  type LoreEntry,
  type PlotOption,
  type ReviewRecord,
  type ReviewTicket,
  type ReviewerScore,
  type StudioSettings,
  type TeamMember,
  chatDefaultTitle,
  chatRoleplayBlock,
  chatTitleFromMessage,
  cleanChatReply,
  countWords,
  createChapter,
  createSnapshot,
  deleteChapter,
  deleteSnapshot,
  ensureDir,
  formatChatHistory,
  getBookDir,
  getChapter,
  getSnapshot,
  initStudioDirs,
  latestReviewsSummary,
  listChapters,
  listCustomSkills,
  listSnapshots,
  normalizePermissions,
  nowSec,
  readBible,
  readBooksManifest,
  readChatRooms,
  readLorePending,
  readOutlines,
  readReviewsMap,
  readSettings,
  readTeam,
  readTracker,
  reorderChapters,
  replaceInChapters,
  roleBlock,
  safeId,
  sanitizeChatTitle,
  saveBible,
  saveBooksManifest,
  saveChatRooms,
  saveCustomSkill,
  saveLorePending,
  saveOutlines,
  saveReviewsMap,
  saveSettings,
  saveTeam,
  saveTracker,
  searchWorkspace,
  stripHeading,
  uid,
  buildBookBackup,
  computeBookAnalytics,
  importBookBackup,
  updateChapter,
} from "./studio.js";
import { runStudioAudit } from "./audit.js";
import {
  checkLlamaServer,
  fetchExternalModels,
  formatAiError,
  getExternalApiStatus,
  getGeminiStatus,
  isGeminiConfigured,
  runAiGeneration,
  testAiConnection,
  validateExternalBaseUrl,
} from "./gemini-engine.js";

const PORT = Number(process.env.PORT || 3000);
const WEB_INDEX = path.join(ROOT_DIR, "web", "index.html");

initStudioDirs();

let lastInferenceStats: {
  label: string;
  eval_tokens_per_sec: number;
  prompt_tokens_per_sec: number;
  prompt_tokens: number;
  eval_tokens: number;
  mode: string;
  duration_ms: number;
  at: number;
} | null = null;

function activeBookInfo() {
  const manifest = readBooksManifest();
  const current = manifest.books.find((b) => b.id === manifest.active) || manifest.books[0];
  return { manifest, current };
}

function teamMembersSummary(team: TeamMember[]) {
  return team.map((m) => ({
    id: m.id,
    name: m.name,
    role: `${m.department}・${m.title}`,
    group: m.group,
    core: m.core,
  }));
}

function buildEngineReport() {
  const settings = readSettings();
  const totalMemMb = Math.round(os.totalmem() / (1024 * 1024));
  const freeMemMb = Math.round(os.freemem() / (1024 * 1024));
  const cpus = os.cpus();
  const modelPath = settings.model_path || "";
  const modelExists = Boolean(modelPath && fs.existsSync(modelPath));
  const modelSizeMb = modelExists ? Math.round(fs.statSync(modelPath).size / (1024 * 1024)) : 0;
  const gemini = getGeminiStatus(settings.gemini_model);
  const externalApi = getExternalApiStatus({
    enabled: settings.api_enabled,
    base_url: settings.api_base_url,
    model: settings.api_model,
  });
  const modeLabel =
    settings.ai_engine === "external"
      ? externalApi.configured
        ? "外部相容 API 就緒"
        : "外部 API（待設 OPENAI_API_KEY）"
      : settings.ai_engine === "local"
        ? "本機 llama-server 模式"
        : gemini.configured
          ? "Gemini 雲端就緒"
          : "待機（待設定 GEMINI_API_KEY）";

  return {
    hardware: {
      cpu_name: cpus[0]?.model || "CPU",
      cpu_threads: cpus.length || 1,
      cpu_physical_cores: Math.max(1, Math.floor((cpus.length || 1) / 2)),
      ram_total_mb: totalMemMb,
      ram_available_mb: freeMemMb,
      gpu_name: "雲端執行環境",
      vram_total_mb: 0,
      vram_free_mb: 0,
    },
    model: {
      name: modelPath ? path.basename(modelPath) : "",
      exists: modelExists,
      size_mb: modelSizeMb,
    },
    llama: {
      found: false,
      available: false,
      version: "",
    },
    gemini,
    external_api: externalApi,
    llama_server: {
      online: false,
      status: "offline",
      url: settings.llama_server_url,
      latency_ms: 0,
      model: "",
      managed_pid: null,
    },
    estimate: {
      mode: modeLabel,
      fits_full_gpu: false,
      kv_f16_8k_mb: 0,
      kv_q8_8k_mb: 0,
      total_at_recommended_mb: 0,
      recommended: {
        ctx_size: settings.ctx_size || 8192,
        gpu_layers: settings.gpu_layers ?? 999,
        threads: Math.max(1, Math.floor((cpus.length || 2) / 2)),
        threads_batch: Math.max(1, cpus.length || 2),
        batch_size: 512,
        ubatch_size: 512,
        flash_attn: "auto",
        cache_type_k: "f16",
        cache_type_v: "f16",
      },
    },
    stats: lastInferenceStats,
    tips: gemini.configured || externalApi.configured
      ? ["AI 引擎已就緒，可直接使用章節生成、職員聊天室、大綱推演與陪審團檢討。"]
      : ["設定環境變數 GEMINI_API_KEY 或 OPENAI_API_KEY 即可啟用雲端 AI 生成。"],
  };
}

function engineOpts(settings: StudioSettings) {
  return {
    engine: settings.ai_engine,
    model: settings.gemini_model,
    llamaServerUrl: settings.llama_server_url,
    externalBaseUrl: settings.api_base_url,
    externalModel: settings.api_model,
  };
}

function listLocalModels() {
  const dir = path.join(DATA_DIR, "models");
  ensureDir(dir);
  const files = fs.readdirSync(dir).filter((f) => f.toLowerCase().endsWith(".gguf"));
  return {
    directory: dir,
    models: files.map((f) => {
      const full = path.join(dir, f);
      const stat = fs.statSync(full);
      return {
        name: f,
        path: full,
        size_mb: Math.round(stat.size / (1024 * 1024)),
      };
    }),
  };
}

function extractJsonArray<T>(raw: string): T[] | null {
  const cleaned = raw.replace(/```(?:json)?/gi, "").replace(/```/g, "").trim();
  const start = cleaned.indexOf("[");
  const end = cleaned.lastIndexOf("]");
  if (start < 0 || end <= start) return null;
  try {
    const parsed = JSON.parse(cleaned.slice(start, end + 1));
    return Array.isArray(parsed) ? (parsed as T[]) : null;
  } catch {
    return null;
  }
}

function extractJsonObject<T>(raw: string): T | null {
  const cleaned = raw.replace(/```(?:json)?/gi, "").replace(/```/g, "").trim();
  const start = cleaned.indexOf("{");
  const end = cleaned.lastIndexOf("}");
  if (start < 0 || end <= start) return null;
  try {
    const parsed = JSON.parse(cleaned.slice(start, end + 1));
    return parsed && typeof parsed === "object" && !Array.isArray(parsed) ? (parsed as T) : null;
  } catch {
    return null;
  }
}

function stripCatchphrases(text: string, team: TeamMember[]): string {
  let out = text;
  for (const m of team) {
    if (m.catchphrase && m.catchphrase.trim().length >= 3) {
      out = out.split(m.catchphrase.trim()).join("");
    }
  }
  return out;
}

function resolveVaultFile(vaultPath: string, relOrAbs: string): string {
  const base = path.resolve(vaultPath);
  const target = path.resolve(base, relOrAbs);
  if (!target.startsWith(base + path.sep) && target !== base) {
    throw new Error("無效的 Vault 檔案路徑。");
  }
  return target;
}

const app = express();
app.use(express.json({ limit: "8mb" }));

// Serve main SPA
app.get("/", (_req: Request, res: Response) => {
  if (!fs.existsSync(WEB_INDEX)) {
    res.status(404).send("web/index.html not found");
    return;
  }
  res.setHeader("Content-Type", "text/html; charset=utf-8");
  res.sendFile(WEB_INDEX);
});

app.use("/web", express.static(path.join(ROOT_DIR, "web")));
app.use("/public", express.static(path.join(ROOT_DIR, "public")));

app.get("/api/health", (_req: Request, res: Response) => {
  res.json({ ok: true, version: "1.2.0" });
});

// Workspace overview
app.get("/api/workspace", (_req: Request, res: Response) => {
  const { manifest, current } = activeBookInfo();
  const team = readTeam();
  const settings = readSettings();
  const { latest, summary } = latestReviewsSummary(current.id);
  res.json({
    version: "1.2.0",
    active_book: current.id,
    book_title: current.title,
    books: manifest.books,
    chapters: listChapters(current.id),
    members: teamMembersSummary(team),
    team,
    settings,
    ai_status: {
      gemini_configured: isGeminiConfigured(),
      external_configured: getExternalApiStatus({
        enabled: settings.api_enabled,
        base_url: settings.api_base_url,
        model: settings.api_model,
      }).configured,
      llama_server_online: false,
      active_engine: settings.ai_engine,
    },
    bible: readBible(current.id),
    outline: readOutlines(current.id),
    tracker: readTracker(current.id),
    lore_pending: readLorePending(current.id),
    reviews_latest: latest,
    review_summary: summary,
    chat_rooms: readChatRooms(current.id),
    analytics: computeBookAnalytics(current.id),
    audit: runStudioAudit(current.id),
  });
});

app.get("/api/audit", (_req: Request, res: Response) => {
  const { current } = activeBookInfo();
  res.json(runStudioAudit(current.id));
});

// Books
app.get("/api/books", (_req: Request, res: Response) => {
  const manifest = readBooksManifest();
  res.json({ active: manifest.active, books: manifest.books });
});

app.post("/api/books", (req: Request, res: Response) => {
  const title = String(req.body?.title || "").trim() || "未命名作品";
  const manifest = readBooksManifest();
  const id = uid("book");
  const t = nowSec();
  const book = { id, title, created: t, updated: t };
  manifest.books.push(book);
  manifest.active = id;
  saveBooksManifest(manifest);
  getBookDir(id);
  res.json({ book, active: id, books: manifest.books });
});

app.post("/api/books/select", (req: Request, res: Response) => {
  const id = String(req.body?.id || "").trim();
  const manifest = readBooksManifest();
  if (!manifest.books.some((b) => b.id === id)) {
    res.status(404).json({ error: "找不到指定的作品。" });
    return;
  }
  manifest.active = id;
  saveBooksManifest(manifest);
  res.json({ active: id, books: manifest.books });
});

app.put("/api/books/:id", (req: Request, res: Response) => {
  const id = String(req.params.id);
  const title = String(req.body?.title || "").trim();
  if (!title) {
    res.status(400).json({ error: "作品名稱不可空白。" });
    return;
  }
  const manifest = readBooksManifest();
  const book = manifest.books.find((b) => b.id === id);
  if (!book) {
    res.status(404).json({ error: "找不到指定的作品。" });
    return;
  }
  book.title = title;
  book.updated = nowSec();
  saveBooksManifest(manifest);
  res.json({ book, books: manifest.books });
});

app.delete("/api/books/:id", (req: Request, res: Response) => {
  const id = String(req.params.id);
  if (id === "default") {
    res.status(400).json({ error: "預設作品不可刪除。" });
    return;
  }
  const manifest = readBooksManifest();
  if (!manifest.books.some((b) => b.id === id)) {
    res.status(404).json({ error: "找不到指定的作品。" });
    return;
  }
  manifest.books = manifest.books.filter((b) => b.id !== id);
  if (manifest.active === id) manifest.active = manifest.books[0]?.id || "default";
  saveBooksManifest(manifest);
  const dir = path.join(DATA_DIR, "books", safeId(id));
  if (fs.existsSync(dir)) fs.rmSync(dir, { recursive: true, force: true });
  res.json({ active: manifest.active, books: manifest.books });
});

app.get("/api/books/:id/backup", (req: Request, res: Response) => {
  const id = String(req.params.id);
  const backup = buildBookBackup(id);
  if (!backup) {
    res.status(404).json({ error: "找不到指定的作品。" });
    return;
  }
  const safeName = backup.book.title.replace(/[\\/:*?"<>|\s]+/g, "_").slice(0, 60) || "book";
  res.setHeader("Content-Disposition", `attachment; filename="${encodeURIComponent(safeName)}-backup.json"`);
  res.setHeader("Content-Type", "application/json; charset=utf-8");
  res.json(backup);
});

app.post("/api/books/import", (req: Request, res: Response) => {
  try {
    const result = importBookBackup(req.body);
    res.json({ ok: true, ...result });
  } catch (err) {
    res.status(400).json({ error: err instanceof Error ? err.message : "匯入作品備份失敗。" });
  }
});

app.get("/api/books/:id/analytics", (req: Request, res: Response) => {
  const id = String(req.params.id);
  const manifest = readBooksManifest();
  const target = id === "active" ? activeBookInfo().current.id : id;
  if (!manifest.books.some((b) => b.id === target)) {
    res.status(404).json({ error: "找不到指定的作品。" });
    return;
  }
  res.json(computeBookAnalytics(target));
});

// Chapters
app.post("/api/chapter", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const title = String(req.body?.title || "新章節").trim();
  const content = String(req.body?.content || "");
  const chapter = createChapter(title, content, current.id);
  res.json(chapter);
});

app.put("/api/chapter/:id", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const id = String(req.params.id);
  const patch: {
    title?: string;
    content?: string;
    status?: ChapterStatus;
    pov?: string;
    scene_time?: string;
    location?: string;
    notes?: string;
  } = {};
  if (req.body?.title !== undefined) patch.title = String(req.body.title);
  if (req.body?.content !== undefined) patch.content = String(req.body.content);
  if (req.body?.status && ["draft", "review", "final"].includes(req.body.status)) {
    patch.status = req.body.status as ChapterStatus;
  }
  if (req.body?.pov !== undefined) patch.pov = String(req.body.pov);
  if (req.body?.scene_time !== undefined) patch.scene_time = String(req.body.scene_time);
  if (req.body?.location !== undefined) patch.location = String(req.body.location);
  if (req.body?.notes !== undefined) patch.notes = String(req.body.notes);
  const updated = updateChapter(id, patch, current.id);
  if (!updated) {
    res.status(404).json({ error: "找不到指定章節。" });
    return;
  }
  res.json(updated);
});

app.delete("/api/chapter/:id", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const ok = deleteChapter(String(req.params.id), current.id);
  if (!ok) {
    res.status(404).json({ error: "找不到指定章節。" });
    return;
  }
  res.json({ ok: true });
});

app.post("/api/chapter/:id/status", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const status = String(req.body?.status || "draft") as ChapterStatus;
  if (!["draft", "review", "final"].includes(status)) {
    res.status(400).json({ error: "無效的章節狀態。" });
    return;
  }
  const updated = updateChapter(String(req.params.id), { status }, current.id);
  if (!updated) {
    res.status(404).json({ error: "找不到指定章節。" });
    return;
  }
  res.json(updated);
});

app.post("/api/chapter/order", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const ids = Array.isArray(req.body?.ids) ? req.body.ids.map(String) : [];
  const chapters = reorderChapters(ids, current.id);
  res.json({ ok: true, chapters });
});

// Snapshots
app.get("/api/chapter/:id/snapshots", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  res.json({ snapshots: listSnapshots(String(req.params.id), current.id) });
});

app.post("/api/chapter/:id/snapshots", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const chId = String(req.params.id);
  const ch = getChapter(chId, current.id);
  if (!ch) {
    res.status(404).json({ error: "找不到指定章節。" });
    return;
  }
  const label = String(req.body?.label || "手動備份");
  const title = String(req.body?.title || ch.title);
  const content = String(req.body?.content ?? ch.content);
  const snapshot = createSnapshot(chId, label, title, content, current.id);
  res.json({ snapshot, snapshots: listSnapshots(chId, current.id) });
});

app.get("/api/chapter/:id/snapshots/:snapId", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const snap = getSnapshot(String(req.params.id), String(req.params.snapId), current.id);
  if (!snap) {
    res.status(404).json({ error: "找不到指定快照。" });
    return;
  }
  res.json({ snapshot: snap });
});

app.post("/api/chapter/:id/snapshots/:snapId/restore", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const chId = String(req.params.id);
  const ch = getChapter(chId, current.id);
  const snap = getSnapshot(chId, String(req.params.snapId), current.id);
  if (!ch || !snap) {
    res.status(404).json({ error: "找不到章節或快照。" });
    return;
  }
  createSnapshot(chId, "還原前自動備份", ch.title, ch.content, current.id);
  const updated = updateChapter(chId, { title: snap.title, content: snap.content }, current.id);
  res.json({ chapter: updated, snapshots: listSnapshots(chId, current.id) });
});

app.delete("/api/chapter/:id/snapshots/:snapId", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const chId = String(req.params.id);
  deleteSnapshot(chId, String(req.params.snapId), current.id);
  res.json({ snapshots: listSnapshots(chId, current.id) });
});

// Search & replace
app.get("/api/search", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const q = String(req.query.q || "");
  res.json(searchWorkspace(q, current.id));
});

app.post("/api/search/replace", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const query = String(req.body?.query || "");
  const replacement = String(req.body?.replacement ?? "");
  const chapterId = req.body?.chapter_id ? String(req.body.chapter_id) : undefined;
  res.json(replaceInChapters(query, replacement, chapterId, current.id));
});

// Bible
app.get("/api/bible", (_req: Request, res: Response) => {
  const { current } = activeBookInfo();
  res.json({ bible: readBible(current.id) });
});

app.put("/api/bible", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const bible = String(req.body?.bible ?? "");
  saveBible(bible, current.id);
  res.json({ ok: true, bible });
});

// Outlines
app.post("/api/outline/volume", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const store = readOutlines(current.id);
  const id = req.body?.id ? String(req.body.id) : uid("vol");
  const entry = {
    id,
    title: String(req.body?.title || "未命名卷").trim(),
    summary: String(req.body?.summary || "").trim(),
    theme: String(req.body?.theme || "").trim(),
    climax: String(req.body?.climax || "").trim(),
    hook: String(req.body?.hook || "").trim(),
  };
  const idx = store.volumes.findIndex((v) => v.id === id);
  if (idx >= 0) store.volumes[idx] = entry;
  else store.volumes.push(entry);
  saveOutlines(store, current.id);
  res.json({ volumes: store.volumes });
});

app.delete("/api/outline/volume/:id", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const id = String(req.params.id);
  const store = readOutlines(current.id);
  store.volumes = store.volumes.filter((v) => v.id !== id);
  for (const ch of Object.values(store.chapters)) {
    if (ch.volume_id === id) ch.volume_id = "";
  }
  saveOutlines(store, current.id);
  res.json({ volumes: store.volumes });
});

app.put("/api/outline/chapter/:id", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const id = String(req.params.id);
  const store = readOutlines(current.id);
  const prev = store.chapters[id];
  const outline = {
    volume_id: String(req.body?.volume_id || ""),
    goal: String(req.body?.goal || ""),
    obstacle: String(req.body?.obstacle || ""),
    turn: String(req.body?.turn || ""),
    cost: String(req.body?.cost || ""),
    hook: String(req.body?.hook || ""),
    hook_review: req.body?.hook_review !== undefined ? String(req.body.hook_review) : (prev?.hook_review || ""),
    chosen_option_id: prev?.chosen_option_id || "",
    chosen_option: prev?.chosen_option || null,
    beats: Array.isArray(req.body?.beats)
      ? req.body.beats.map((b: { text?: string; done?: boolean }) => ({ text: String(b?.text || ""), done: Boolean(b?.done) }))
      : [],
  };
  store.chapters[id] = outline;
  saveOutlines(store, current.id);
  res.json({ outline });
});

// Plot options
app.post("/api/plot/options", async (req: Request, res: Response) => {
  try {
    const { current } = activeBookInfo();
    const chapterId = String(req.body?.chapter_id || "");
    const context = String(req.body?.context || "");
    const settings = readSettings();
    const team = readTeam();
    const chief = team.find((m) => m.id === "chief_editor") || team[0];
    const bible = readBible(current.id).slice(0, 3000);
    const chapter = chapterId ? getChapter(chapterId, current.id) : null;

    const prompt = [
      `章節：${chapter?.title || "未命名章節"}`,
      bible ? `故事聖經摘要：\n${bible}` : "",
      context ? `大綱與背景：\n${context}` : "",
      "請提出 3 個截然不同的劇情走向，只回傳 JSON 陣列，格式如下：",
      '[{"id":"opt-1","title":"標題","summary":"走向摘要","conflict":"核心衝突","cost":"角色代價","hook":"章尾鉤子"}]',
    ]
      .filter(Boolean)
      .join("\n\n");

    const aiRes = await runAiGeneration({
      ...engineOpts(settings),
      system: roleBlock(chief),
      prompt,
      temperature: chief.temperature,
      maxTokens: 1600,
    });

    const parsed = extractJsonArray<PlotOption>(aiRes.text) || [];
    const options: PlotOption[] = parsed.slice(0, 5).map((opt, idx) => ({
      id: String(opt?.id || `opt-${idx + 1}`),
      title: String(opt?.title || `走向 ${idx + 1}`),
      summary: String(opt?.summary || ""),
      conflict: String(opt?.conflict || ""),
      cost: String(opt?.cost || ""),
      hook: String(opt?.hook || ""),
    }));
    const created = nowSec();
    if (chapterId) {
      const store = readOutlines(current.id);
      store.options[chapterId] = { created, options };
      saveOutlines(store, current.id);
    }
    res.json({ created, options });
  } catch (err) {
    res.status(500).json({ error: err instanceof Error ? err.message : "推演劇情走向失敗" });
  }
});

app.post("/api/plot/choose", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const chapterId = String(req.body?.chapter_id || "");
  const optionId = String(req.body?.option_id || "");
  const store = readOutlines(current.id);
  const bucket = store.options[chapterId];
  const chosen = bucket?.options?.find((o) => o.id === optionId);
  if (!chosen) {
    res.status(404).json({ error: "找不到指定的劇情選項。" });
    return;
  }
  const existing = store.chapters[chapterId] || {
    volume_id: "",
    goal: "",
    obstacle: "",
    turn: "",
    cost: "",
    hook: "",
    beats: [],
  };
  existing.chosen_option_id = chosen.id;
  existing.chosen_option = chosen;
  if (!existing.hook && chosen.hook) existing.hook = chosen.hook;
  store.chapters[chapterId] = existing;
  saveOutlines(store, current.id);
  res.json({ outline: existing, chosen_option: chosen });
});

// Reviews
app.post("/api/review/panel", async (req: Request, res: Response) => {
  try {
    const { current } = activeBookInfo();
    const chapterId = String(req.body?.chapter_id || "");
    const content = String(req.body?.content || "");
    const round = Math.max(1, Math.min(3, Number(req.body?.round || 1)));
    const reviewerIds: string[] = Array.isArray(req.body?.reviewer_ids) ? req.body.reviewer_ids.map(String) : [];
    const team = readTeam();
    const settings = readSettings();
    const selected = team.filter((m) => reviewerIds.includes(m.id));
    if (selected.length < 2) {
      res.status(400).json({ error: "陪審團至少需要 2 位成員。" });
      return;
    }

    const bible = readBible(current.id).slice(0, 2500);
    const reviewers: ReviewerScore[] = [];
    const tickets: ReviewTicket[] = [];
    let ticketId = 1;

    for (const member of selected) {
      const prompt = [
        bible ? `故事聖經摘要：\n${bible}` : "",
        `以下為待審章節正文（第 ${round} 輪）：\n${content.slice(0, 6000)}`,
        "請只回傳 JSON 物件，不要加額外說明：",
        '{"score":78,"verdict":"revise","comment":"簡短總評","tickets":[{"severity":"medium","location":"第X段","quote":"原文片段","issue":"問題","instruction":"修改建議"}]}',
      ]
        .filter(Boolean)
        .join("\n\n");

      const aiRes = await runAiGeneration({
        ...engineOpts(settings),
        system: roleBlock(member),
        prompt,
        temperature: member.temperature,
        maxTokens: 1200,
      });

      const parsed = extractJsonObject<{
        score?: number;
        verdict?: string;
        comment?: string;
        tickets?: Array<{ severity?: string; location?: string; quote?: string; issue?: string; instruction?: string }>;
      }>(aiRes.text);

      const score = Math.max(0, Math.min(100, Math.round(Number(parsed?.score ?? 72))));
      const verdict: "pass" | "revise" = parsed?.verdict === "pass" || score >= 85 ? "pass" : "revise";
      const ids: number[] = [];
      for (const t of parsed?.tickets || []) {
        const sev = t?.severity === "high" || t?.severity === "low" ? t.severity : "medium";
        const newId = ticketId++;
        ids.push(newId);
        tickets.push({
          id: newId,
          reviewer_id: member.id,
          reviewer_name: member.name,
          severity: sev,
          location: String(t?.location || "正文"),
          quote: String(t?.quote || ""),
          issue: String(t?.issue || "需要潤飾"),
          instruction: String(t?.instruction || "調整語氣與節奏"),
        });
      }
      reviewers.push({
        id: member.id,
        name: member.name,
        title: member.title,
        score,
        verdict,
        comment: String(parsed?.comment || aiRes.text.slice(0, 180)),
        ticket_ids: ids,
      });
    }

    const avgScore = Math.round(reviewers.reduce((sum, r) => sum + r.score, 0) / reviewers.length);
    const chapters = listChapters(current.id);
    const idx = chapters.findIndex((c) => c.id === chapterId);
    const golden = idx >= 0 && idx < 3;
    const verdict: "pass" | "revise" = avgScore >= 80 && tickets.length <= 2 ? "pass" : "revise";

    const record: ReviewRecord = {
      id: uid("rev"),
      chapter_id: chapterId,
      round,
      created: nowSec(),
      score: avgScore,
      verdict,
      golden_three: golden,
      summary: `陪審團 ${reviewers.length} 組平均 ${avgScore} 分，共開立 ${tickets.length} 張退修單。`,
      reviewers,
      tickets,
      resolved_ids: [],
    };

    const map = readReviewsMap(current.id);
    map[chapterId] = [...(map[chapterId] || []), record];
    saveReviewsMap(map, current.id);

    const { summary } = latestReviewsSummary(current.id);
    res.json({ record, review_summary: summary });
  } catch (err) {
    res.status(500).json({ error: err instanceof Error ? err.message : "陪審團審稿失敗" });
  }
});

app.post("/api/review/revise", async (req: Request, res: Response) => {
  try {
    const { current } = activeBookInfo();
    const chapterId = String(req.body?.chapter_id || "");
    const content = String(req.body?.content || "");
    const ticketIds: number[] = Array.isArray(req.body?.ticket_ids) ? req.body.ticket_ids.map(Number) : [];
    const map = readReviewsMap(current.id);
    const list = map[chapterId] || [];
    const latest = list[list.length - 1];
    if (!latest) {
      res.status(400).json({ error: "找不到該章節的評審團紀錄。" });
      return;
    }

    const targets = latest.tickets.filter((t) => ticketIds.includes(t.id));
    if (!targets.length) {
      res.status(400).json({ error: "請勾選至少一張退修單。" });
      return;
    }

    const team = readTeam();
    const writer = team.find((m) => m.id === "lead_writer") || team[0];
    const settings = readSettings();
    const prompt = [
      "請根據以下退修單修訂正文，保留未被指出的段落與故事連貫性，只輸出修訂後的完整章節正文（不含標題與說明）：",
      targets.map((t) => `- #${t.id} [${t.location}] 引用：「${t.quote}」 問題：${t.issue} 指令：${t.instruction}`).join("\n"),
      `原稿正文：\n${content}`,
    ].join("\n\n");

    const aiRes = await runAiGeneration({
      ...engineOpts(settings),
      system: roleBlock(writer),
      prompt,
      temperature: writer.temperature,
      maxTokens: 3500,
    });

    const revision = stripCatchphrases(stripHeading(aiRes.text), team) || content;
    latest.resolved_ids = [...new Set([...(latest.resolved_ids || []), ...targets.map((t) => t.id)])];
    saveReviewsMap(map, current.id);

    const ch = getChapter(chapterId, current.id);
    res.json({
      title: ch?.title || "",
      revision,
      applied_ticket_ids: targets.map((t) => t.id),
      changes: targets.map((t, i) => ({ paragraph_index: i, ticket_ids: [t.id], before: t.quote, after: "（已依指示重寫）" })),
      skipped: [],
      record: latest,
    });
  } catch (err) {
    res.status(500).json({ error: err instanceof Error ? err.message : "局部重寫失敗" });
  }
});

// Lore extraction / apply / dismiss
app.post("/api/lore/extract", async (req: Request, res: Response) => {
  try {
    const { current } = activeBookInfo();
    const chapterId = String(req.body?.chapter_id || "");
    const content = String(req.body?.content || "");
    const chapter = chapterId ? getChapter(chapterId, current.id) : null;
    const team = readTeam();
    const loreKeeper = team.find((m) => m.id === "lore_keeper") || team[0];
    const settings = readSettings();

    const prompt = [
      `現有故事聖經摘要：\n${readBible(current.id).slice(0, 2500)}`,
      `章節正文：\n${content.slice(0, 6000)}`,
      "請提取尚未收錄進故事聖經的新設定（人物、道具、地點、規則、伏筆），只回傳 JSON 陣列：",
      '[{"category":"人物","name":"名稱","detail":"設定內容","evidence":"原文依據"}]',
    ].join("\n\n");

    const aiRes = await runAiGeneration({
      ...engineOpts(settings),
      system: roleBlock(loreKeeper),
      prompt,
      temperature: loreKeeper.temperature,
      maxTokens: 1500,
    });

    const entries = (extractJsonArray<LoreEntry>(aiRes.text) || []).filter((e) => e?.name && e?.detail);
    if (!entries.length) {
      res.json({ suggestion: null, lore_pending: readLorePending(current.id), message: "設定師沒有找到需要新增的設定。" });
      return;
    }

    const suggestion = {
      id: uid("lore"),
      chapter_id: chapterId,
      chapter_title: chapter?.title || "章節",
      created: nowSec(),
      entries: entries.map((e) => ({
        category: String(e.category || "設定"),
        name: String(e.name),
        detail: String(e.detail),
        evidence: String(e.evidence || ""),
      })),
    };
    const pending = [...readLorePending(current.id), suggestion];
    saveLorePending(pending, current.id);
    res.json({ suggestion, lore_pending: pending });
  } catch (err) {
    res.status(500).json({ error: err instanceof Error ? err.message : "提取設定失敗" });
  }
});

app.post("/api/lore/apply", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const id = String(req.body?.id || "");
  const indexes: number[] = Array.isArray(req.body?.indexes) ? req.body.indexes.map(Number) : [];
  const pending = readLorePending(current.id);
  const proposal = pending.find((p) => p.id === id);
  if (!proposal) {
    res.status(404).json({ error: "找不到指定的設定提案。" });
    return;
  }
  const chosen = proposal.entries.filter((_e, idx) => indexes.includes(idx));
  const addition = chosen
    .map((e) => `### ${e.category}｜${e.name}\n- ${e.detail}${e.evidence ? `\n- 依據：${e.evidence}` : ""}`)
    .join("\n\n");
  const nextBible = `${readBible(current.id).trim()}\n\n${addition}\n`.trim() + "\n";
  saveBible(nextBible, current.id);
  const remaining = pending.filter((p) => p.id !== id);
  saveLorePending(remaining, current.id);
  res.json({ applied: chosen.length, bible: nextBible, lore_pending: remaining });
});

app.post("/api/lore/:id/dismiss", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const id = String(req.params.id);
  const remaining = readLorePending(current.id).filter((p) => p.id !== id);
  saveLorePending(remaining, current.id);
  res.json({ lore_pending: remaining });
});

// Tracker
app.put("/api/tracker/goals", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const tracker = readTracker(current.id);
  const daily = Math.max(100, Math.round(Number(req.body?.daily_goal || tracker.daily_goal)));
  const book = Math.max(1000, Math.round(Number(req.body?.book_goal || tracker.book_goal)));
  tracker.daily_goal = daily;
  tracker.book_goal = book;
  saveTracker(tracker, current.id);
  res.json({ daily_goal: daily, book_goal: book, tracker });
});

app.post("/api/tracker/foreshadow", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const tracker = readTracker(current.id);
  const id = req.body?.id ? String(req.body.id) : uid("fs");
  const item = {
    id,
    title: String(req.body?.title || "").trim(),
    planted_chapter: String(req.body?.planted_chapter || ""),
    planted_chapter_id: String(req.body?.planted_chapter_id || ""),
    payoff_chapter: String(req.body?.payoff_chapter || ""),
    status: (req.body?.status === "paid" ? "paid" : "open") as "open" | "paid",
    note: String(req.body?.note || ""),
  };
  const idx = tracker.foreshadowing.findIndex((f) => f.id === id);
  if (idx >= 0) tracker.foreshadowing[idx] = item;
  else tracker.foreshadowing.push(item);
  saveTracker(tracker, current.id);
  res.json({ item, foreshadowing: tracker.foreshadowing });
});

app.delete("/api/tracker/foreshadow/:id", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const tracker = readTracker(current.id);
  tracker.foreshadowing = tracker.foreshadowing.filter((f) => f.id !== String(req.params.id));
  saveTracker(tracker, current.id);
  res.json({ foreshadowing: tracker.foreshadowing });
});

app.post("/api/tracker/character", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const tracker = readTracker(current.id);
  const id = req.body?.id ? String(req.body.id) : uid("char");
  const noteText = String(req.body?.note ?? req.body?.notes ?? "");
  const card = {
    id,
    name: String(req.body?.name || "").trim(),
    role: String(req.body?.role || ""),
    archetype: String(req.body?.archetype || ""),
    age: String(req.body?.age || ""),
    appearance: String(req.body?.appearance || ""),
    personality: String(req.body?.personality || ""),
    goal: String(req.body?.goal || ""),
    weakness: String(req.body?.weakness || ""),
    relationship: String(req.body?.relationship || ""),
    status: String(req.body?.status || ""),
    affection: Math.max(-100, Math.min(100, Math.round(Number(req.body?.affection || 0)))),
    note: noteText,
    notes: noteText,
  };
  const idx = tracker.characters.findIndex((c) => c.id === id);
  if (idx >= 0) tracker.characters[idx] = card;
  else tracker.characters.push(card);
  saveTracker(tracker, current.id);
  res.json({ character: card, characters: tracker.characters });
});

app.post("/api/tracker/characters/import", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const tracker = readTracker(current.id);
  const incoming = Array.isArray(req.body?.characters) ? req.body.characters : [];
  let added = 0;
  let updated = 0;
  for (const raw of incoming) {
    const name = String(raw?.name || "").trim();
    if (!name) continue;
    const noteText = String(raw?.note ?? raw?.notes ?? "");
    const existing = tracker.characters.find((c) => c.name === name);
    if (existing) {
      Object.assign(existing, {
        role: raw.role ?? existing.role,
        archetype: raw.archetype ?? existing.archetype,
        age: raw.age ?? existing.age,
        appearance: raw.appearance ?? existing.appearance,
        personality: raw.personality ?? existing.personality,
        goal: raw.goal ?? existing.goal,
        weakness: raw.weakness ?? existing.weakness,
        relationship: raw.relationship ?? existing.relationship,
        status: raw.status ?? existing.status,
        note: noteText || existing.note,
        notes: noteText || existing.notes,
      });
      updated++;
    } else {
      tracker.characters.push({
        id: uid("char"),
        name,
        role: String(raw.role || ""),
        archetype: String(raw.archetype || ""),
        age: String(raw.age || ""),
        appearance: String(raw.appearance || ""),
        personality: String(raw.personality || ""),
        goal: String(raw.goal || ""),
        weakness: String(raw.weakness || ""),
        relationship: String(raw.relationship || ""),
        status: String(raw.status || ""),
        affection: 0,
        note: noteText,
        notes: noteText,
      });
      added++;
    }
  }
  saveTracker(tracker, current.id);
  res.json({ added, updated, characters: tracker.characters });
});

app.delete("/api/tracker/character/:id", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const tracker = readTracker(current.id);
  tracker.characters = tracker.characters.filter((c) => c.id !== String(req.params.id));
  saveTracker(tracker, current.id);
  res.json({ characters: tracker.characters });
});

// Team
app.post("/api/team", (req: Request, res: Response) => {
  const team = readTeam();
  const name = String(req.body?.name || "").trim();
  if (!name) {
    res.status(400).json({ error: "姓名不可空白。" });
    return;
  }
  const member: TeamMember = {
    id: uid("staff"),
    name,
    title: String(req.body?.title || "編輯").trim(),
    department: String(req.body?.department || "創作部").trim(),
    group: String(req.body?.group || req.body?.department || "核心創作組").trim(),
    focus: String(req.body?.focus || ""),
    persona: String(req.body?.personality || req.body?.persona || ""),
    personality: String(req.body?.personality || ""),
    style: String(req.body?.style || ""),
    voice: String(req.body?.voice || ""),
    quirks: String(req.body?.quirks || ""),
    taboo: String(req.body?.taboo || ""),
    catchphrase: String(req.body?.catchphrase || ""),
    system_prompt: String(req.body?.system_prompt || `你是${name}，依職務專長協助寫作工作室完成創作與檢討。`),
    checklist: Array.isArray(req.body?.checklist) ? req.body.checklist.map(String) : [],
    permissions: normalizePermissions(req.body?.permissions || ["review"]),
    temperature: Number.isFinite(Number(req.body?.temperature)) ? Number(req.body.temperature) : 0.7,
    core: false,
  };
  team.push(member);
  saveTeam(team);
  res.json({ member, team });
});

app.put("/api/team/:id", (req: Request, res: Response) => {
  const id = String(req.params.id);
  const team = readTeam();
  const idx = team.findIndex((m) => m.id === id);
  if (idx < 0) {
    res.status(404).json({ error: "找不到指定的成員。" });
    return;
  }
  const cur = team[idx];
  const updated: TeamMember = {
    ...cur,
    name: String(req.body?.name ?? cur.name).trim(),
    title: String(req.body?.title ?? cur.title).trim(),
    department: String(req.body?.department ?? cur.department).trim(),
    group: String(req.body?.group ?? cur.group).trim(),
    focus: String(req.body?.focus ?? cur.focus),
    personality: String(req.body?.personality ?? cur.personality),
    persona: String(req.body?.personality ?? cur.persona),
    style: String(req.body?.style ?? cur.style),
    voice: String(req.body?.voice ?? cur.voice),
    quirks: String(req.body?.quirks ?? cur.quirks),
    taboo: String(req.body?.taboo ?? cur.taboo),
    system_prompt: String(req.body?.system_prompt ?? cur.system_prompt),
    checklist: Array.isArray(req.body?.checklist) ? req.body.checklist.map(String) : cur.checklist,
    permissions: req.body?.permissions !== undefined ? normalizePermissions(req.body.permissions) : cur.permissions,
    temperature: Number.isFinite(Number(req.body?.temperature)) ? Number(req.body.temperature) : cur.temperature,
  };
  team[idx] = updated;
  saveTeam(team);
  res.json({ member: updated, team });
});

app.delete("/api/team/:id", (req: Request, res: Response) => {
  const id = String(req.params.id);
  const team = readTeam();
  const target = team.find((m) => m.id === id);
  if (!target) {
    res.status(404).json({ error: "找不到指定的成員。" });
    return;
  }
  if (target.core) {
    res.status(400).json({ error: "核心職務不可裁員。" });
    return;
  }
  const next = team.filter((m) => m.id !== id);
  saveTeam(next);
  res.json({ team: next });
});

// Staff Roleplay Chat Rooms
function cleanChatParticipantIds(team: TeamMember[], raw: unknown): string[] {
  const validIds = new Set(team.map((m) => m.id));
  const list = Array.isArray(raw) ? raw.map(String) : [];
  const unique: string[] = [];
  for (const id of list) {
    if (validIds.has(id) && !unique.includes(id)) unique.push(id);
    if (unique.length >= 4) break;
  }
  return unique;
}

app.post("/api/chat/rooms", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const team = readTeam();
  const participants = cleanChatParticipantIds(team, req.body?.participants);
  if (!participants.length) {
    res.status(400).json({ error: "請至少選擇 1 位在職職員（最多 4 位）。" });
    return;
  }
  const rooms = readChatRooms(current.id);
  if (rooms.length >= MAX_CHAT_ROOMS) {
    res.status(400).json({ error: `聊天室已達 ${MAX_CHAT_ROOMS} 間上限，請先刪除不再需要的房間。` });
    return;
  }
  const rawTitle = sanitizeChatTitle(req.body?.title || "");
  const autoTitle = !rawTitle;
  const t = nowSec();
  const room: ChatRoom = {
    id: uid("chat"),
    title: rawTitle || chatDefaultTitle(team, participants),
    participants,
    messages: [],
    created: t,
    updated: t,
    auto_title: autoTitle,
  };
  rooms.push(room);
  saveChatRooms(rooms, current.id);
  res.json({ ok: true, room, rooms });
});

app.put("/api/chat/rooms/:id", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const id = String(req.params.id);
  const rooms = readChatRooms(current.id);
  const room = rooms.find((r) => r.id === id);
  if (!room) {
    res.status(404).json({ error: "找不到這個聊天室。" });
    return;
  }
  if (req.body?.title !== undefined) {
    const clean = sanitizeChatTitle(req.body.title);
    if (!clean) {
      res.status(400).json({ error: "聊天室標題不可空白。" });
      return;
    }
    room.title = clean;
    room.auto_title = false;
  }
  if (req.body?.participants !== undefined) {
    const team = readTeam();
    const participants = cleanChatParticipantIds(team, req.body.participants);
    if (!participants.length) {
      res.status(400).json({ error: "請至少保留 1 位在職職員（最多 4 位）。" });
      return;
    }
    room.participants = participants;
  }
  room.updated = nowSec();
  saveChatRooms(rooms, current.id);
  res.json({ ok: true, room, rooms });
});

app.delete("/api/chat/rooms/:id", (req: Request, res: Response) => {
  const { current } = activeBookInfo();
  const id = String(req.params.id);
  const rooms = readChatRooms(current.id);
  const next = rooms.filter((r) => r.id !== id);
  if (next.length === rooms.length) {
    res.status(404).json({ error: "找不到這個聊天室。" });
    return;
  }
  saveChatRooms(next, current.id);
  res.json({ ok: true, rooms: next });
});

app.post("/api/chat/rooms/:id/messages", async (req: Request, res: Response) => {
  try {
    const { current } = activeBookInfo();
    const id = String(req.params.id);
    const content = String(req.body?.content || "").trim();
    if (!content) {
      res.status(400).json({ error: "訊息不可空白。" });
      return;
    }
    if (content.length > MAX_CHAT_MESSAGE_CHARS) {
      res.status(400).json({ error: `訊息最多 ${MAX_CHAT_MESSAGE_CHARS} 字，請精簡後再送出。` });
      return;
    }
    const rooms = readChatRooms(current.id);
    const room = rooms.find((r) => r.id === id);
    if (!room) {
      res.status(404).json({ error: "找不到這個聊天室。" });
      return;
    }
    const team = readTeam();
    const participants = room.participants
      .map((mid) => team.find((m) => m.id === mid))
      .filter((m): m is TeamMember => Boolean(m));
    if (!participants.length) {
      res.status(400).json({ error: "聊天室裡的職員都已不在編制中，請先調整成員。" });
      return;
    }

    const settings = readSettings();
    const bibleExcerpt = readBible(current.id).trim().slice(0, 2200);
    const userMsg: ChatMessage = {
      id: uid("msg"),
      role: "user",
      member_id: "",
      member_name: "老闆",
      member_title: "",
      content,
      at: nowSec(),
    };

    const staged: ChatMessage[] = [...room.messages, userMsg];
    const generated: ChatMessage[] = [];
    const namesList = participants.map((p) => `${p.name}（${p.title}）`).join("、");

    for (const speaker of participants) {
      const historyText = formatChatHistory(staged, 2400);
      const prompt = [
        `目前作品：${current.title}`,
        participants.length > 1 ? `在場成員：${namesList}。現在輪到「${speaker.name}」發言，可自然回應老闆與其他成員，不要重複他人句子，不要加名字前綴。` : `現在請只以「${speaker.name}」的身分回覆老闆，不要加名字前綴。`,
        bibleExcerpt ? `故事聖經節錄（只讀參考）：\n${bibleExcerpt}` : "",
        `聊天室紀錄：\n${historyText}`,
        `請以繁體中文自然對話回覆，長度適中（約 80–260 字）。`,
      ]
        .filter(Boolean)
        .join("\n\n");

      const aiRes = await runAiGeneration({
        ...engineOpts(settings),
        system: chatRoleplayBlock(speaker),
        prompt,
        temperature: Math.max(0.3, Math.min(1.05, speaker.temperature)),
        maxTokens: 720,
      });

      const reply = cleanChatReply(aiRes.text, speaker, team);
      if (!reply) {
        throw new Error(`${speaker.name} 沒有回傳有效內容，整輪對話未寫入，請稍後再試。`);
      }

      const staffMsg: ChatMessage = {
        id: uid("msg"),
        role: "staff",
        member_id: speaker.id,
        member_name: speaker.name,
        member_title: speaker.title,
        content: reply,
        at: nowSec(),
      };
      staged.push(staffMsg);
      generated.push(staffMsg);
    }

    // Transactional commit only after every participant replies successfully.
    const isFirstUser = !room.messages.some((m) => m.role === "user");
    if (room.auto_title && isFirstUser) {
      const snippet = chatTitleFromMessage(content);
      if (snippet) room.title = snippet;
      room.auto_title = false;
    }
    room.messages.push(userMsg, ...generated);
    room.updated = nowSec();
    saveChatRooms(rooms, current.id);
    res.json({ ok: true, room, rooms, added: [userMsg, ...generated] });
  } catch (err) {
    res.status(500).json({ error: err instanceof Error ? err.message : "職員聊天室回覆失敗，整輪對話未寫入。" });
  }
});

// Generation
app.post("/api/generate", async (req: Request, res: Response) => {
  try {
    const { current } = activeBookInfo();
    const settings = readSettings();
    const team = readTeam();
    const roleId = String(req.body?.role || "lead_writer");
    const task = String(req.body?.task || "draft");
    const member = team.find((m) => m.id === roleId) || team.find((m) => m.id === "lead_writer") || team[0];
    const perms = normalizePermissions(member.permissions);
    if (member.core && task && !["draft", "hook_review"].includes(task) && perms.length && !perms.includes(task)) {
      res.status(403).json({ error: `${member.name} 的權限不含「${task}」。` });
      return;
    }

    const title = String(req.body?.title || "");
    const brief = String(req.body?.brief || "");
    const context = String(req.body?.context || "");
    const length = Math.max(200, Math.min(4000, Number(req.body?.length || 1200)));
    const bible = readBible(current.id).slice(0, 3500);

    const prompt = [
      title ? `章節標題：${title}` : "",
      bible ? `故事聖經：\n${bible}` : "",
      context ? `相關上下文：\n${context}` : "",
      brief ? `本次創作任務：\n${brief}` : "",
      `建議長度：約 ${length} 字，使用繁體中文輸出。`,
    ]
      .filter(Boolean)
      .join("\n\n");

    const aiRes = await runAiGeneration({
      ...engineOpts(settings),
      system: roleBlock(member),
      prompt,
      temperature: member.temperature,
      maxTokens: Math.min(4096, Math.round(length * 1.8) + 400),
    });

    const draft = stripCatchphrases(aiRes.text, team);
    const evalTokens = aiRes.evalTokens || Math.round(draft.length * 0.8);
    const sec = Math.max(0.1, aiRes.durationMs / 1000);
    lastInferenceStats = {
      label: task,
      eval_tokens_per_sec: Number((evalTokens / sec).toFixed(1)),
      prompt_tokens_per_sec: Number((((aiRes.promptTokens || 200) / sec)).toFixed(1)),
      prompt_tokens: aiRes.promptTokens || 0,
      eval_tokens: evalTokens,
      mode: aiRes.engine === "gemini" ? `Gemini (${aiRes.model})` : aiRes.engine === "external" ? `外部 API (${aiRes.model})` : "llama-server",
      duration_ms: aiRes.durationMs,
      at: nowSec(),
    };

    res.json({
      draft,
      words: countWords(draft),
      model: aiRes.model,
      engine: aiRes.engine,
      role: member.id,
      duration_ms: aiRes.durationMs,
    });
  } catch (err) {
    res.status(500).json({ error: err instanceof Error ? err.message : "生成失敗" });
  }
});

// Engine & Settings
app.get("/api/engine", async (_req: Request, res: Response) => {
  const settings = readSettings();
  const report = buildEngineReport();
  if (settings.ai_engine === "local") {
    report.llama_server = await checkLlamaServer(settings.llama_server_url);
  }
  res.json(report);
});

app.post("/api/engine/benchmark", async (_req: Request, res: Response) => {
  try {
    const settings = readSettings();
    const out = await testAiConnection(engineOpts(settings));
    const sec = Math.max(0.1, out.latency_ms / 1000);
    lastInferenceStats = {
      label: "基準測試",
      eval_tokens_per_sec: Number((32 / sec).toFixed(1)),
      prompt_tokens_per_sec: Number((64 / sec).toFixed(1)),
      prompt_tokens: 64,
      eval_tokens: 32,
      mode: out.engine === "gemini" ? `Gemini (${out.model})` : out.engine === "external" ? `外部 API (${out.model})` : "llama-server",
      duration_ms: out.latency_ms,
      at: nowSec(),
    };
    res.json({ ok: true, stats: lastInferenceStats });
  } catch (err) {
    res.status(500).json({ error: err instanceof Error ? err.message : "基準測試失敗" });
  }
});

app.post("/api/engine/llama-server/start", (_req: Request, res: Response) => {
  res.status(400).json({ ok: false, error: "目前為雲端執行環境，請直接連接外部或本機 llama-server URL，或使用 Gemini / 外部相容 API 引擎。" });
});

app.post("/api/engine/llama-server/stop", (_req: Request, res: Response) => {
  res.json({ ok: true, engine: buildEngineReport() });
});

app.post("/api/settings/runtime", (req: Request, res: Response) => {
  const raw = req.body && typeof req.body === "object" ? { ...req.body } : {};
  // Never store raw API keys in local settings.json
  delete (raw as Record<string, unknown>).api_key;
  if (raw.ai_engine !== undefined && !["gemini", "external", "local"].includes(String(raw.ai_engine))) {
    raw.ai_engine = "gemini";
  }
  const next = saveSettings(raw);
  res.json({ settings: next, engine: buildEngineReport() });
});

// External OpenAI-compatible API settings (non-secret fields only; key lives strictly in process.env.OPENAI_API_KEY)
app.post("/api/settings/api", (req: Request, res: Response) => {
  try {
    const enabled = Boolean(req.body?.enabled);
    const rawBase = String(req.body?.base_url || "").trim();
    const model = String(req.body?.model || "").trim().slice(0, 200);
    const base_url = rawBase ? validateExternalBaseUrl(rawBase) : "";
    const cur = readSettings();
    const ai_engine = enabled ? "external" : (cur.ai_engine === "external" ? "gemini" : cur.ai_engine);
    const next = saveSettings({ api_enabled: enabled, api_base_url: base_url, api_model: model, ai_engine });
    const status = getExternalApiStatus({ enabled: next.api_enabled, base_url: next.api_base_url, model: next.api_model });
    res.json({ ok: true, settings: next, external_api: status, engine: buildEngineReport() });
  } catch (err) {
    res.status(400).json({ error: err instanceof Error ? err.message : "外部 API 設定格式無效。" });
  }
});

app.post("/api/settings/api/models", async (req: Request, res: Response) => {
  try {
    const settings = readSettings();
    const baseUrl = String(req.body?.base_url || settings.api_base_url || process.env.OPENAI_API_BASE_URL || "").trim();
    const models = await fetchExternalModels(baseUrl);
    res.json({ ok: true, models });
  } catch (err) {
    res.status(400).json({ error: err instanceof Error ? err.message : "無法取得模型清單。" });
  }
});

app.post("/api/settings/api/test", async (req: Request, res: Response) => {
  try {
    const settings = readSettings();
    const baseUrl = String(req.body?.base_url || settings.api_base_url || process.env.OPENAI_API_BASE_URL || "").trim();
    const model = String(req.body?.model || settings.api_model || process.env.OPENAI_API_MODEL || "").trim();
    const result = await testAiConnection({
      engine: "external",
      externalBaseUrl: baseUrl,
      externalModel: model,
    });
    res.json({ ok: true, ...result });
  } catch (err) {
    res.status(400).json({ error: formatAiError(err, "external") });
  }
});

app.post("/api/ai/test", async (req: Request, res: Response) => {
  const settings = readSettings();
  const rawEngine = String(req.body?.engine || settings.ai_engine);
  const engine = rawEngine === "local" ? "local" : rawEngine === "external" ? "external" : "gemini";
  try {
    const result = await testAiConnection({
      engine,
      model: String(req.body?.gemini_model || settings.gemini_model),
      llamaServerUrl: String(req.body?.llama_server_url || settings.llama_server_url),
      externalBaseUrl: String(req.body?.api_base_url || settings.api_base_url),
      externalModel: String(req.body?.api_model || settings.api_model),
    });
    res.json({ ok: true, ...result });
  } catch (err) {
    res.status(400).json({ error: formatAiError(err, engine) });
  }
});

// Models
app.get("/api/models", (_req: Request, res: Response) => {
  res.json(listLocalModels());
});

app.post("/api/model/select", (req: Request, res: Response) => {
  const modelPath = String(req.body?.path || "").trim();
  saveSettings({ model_path: modelPath });
  res.json({ path: modelPath });
});

app.post("/api/model/upload", (req: Request, res: Response) => {
  const modelsDir = path.join(DATA_DIR, "models");
  ensureDir(modelsDir);
  const bb = Busboy({ headers: req.headers, limits: { files: 1 } });
  let savedPath = "";
  let fileError = "";

  bb.on("file", (_name, file, info) => {
    const safeName = path.basename(info.filename || "model.gguf").replace(/[^a-zA-Z0-9._-]/g, "_");
    if (!safeName.toLowerCase().endsWith(".gguf")) {
      fileError = "只接受 .gguf 模型檔案。";
      file.resume();
      return;
    }
    savedPath = path.join(modelsDir, safeName);
    const out = fs.createWriteStream(savedPath);
    file.pipe(out);
  });

  bb.on("finish", () => {
    if (fileError) {
      res.status(400).json({ error: fileError });
      return;
    }
    if (!savedPath) {
      res.status(400).json({ error: "未收到模型檔案。" });
      return;
    }
    saveSettings({ model_path: savedPath });
    res.json({ path: savedPath });
  });

  bb.on("error", (err) => {
    res.status(500).json({ error: err instanceof Error ? err.message : "上傳失敗" });
  });

  req.pipe(bb);
});

// Obsidian Vault
app.post("/api/vault", (req: Request, res: Response) => {
  const vaultPath = String(req.body?.path || "").trim();
  if (!vaultPath || !fs.existsSync(vaultPath)) {
    res.status(400).json({ error: "找不到指定的 Vault 資料夾路徑。" });
    return;
  }
  saveSettings({ vault_path: vaultPath });
  res.json({ path: vaultPath });
});

app.get("/api/vault/notes", (_req: Request, res: Response) => {
  const settings = readSettings();
  if (!settings.vault_path || !fs.existsSync(settings.vault_path)) {
    res.json({ notes: [] });
    return;
  }
  const files = fs.readdirSync(settings.vault_path).filter((f) => f.endsWith(".md")).sort();
  res.json({ notes: files.map((f) => ({ name: f, path: path.join(settings.vault_path, f) })) });
});

app.post("/api/vault/import", (req: Request, res: Response) => {
  const settings = readSettings();
  const { current } = activeBookInfo();
  if (!settings.vault_path) {
    res.status(400).json({ error: "請先連接 Obsidian Vault。" });
    return;
  }
  try {
    const filePath = resolveVaultFile(settings.vault_path, String(req.body?.path || ""));
    const content = fs.readFileSync(filePath, "utf8");
    const title = path.basename(filePath, ".md");
    const chapter = createChapter(title, content, current.id);
    res.json(chapter);
  } catch (err) {
    res.status(400).json({ error: err instanceof Error ? err.message : "匯入失敗" });
  }
});

app.post("/api/vault/export", (req: Request, res: Response) => {
  const settings = readSettings();
  if (!settings.vault_path || !fs.existsSync(settings.vault_path)) {
    res.status(400).json({ error: "請先連接 Obsidian Vault。" });
    return;
  }
  const rawTitle = String(req.body?.title || "章節").trim().replace(/[\\/:*?"<>|]/g, "_");
  const content = String(req.body?.content || "");
  const outPath = resolveVaultFile(settings.vault_path, `${rawTitle}.md`);
  fs.writeFileSync(outPath, `# ${rawTitle}\n\n${stripHeading(content)}\n`, "utf8");
  res.json({ ok: true, path: outPath });
});

// Skills
app.get("/api/skills", (_req: Request, res: Response) => {
  res.json({ skills: BUILTIN_SKILLS, custom: listCustomSkills() });
});

app.post("/api/skills", (req: Request, res: Response) => {
  const name = String(req.body?.name || "").trim();
  const content = String(req.body?.content || "");
  if (!name) {
    res.status(400).json({ error: "Skill 名稱不可空白。" });
    return;
  }
  const skill = saveCustomSkill(name, content);
  res.json({ skill });
});

app.post("/api/skills/install", (_req: Request, res: Response) => {
  res.json({ scanned: 0, installed: 0, skipped: 0 });
});

app.use("/api", (req: Request, res: Response) => {
  res.status(404).json({
    error: `找不到此 API 端點（${req.method} ${req.originalUrl}）。若為舊版桌面服務，請確認版本並重新啟動伺服器。`,
  });
});

app.listen(PORT, "0.0.0.0", () => {
  console.log(`紙鳶 Studio running on http://0.0.0.0:${PORT}`);
});
