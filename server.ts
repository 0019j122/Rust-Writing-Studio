import express from "express";
import type { NextFunction, Request, Response } from "express";
import busboy from "busboy";
import { spawn, spawnSync } from "node:child_process";
import { createWriteStream, promises as fs } from "node:fs";
import path from "node:path";
import {
  ApiError,
  PERMISSIONS,
  addFrontmatterField,
  buildReviewPrompt,
  charSliceTail,
  charsCount,
  clamp,
  cleanLlamaOutput,
  cleanLlamaOutputAgainstPrompt,
  cleanWinPath,
  countNonWs,
  dateKeyFromSecs,
  findMember,
  isCustomSkillId,
  languageSpec,
  memberOrDefault,
  normalizeStatus,
  nowMillis,
  nowSeconds,
  oneLine,
  outlineBlock,
  parseLoreResponse,
  parsePlotOptions,
  parseReviewRecord,
  parseSkillMeta,
  persistChapterMeta,
  persistLore,
  persistOutline,
  persistReviews,
  persistSettings,
  persistTeam,
  persistTracker,
  promptBudget,
  readBible,
  readChapterMeta,
  readLore,
  readOutline,
  readReviews,
  readSettings,
  readTeam,
  readTracker,
  recordDailyDelta,
  resolveParagraph,
  reviewSummary,
  roleBlock,
  roleForSkill,
  sanitizeRevisedParagraph,
  sanitizeSlugPart,
  seedInitialWorkspaceIfEmpty,
  skillInstruction,
  slug,
  splitParagraphs,
  stripHeading,
  stripOutputWrapper,
  stripPlaceholderDialogue,
  stripRepeatedContext,
  taskForSkill,
  taskLabel,
  truncateChars,
} from "./studio.ts";
import type {
  Chapter,
  ChapterOutline,
  LoreEntry,
  LoreSuggestion,
  Settings,
  TeamMember,
  Ticket,
} from "./studio.ts";
import {
  LORE_EXTRACT_SCHEMA,
  PLOT_OPTIONS_SCHEMA,
  REVIEW_RECORD_SCHEMA,
  getAiStatus,
  normalizeGeminiModel,
  resolveRoleRoute,
  runGeminiInteraction,
} from "./gemini-engine.ts";

const PORT = Number(process.env.PORT) || 3000;
const HOST = "0.0.0.0";
const ROOT = path.resolve(process.env.STUDIO_DATA_DIR || "studio-data");
const WEB_INDEX = path.resolve("web/index.html");

let cachedSettings: Settings = {};
const cliFlagsCache = new Map<string, string[]>();
let inferenceQueue: Promise<unknown> = Promise.resolve();
let promptSeq = 0;

async function runModel(opts: {
  roleId: string;
  systemInstruction?: string;
  prompt: string;
  nPredict: number;
  temperature: number;
  ctxSize: number;
  responseSchema?: Record<string, unknown>;
}): Promise<{ text: string; engine: string; model: string; thinking_level?: string; latency_ms: number }> {
  const engine = cachedSettings.ai_engine === "local" ? "local" : "gemini";
  if (engine === "gemini") {
    const route = resolveRoleRoute(opts.roleId, cachedSettings);
    const res = await runGeminiInteraction({
      model: route.model,
      thinkingLevel: route.thinkingLevel,
      systemInstruction: opts.systemInstruction,
      input: opts.prompt,
      responseSchema: opts.responseSchema,
    });
    return {
      text: res.text,
      engine: "gemini",
      model: res.model,
      thinking_level: res.thinking_level,
      latency_ms: res.latency_ms,
    };
  }
  const started = Date.now();
  const text = await runLlama(cachedSettings, opts.prompt, opts.nPredict, opts.temperature, opts.ctxSize);
  return {
    text,
    engine: "local",
    model: cachedSettings.model_path ? path.basename(cachedSettings.model_path) : "llama-cli",
    latency_ms: Date.now() - started,
  };
}

function asyncRoute(
  fn: (req: Request, res: Response, next: NextFunction) => Promise<unknown>
) {
  return (req: Request, res: Response, next: NextFunction) => {
    Promise.resolve(fn(req, res, next)).catch(next);
  };
}

function sendError(res: Response, status: number, message: string) {
  res.setHeader("Cache-Control", "no-store");
  res.status(status).json({ error: message });
}

function chapterPath(id: string): string {
  if (!id || !/^[a-zA-Z0-9-]+$/.test(id)) {
    throw ApiError.badRequest("無效的章節識別碼。");
  }
  return path.join(ROOT, "chapters", `${id}.md`);
}

async function chapterExists(id: string): Promise<boolean> {
  try {
    const stat = await fs.stat(chapterPath(id));
    return stat.isFile();
  } catch {
    return false;
  }
}

async function requireChapter(id: string): Promise<void> {
  if (!(await chapterExists(id))) {
    throw ApiError.badRequest(`找不到章節：${id}`);
  }
}

async function loadChapterFile(id: string): Promise<[string, string]> {
  const filePath = chapterPath(id);
  let raw: string;
  try {
    raw = await fs.readFile(filePath, "utf8");
  } catch {
    throw ApiError.badRequest(`找不到章節：${id}`);
  }
  const firstLine = raw.split(/\r?\n/)[0] || "未命名章節";
  const title = firstLine.replace(/^#+/, "").trim() || "未命名章節";
  return [title, stripHeading(raw)];
}

async function saveSettings(next: Settings): Promise<void> {
  await persistSettings(ROOT, next);
  cachedSettings = { ...next };
}

function withInferenceLock<T>(fn: () => Promise<T>): Promise<T> {
  const run = inferenceQueue.then(fn, fn);
  inferenceQueue = run.catch(() => undefined);
  return run;
}

function detectLlamaFlags(llamaCli: string): string[] {
  const cached = cliFlagsCache.get(llamaCli);
  if (cached) return cached;
  const flags: string[] = [];
  try {
    const result = spawnSync(llamaCli, ["--help"], {
      encoding: "utf8",
      timeout: 5000,
    });
    const help = `${result.stdout || ""}${result.stderr || ""}`;
    if (help.includes("--single-turn")) flags.push("--single-turn");
    else if (help.includes("-no-cnv")) flags.push("-no-cnv");
    if (help.includes("--no-display-prompt")) flags.push("--no-display-prompt");
    if (help.includes("--reasoning-budget")) flags.push("--reasoning-budget", "0");
  } catch {
    // llama-cli unavailable; handled during execution
  }
  cliFlagsCache.set(llamaCli, flags);
  return flags;
}

async function runLlama(
  settings: Settings,
  prompt: string,
  nPredict: number,
  temperature: number,
  ctxSize: number
): Promise<string> {
  if (!settings.model_path) {
    throw ApiError.badRequest("尚未設定 GGUF 模型，請先到「模型與硬體」頁面載入模型。");
  }
  const model = cleanWinPath(settings.model_path);
  let meta;
  try {
    meta = await fs.stat(model);
  } catch (err) {
    throw ApiError.badRequest(`找不到模型檔案：${model}（${err instanceof Error ? err.message : String(err)}）`);
  }
  if (!meta.isFile() || meta.size < 10_000_000) {
    throw ApiError.badRequest(
      `模型檔案明顯不完整（目前僅 ${(meta.size / 1_000_000).toFixed(1)} MB，4B GGUF 應大於 2GB）：${model}。請重新下載完整模型後再按「設定模型路徑」。`
    );
  }
  const llamaCli = cleanWinPath(
    settings.llama_cli_path?.trim() ? settings.llama_cli_path.trim() : "llama-cli"
  );
  const gpuLayers = settings.gpu_layers ?? 999;
  const clampedCtx = clamp(ctxSize, 2048, 32768);
  const clampedTemp = clamp(temperature, 0.05, 1.5);
  const repeatPenalty = clamp(settings.repeat_penalty ?? 1.1, 0.8, 2.0);
  const topP = clamp(settings.top_p ?? 0.92, 0.1, 1.0);
  const clampedPredict = clamp(nPredict, 64, 4096);

  return withInferenceLock(async () => {
    const seq = promptSeq++;
    const promptPath = path.join(ROOT, `.prompt-${nowMillis()}-${seq}.txt`);
    await fs.writeFile(promptPath, prompt, "utf8");
    const extraFlags = detectLlamaFlags(llamaCli);
    const args = [
      "-m",
      model,
      "-f",
      promptPath,
      "-n",
      String(clampedPredict),
      "-c",
      String(clampedCtx),
      "--temp",
      clampedTemp.toFixed(2),
      "--repeat-penalty",
      repeatPenalty.toFixed(2),
      "--top-p",
      topP.toFixed(2),
      "-ngl",
      String(gpuLayers),
      ...extraFlags,
    ];

    try {
      const { stdout, stderr, code } = await new Promise<{
        stdout: string;
        stderr: string;
        code: number | null;
      }>((resolve, reject) => {
        const child = spawn(llamaCli, args, { stdio: ["ignore", "pipe", "pipe"] });
        let out = "";
        let err = "";
        const timer = setTimeout(() => {
          child.kill("SIGKILL");
          reject(
            ApiError.badRequest(
              "llama-cli 推論逾時（超過 300 秒）。請縮短篇幅、降低 ctx-size，或確認 GPU/模型設定。"
            )
          );
        }, 300_000);
        child.stdout.on("data", (chunk: Buffer) => {
          out += chunk.toString("utf8");
        });
        child.stderr.on("data", (chunk: Buffer) => {
          err += chunk.toString("utf8");
        });
        child.on("error", (spawnErr: NodeJS.ErrnoException) => {
          clearTimeout(timer);
          if (spawnErr.code === "ENOENT") {
            reject(
              ApiError.badRequest(
                `找不到 llama-cli（目前設定：${llamaCli}）。目前環境為雲端容器，未安裝本機 llama.cpp / GPU 後端；若於本機執行，請安裝 llama.cpp 並將 llama-cli 加入 PATH 或在「模型與硬體」填入執行檔完整路徑。`
              )
            );
          } else {
            reject(ApiError.internal(spawnErr));
          }
        });
        child.on("close", (exitCode) => {
          clearTimeout(timer);
          resolve({ stdout: out, stderr: err, code: exitCode });
        });
      });

      if (code !== 0) {
        const trimmedErr = stderr.trim();
        const hint =
          trimmedErr.includes("failed to read key-value pairs") ||
          trimmedErr.includes("failed to load model")
            ? "模型可能損毀、GGUF 版本過新或 VRAM 不足；請確認檔案完整，並嘗試降低 ctx-size / gpu_layers。"
            : "請檢查 llama-cli 版本、模型格式與 GPU 設定。";
        throw ApiError.badRequest(`GGUF 推論失敗：${trimmedErr.slice(0, 1000)}\n${hint}`);
      }
      const draft = cleanLlamaOutputAgainstPrompt(stdout, prompt);
      if (!draft) {
        if (stdout.includes("[Start thinking]") || stdout.includes("<think>")) {
          throw ApiError.badRequest(
            "模型把 token 預算全部花在英文思考過程（Thinking Process），尚未輸出正文。請提高「目標字數」、改用非推理型 4B 模型，或確認 llama-cli 支援 --reasoning-budget 0。"
          );
        }
        throw ApiError.badRequest("模型沒有輸出內容；請檢查模型格式、ctx-size 與推論參數，或再試一次。");
      }
      return draft;
    } finally {
      await fs.unlink(promptPath).catch(() => undefined);
    }
  });
}

function cleanPermissions(permissions: string[]): string[] {
  const cleaned: string[] = [];
  for (const p of permissions) {
    if (!(PERMISSIONS as readonly string[]).includes(p)) {
      throw ApiError.badRequest(`未知的權限：${p}`);
    }
    if (!cleaned.includes(p)) cleaned.push(p);
  }
  return cleaned;
}

async function createChapterRecord(titleRaw: string, contentRaw?: string | null): Promise<Chapter> {
  const title = (titleRaw || "").trim();
  if (!title || charsCount(title) > 120) {
    throw ApiError.badRequest("章節標題不可空白，且需在 120 字以內。");
  }
  const id = `chapter-${nowMillis()}`;
  const content =
    contentRaw && contentRaw.trim().length > 0 ? contentRaw : `# ${title}\n\n`;
  await fs.writeFile(chapterPath(id), content, "utf8");
  const meta = await readChapterMeta(ROOT);
  const maxOrder = Object.values(meta).reduce(
    (max, entry) => (typeof entry.order === "number" && entry.order > max ? entry.order : max),
    -1
  );
  const nextOrder = maxOrder + 1;
  meta[id] = { status: "draft", order: nextOrder };
  await persistChapterMeta(ROOT, meta).catch(() => undefined);
  const initialWords = countNonWs(stripHeading(content));
  if (initialWords > 0) await recordDailyDelta(ROOT, initialWords);
  return {
    id,
    title,
    content,
    words: countNonWs(content),
    updated: nowSeconds(),
    status: "draft",
    order: nextOrder,
  };
}

async function selectModelByPath(rawPath: string) {
  const raw = (rawPath || "").trim();
  if (!raw) throw ApiError.badRequest("請提供模型檔案路徑。");
  const candidate = path.dirname(raw) === "." && !path.isAbsolute(raw)
    ? path.join(ROOT, "models", raw)
    : raw;
  if (path.extname(candidate).toLowerCase() !== ".gguf") {
    throw ApiError.badRequest("模型檔案必須使用 .gguf 副檔名。");
  }
  let canonical: string;
  try {
    canonical = await fs.realpath(candidate);
  } catch (err) {
    throw ApiError.badRequest(`找不到模型檔案：${err instanceof Error ? err.message : String(err)}`);
  }
  const stat = await fs.stat(canonical);
  if (!stat.isFile() || stat.size < 10_000_000) {
    throw ApiError.badRequest(
      "模型檔案無效或明顯不完整（4B GGUF 通常大於 2GB）；請重新下載完整模型。"
    );
  }
  const handle = await fs.open(canonical, "r");
  try {
    const buf = Buffer.alloc(4);
    await handle.read(buf, 0, 4, 0);
    if (buf.toString("ascii") !== "GGUF") {
      throw ApiError.badRequest("模型檔案標頭不是 GGUF；請確認檔案完整且格式正確。");
    }
  } finally {
    await handle.close();
  }
  const displayPath = cleanWinPath(canonical);
  const next = { ...cachedSettings, model_path: displayPath };
  await saveSettings(next);
  return {
    ok: true,
    path: displayPath,
    size: stat.size,
    message: "GGUF 已設定；推論時會交由 llama-cli 載入。",
  };
}

const app = express();
app.use(express.json({ limit: "5mb" }));

// Serve main UI
app.get(
  "/",
  asyncRoute(async (_req, res) => {
    const html = await fs.readFile(WEB_INDEX, "utf8");
    res.setHeader("Content-Type", "text/html; charset=utf-8");
    res.send(html);
  })
);

app.get("/api/health", (_req, res) => {
  res.json({
    ok: true,
    version: "0.2.0",
    engine: cachedSettings.ai_engine === "local" ? "local" : "gemini",
  });
});

app.get(
  "/api/workspace",
  asyncRoute(async (_req, res) => {
    const chaptersDir = path.join(ROOT, "chapters");
    await fs.mkdir(chaptersDir, { recursive: true });
    const dirEntries = await fs.readdir(chaptersDir);
    const meta = await readChapterMeta(ROOT);
    const chapters: Chapter[] = [];
    for (const file of dirEntries) {
      if (!file.endsWith(".md")) continue;
      const fullPath = path.join(chaptersDir, file);
      const content = await fs.readFile(fullPath, "utf8");
      const stat = await fs.stat(fullPath);
      const id = file.slice(0, -3);
      const entryMeta = meta[id];
      const title =
        (content.split(/\r?\n/)[0] || "未命名章節").replace(/^#+/, "").trim() || "未命名章節";
      chapters.push({
        id,
        title,
        content,
        words: countNonWs(content),
        updated: Math.floor(stat.mtimeMs / 1000),
        status: normalizeStatus(entryMeta?.status || "draft"),
        order: typeof entryMeta?.order === "number" ? entryMeta.order : null,
      });
    }
    chapters.sort((a, b) => {
      const ao = a.order ?? Number.MAX_SAFE_INTEGER;
      const bo = b.order ?? Number.MAX_SAFE_INTEGER;
      if (ao !== bo) return ao - bo;
      const idCmp = a.id.localeCompare(b.id);
      if (idCmp !== 0) return idCmp;
      return (b.updated ?? 0) - (a.updated ?? 0);
    });

    const [bible, team, outline, tracker, lore, reviews] = await Promise.all([
      readBible(ROOT),
      readTeam(ROOT),
      readOutline(ROOT),
      readTracker(ROOT),
      readLore(ROOT),
      readReviews(ROOT),
    ]);
    const lorePending = lore.suggestions.filter((item) => item.status === "pending");
    const members = team.map((m) => ({
      id: m.id,
      name: m.name,
      role: `${m.department}・${m.title}`,
      group: m.group,
      core: m.core,
    }));
    res.json({
      chapters,
      members,
      team,
      settings: cachedSettings,
      workspace: ROOT,
      bible,
      outline,
      tracker,
      lore_pending: lorePending,
      reviews_latest: reviews.latest,
      review_summary: reviewSummary(reviews),
      ai_status: getAiStatus(cachedSettings),
    });
  })
);

app.post(
  "/api/chapter",
  asyncRoute(async (req, res) => {
    const chapter = await createChapterRecord(req.body?.title, req.body?.content);
    res.json(chapter);
  })
);

app.put(
  "/api/chapter/:id",
  asyncRoute(async (req, res) => {
    const id = String(req.params.id);
    const title = String(req.body?.title || "").trim();
    if (!title || charsCount(title) > 120) {
      throw ApiError.badRequest("章節標題不可空白，且需在 120 字以內。");
    }
    const filePath = chapterPath(id);
    const rawBody = String(req.body?.content || "");
    const content = `# ${title}\n\n${rawBody.replace(/^#+/, "").trimStart()}`;
    let oldWords = 0;
    try {
      const old = await fs.readFile(filePath, "utf8");
      oldWords = countNonWs(stripHeading(old));
    } catch {
      oldWords = 0;
    }
    const newWords = countNonWs(stripHeading(content));
    await fs.writeFile(filePath, content, "utf8");
    await recordDailyDelta(ROOT, newWords - oldWords);
    res.json({
      ok: true,
      words: countNonWs(content),
      updated: nowSeconds(),
    });
  })
);

app.delete(
  "/api/chapter/:id",
  asyncRoute(async (req, res) => {
    const id = String(req.params.id);
    const filePath = chapterPath(id);
    try {
      await fs.unlink(filePath);
    } catch (err) {
      if ((err as NodeJS.ErrnoException).code === "ENOENT") {
        throw ApiError.badRequest("章節不存在或已被刪除。");
      }
      throw err;
    }
    const meta = await readChapterMeta(ROOT);
    delete meta[id];
    await persistChapterMeta(ROOT, meta).catch(() => undefined);

    const reviews = await readReviews(ROOT);
    const hadLatest = id in reviews.latest;
    delete reviews.latest[id];
    const beforeLen = reviews.history.length;
    reviews.history = reviews.history.filter((r) => r.chapter_id !== id);
    if (hadLatest || reviews.history.length !== beforeLen) {
      await persistReviews(ROOT, reviews).catch(() => undefined);
    }

    const outline = await readOutline(ROOT);
    const hadOutline = id in outline.chapters;
    const hadOptions = id in outline.options;
    delete outline.chapters[id];
    delete outline.options[id];
    if (hadOutline || hadOptions) {
      await persistOutline(ROOT, outline).catch(() => undefined);
    }
    res.json({ ok: true });
  })
);

app.post(
  "/api/chapter/:id/status",
  asyncRoute(async (req, res) => {
    const id = String(req.params.id);
    chapterPath(id);
    const status = normalizeStatus(String(req.body?.status || "").trim());
    const meta = await readChapterMeta(ROOT);
    meta[id] = { ...(meta[id] || {}), status };
    await persistChapterMeta(ROOT, meta);
    res.json({ ok: true, id, status });
  })
);

app.post(
  "/api/chapter/order",
  asyncRoute(async (req, res) => {
    const ids = Array.isArray(req.body?.ids) ? req.body.ids.map(String) : [];
    const files = await fs.readdir(path.join(ROOT, "chapters"));
    const existing = new Set(files.filter((f) => f.endsWith(".md")).map((f) => f.slice(0, -3)));
    const meta = await readChapterMeta(ROOT);
    ids.forEach((id: string, index: number) => {
      chapterPath(id);
      if (!existing.has(id)) throw ApiError.badRequest(`找不到章節：${id}`);
      meta[id] = { ...(meta[id] || {}), order: index };
    });
    await persistChapterMeta(ROOT, meta);
    res.json({ ok: true, ids });
  })
);

// Team endpoints
app.post(
  "/api/team",
  asyncRoute(async (req, res) => {
    const body = req.body || {};
    const name = String(body.name || "").trim();
    if (!name || charsCount(name) > 40) {
      throw ApiError.badRequest("成員名稱必填，且需在 40 字以內。");
    }
    const title = String(body.title || "").trim() || "讀者";
    if (charsCount(title) > 30) throw ApiError.badRequest("職稱需在 30 字以內。");
    const department = String(body.department || "").trim() || "閱讀檢討組";
    if (charsCount(department) > 40) throw ApiError.badRequest("部門需在 40 字以內。");
    const group = String(body.group || "").trim() || department;
    if (charsCount(group) > 40) throw ApiError.badRequest("組別需在 40 字以內。");
    const personality = truncateChars(String(body.personality || "").trim(), 300);
    if (!personality) throw ApiError.badRequest("人格特質必填，請描述這位成員的性格。");
    let systemPrompt = String(body.system_prompt || "").trim();
    if (!systemPrompt) {
      systemPrompt = `你是紙鳶工作室的${title}（${department}）。人格特質：${personality}。只依職務範圍提供協助，不超出授權。`;
    }
    if (charsCount(systemPrompt) > 4000) {
      throw ApiError.badRequest("系統提示詞最多 4,000 字。");
    }
    const checklist = (Array.isArray(body.checklist) ? body.checklist : [])
      .map((item: unknown) => truncateChars(String(item).trim(), 160))
      .filter(Boolean)
      .slice(0, 16);
    const permissions = cleanPermissions(
      Array.isArray(body.permissions) ? body.permissions.map(String) : []
    );
    const temperature = clamp(
      typeof body.temperature === "number" ? body.temperature : 0.8,
      0.05,
      1.5
    );
    const team = await readTeam(ROOT);
    const millis = nowMillis();
    let id = `member-${millis}`;
    let suffix = 1;
    while (team.some((m) => m.id === id)) {
      id = `member-${millis}-${suffix++}`;
    }
    const member: TeamMember = {
      id,
      name,
      title,
      department,
      group,
      focus: truncateChars(String(body.focus || "").trim(), 300),
      personality,
      voice: truncateChars(String(body.voice || "").trim(), 300),
      quirks: truncateChars(String(body.quirks || "").trim(), 300),
      taboo: truncateChars(String(body.taboo || "").trim(), 300),
      system_prompt: systemPrompt,
      checklist,
      permissions,
      temperature,
      core: false,
    };
    team.push(member);
    await persistTeam(ROOT, team);
    res.json({ ok: true, member, team });
  })
);

app.put(
  "/api/team/:id",
  asyncRoute(async (req, res) => {
    const id = String(req.params.id);
    const body = req.body || {};
    const team = await readTeam(ROOT);
    const idx = team.findIndex((m) => m.id === id);
    if (idx < 0) throw ApiError.badRequest(`找不到成員職務：${id}`);
    const member = team[idx];

    if (body.name !== undefined) {
      const name = String(body.name).trim();
      if (!name || charsCount(name) > 40) {
        throw ApiError.badRequest("成員名稱必填，且需在 40 字以內。");
      }
      member.name = name;
    }
    if (body.title !== undefined) {
      const title = String(body.title).trim();
      if (!title || charsCount(title) > 30) {
        throw ApiError.badRequest("職稱必填，且需在 30 字以內。");
      }
      member.title = title;
    }
    if (body.department !== undefined) {
      const department = String(body.department).trim();
      if (!department || charsCount(department) > 40) {
        throw ApiError.badRequest("部門必填，且需在 40 字以內。");
      }
      member.department = department;
    }
    if (body.group !== undefined) {
      const group = String(body.group).trim();
      if (!group || charsCount(group) > 40) {
        throw ApiError.badRequest("組別必填，且需在 40 字以內。");
      }
      member.group = group;
    }
    if (body.focus !== undefined) member.focus = truncateChars(String(body.focus).trim(), 300);
    if (body.personality !== undefined) {
      const p = truncateChars(String(body.personality).trim(), 300);
      if (!p) throw ApiError.badRequest("人格特質必填，請描述這位成員的性格。");
      member.personality = p;
    }
    if (body.voice !== undefined) member.voice = truncateChars(String(body.voice).trim(), 300);
    if (body.quirks !== undefined) member.quirks = truncateChars(String(body.quirks).trim(), 300);
    if (body.taboo !== undefined) member.taboo = truncateChars(String(body.taboo).trim(), 300);
    if (body.system_prompt !== undefined) {
      const sp = String(body.system_prompt).trim();
      if (!sp || charsCount(sp) > 4000) {
        throw ApiError.badRequest("系統提示詞必填，且最多 4,000 字。");
      }
      member.system_prompt = sp;
    }
    if (Array.isArray(body.checklist)) {
      member.checklist = body.checklist
        .map((item: unknown) => truncateChars(String(item).trim(), 160))
        .filter(Boolean)
        .slice(0, 16);
    }
    if (Array.isArray(body.permissions)) {
      if (member.core && body.permissions.length === 0) {
        throw ApiError.badRequest("核心職務至少需要一項權限。");
      }
      member.permissions = cleanPermissions(body.permissions.map(String));
    }
    if (typeof body.temperature === "number") {
      member.temperature = clamp(body.temperature, 0.05, 1.5);
    }
    await persistTeam(ROOT, team);
    res.json({ ok: true, member, team });
  })
);

app.delete(
  "/api/team/:id",
  asyncRoute(async (req, res) => {
    const id = String(req.params.id);
    const team = await readTeam(ROOT);
    const idx = team.findIndex((m) => m.id === id);
    if (idx < 0) throw ApiError.badRequest(`找不到成員：${id}`);
    if (team[idx].core) {
      throw ApiError.badRequest(
        `「${team[idx].name}」是核心職務，屬於必要產線角色，不能裁員；可調整其職務與人格設定。`
      );
    }
    team.splice(idx, 1);
    await persistTeam(ROOT, team);
    res.json({ ok: true, team });
  })
);

// Outline endpoints
app.post(
  "/api/outline/volume",
  asyncRoute(async (req, res) => {
    const body = req.body || {};
    const title = String(body.title || "").trim();
    if (!title || charsCount(title) > 120) {
      throw ApiError.badRequest("卷名必填，且需在 120 字以內。");
    }
    const outline = await readOutline(ROOT);
    const reqId = typeof body.id === "string" ? body.id.trim() : "";
    let volume;
    if (reqId) {
      const existing = outline.volumes.find((v) => v.id === reqId);
      if (!existing) throw ApiError.badRequest("找不到要更新的卷。");
      existing.title = title;
      existing.summary = truncateChars(String(body.summary || "").trim(), 600);
      existing.goal = truncateChars(String(body.goal || "").trim(), 600);
      existing.mid = truncateChars(String(body.mid || "").trim(), 600);
      existing.climax = truncateChars(String(body.climax || "").trim(), 600);
      existing.hook = truncateChars(String(body.hook || "").trim(), 600);
      volume = existing;
    } else {
      const maxOrder = outline.volumes.reduce((m, v) => Math.max(m, v.order), -1);
      volume = {
        id: `vol-${nowMillis()}`,
        title,
        summary: truncateChars(String(body.summary || "").trim(), 600),
        goal: truncateChars(String(body.goal || "").trim(), 600),
        mid: truncateChars(String(body.mid || "").trim(), 600),
        climax: truncateChars(String(body.climax || "").trim(), 600),
        hook: truncateChars(String(body.hook || "").trim(), 600),
        order: maxOrder + 1,
      };
      outline.volumes.push(volume);
    }
    outline.volumes.sort((a, b) => a.order - b.order);
    await persistOutline(ROOT, outline);
    res.json({ ok: true, volume, volumes: outline.volumes });
  })
);

app.delete(
  "/api/outline/volume/:id",
  asyncRoute(async (req, res) => {
    const id = String(req.params.id);
    const outline = await readOutline(ROOT);
    const before = outline.volumes.length;
    outline.volumes = outline.volumes.filter((v) => v.id !== id);
    if (outline.volumes.length === before) throw ApiError.badRequest("找不到要刪除的卷。");
    for (const ch of Object.values(outline.chapters)) {
      if (ch.volume_id === id) ch.volume_id = "";
    }
    await persistOutline(ROOT, outline);
    res.json({ ok: true, volumes: outline.volumes });
  })
);

app.put(
  "/api/outline/chapter/:id",
  asyncRoute(async (req, res) => {
    const id = String(req.params.id);
    await requireChapter(id);
    const body = req.body || {};
    const outline = await readOutline(ROOT);
    const existing: ChapterOutline = outline.chapters[id] || {
      volume_id: "",
      goal: "",
      obstacle: "",
      turn: "",
      cost: "",
      hook: "",
      beats: [],
      chosen_option: null,
      hook_review: "",
    };
    const rawBeats = Array.isArray(body.beats) ? body.beats : [];
    const beats = rawBeats
      .map((beat: Record<string, unknown>, idx: number) => {
        const text = truncateChars(String(beat?.text || "").trim(), 400);
        if (!text) return null;
        const rawId = typeof beat?.id === "string" ? beat.id.trim() : "";
        const beatId =
          rawId && /^[a-zA-Z0-9-]+$/.test(rawId) ? rawId : `beat-${nowMillis()}-${idx}`;
        return { id: beatId, text, done: Boolean(beat?.done) };
      })
      .filter((b: { id: string; text: string; done: boolean } | null): b is { id: string; text: string; done: boolean } => b !== null);

    const entry: ChapterOutline = {
      volume_id: String(body.volume_id || "").trim(),
      goal: truncateChars(String(body.goal || "").trim(), 500),
      obstacle: truncateChars(String(body.obstacle || "").trim(), 500),
      turn: truncateChars(String(body.turn || "").trim(), 500),
      cost: truncateChars(String(body.cost || "").trim(), 500),
      hook: truncateChars(String(body.hook || "").trim(), 500),
      beats,
      chosen_option: body.chosen_option ?? existing.chosen_option ?? null,
      hook_review:
        typeof body.hook_review === "string"
          ? truncateChars(body.hook_review.trim(), 4000)
          : existing.hook_review || "",
    };
    outline.chapters[id] = entry;
    await persistOutline(ROOT, outline);
    res.json({ ok: true, chapter_id: id, outline: entry });
  })
);

// Plot options
app.post(
  "/api/plot/options",
  asyncRoute(async (req, res) => {
    const body = req.body || {};
    const chapterId = String(body.chapter_id || "");
    const [title, chBody] = await loadChapterFile(chapterId);
    const ctxSize = clamp(cachedSettings.ctx_size ?? 8192, 2048, 32768);
    const [team, outline, bible] = await Promise.all([
      readTeam(ROOT),
      readOutline(ROOT),
      readBible(ROOT),
    ]);
    const chief = memberOrDefault(team, "chief_editor");
    const chapterOutline = outline.chapters[chapterId];
    const outlineText = chapterOutline ? outlineBlock(chapterOutline) : "";
    const [bibleLimit, contextLimit] = promptBudget(ctxSize);
    const rawContext = String(body.context || "").trim() ? String(body.context) : chBody;
    const contextTrimmed = charSliceTail(cleanLlamaOutput(rawContext).trim(), contextLimit);
    const [langLabel, langRule] = languageSpec(body.language);

    let prompt = "你是紙鳶工作室的專業創作團隊成員。直接輸出結果，不要解釋、不要 Markdown 圍欄。\n";
    prompt += `${langRule}\n[輸出語言]${langLabel}\n${roleBlock(chief)}\n`;
    prompt += "[任務] 劇情推演：根據章綱、故事聖經與前文尾段，提出 3 個「下一幕劇情走向」選項。\n";
    prompt += "要求：每個選項必須有明確的衝突點與代價；三個選項要有明顯差異（例如：正面衝突／情報反轉／關係破裂）；不要寫正文，只寫走向。\n";
    prompt += '[只輸出 JSON 陣列] 格式：\n[{"title":"8字內標題","direction":"40字內走向","conflict":"20字內衝突點","hook":"20字內留下的鉤子"}]\n';
    prompt += `[章節]${title}\n[章綱]\n${outlineText.trim() || "（尚未填寫；請依故事聖經與前文合理推演）"}\n`;
    prompt += `[故事聖經節選]\n${truncateChars(bible.trim(), bibleLimit)}\n`;
    prompt += `[前文與本章草稿尾段]\n${contextTrimmed.trim() || "（本章尚未動筆）"}\n`;
    if (String(body.brief || "").trim()) {
      prompt += `[使用者補充]\n${truncateChars(String(body.brief).trim(), 400)}\n`;
    }
    prompt += "再次提醒：只輸出 3 個選項的 JSON 陣列，不要任何其他文字。\n[輸出]\n";

    const run = await runModel({
      roleId: "chief_editor",
      systemInstruction: `${langRule}\n${roleBlock(chief)}\n只輸出規定的 JSON 陣列，不要任何額外解說。`,
      prompt,
      nPredict: 560,
      temperature: clamp(chief.temperature, 0.5, 0.95),
      ctxSize,
      responseSchema: PLOT_OPTIONS_SCHEMA,
    });
    const raw = run.text;
    const options = parsePlotOptions(raw);
    if (options.length === 0) {
      throw ApiError.badRequest(
        `總編沒有回傳可解析的劇情選項（JSON）。原始輸出節錄：${truncateChars(raw.trim(), 240)}`
      );
    }
    const created = nowSeconds();
    const updatedOutline = await readOutline(ROOT);
    updatedOutline.options[chapterId] = {
      created,
      options,
      raw: truncateChars(raw.trim(), 2000),
    };
    await persistOutline(ROOT, updatedOutline);
    res.json({
      ok: true,
      chapter_id: chapterId,
      options,
      created,
      meta: { engine: run.engine, model: run.model, thinking_level: run.thinking_level, latency_ms: run.latency_ms },
    });
  })
);

app.post(
  "/api/plot/choose",
  asyncRoute(async (req, res) => {
    const chapterId = String(req.body?.chapter_id || "");
    const optionId = String(req.body?.option_id || "");
    await requireChapter(chapterId);
    const outline = await readOutline(ROOT);
    const option = outline.options[chapterId]?.options?.find((o) => o.id === optionId);
    if (!option) throw ApiError.badRequest("找不到這個劇情選項，請重新推演。");
    const entry: ChapterOutline = outline.chapters[chapterId] || {
      volume_id: "",
      goal: "",
      obstacle: "",
      turn: "",
      cost: "",
      hook: "",
      beats: [],
      chosen_option: null,
      hook_review: "",
    };
    entry.chosen_option = option;
    outline.chapters[chapterId] = entry;
    await persistOutline(ROOT, outline);
    res.json({ ok: true, chapter_id: chapterId, chosen_option: option, outline: entry });
  })
);

// Review tickets & partial revision
app.post(
  "/api/review/tickets",
  asyncRoute(async (req, res) => {
    const body = req.body || {};
    const chapterId = String(body.chapter_id || "");
    const [chapterTitle, fileBody] = await loadChapterFile(chapterId);
    const chBody =
      typeof body.content === "string" && body.content.trim()
        ? stripHeading(body.content)
        : fileBody;
    if (!chBody.trim()) {
      throw ApiError.badRequest("章節目前沒有正文，請先生成或寫下初稿。");
    }
    const ctxSize = clamp(cachedSettings.ctx_size ?? 8192, 2048, 32768);
    const [team, reviews, outline, bible] = await Promise.all([
      readTeam(ROOT),
      readReviews(ROOT),
      readOutline(ROOT),
      readBible(ROOT),
    ]);
    const editor = memberOrDefault(team, "harsh_editor");
    const round = clamp(Number(body.round) || 1, 1, 3);
    const previous = reviews.latest[chapterId];
    const outlineText = outline.chapters[chapterId] ? outlineBlock(outline.chapters[chapterId]) : "";
    const [langLabel, langRule] = languageSpec(body.language);
    const prompt = buildReviewPrompt(
      editor,
      chapterTitle,
      chBody,
      bible,
      outlineText,
      previous,
      round,
      langLabel,
      langRule,
      ctxSize
    );
    const run = await runModel({
      roleId: "harsh_editor",
      systemInstruction: `${langRule}\n${roleBlock(editor)}\n只輸出規定的 JSON 物件，不要 markdown 圍欄或任何解釋。`,
      prompt,
      nPredict: 1100,
      temperature: clamp(editor.temperature, 0.2, 0.7),
      ctxSize,
      responseSchema: REVIEW_RECORD_SCHEMA,
    });
    const raw = run.text;
    let record;
    try {
      record = parseReviewRecord(raw, chapterId, chapterTitle, round);
    } catch (err) {
      throw ApiError.badRequest(
        `毒舌責編沒有回傳可解析的退修單（JSON）。原始輸出節錄：${err instanceof Error ? err.message : String(err)}`
      );
    }
    const latestReviews = await readReviews(ROOT);
    latestReviews.latest[chapterId] = record;
    latestReviews.history.push(record);
    if (latestReviews.history.length > 300) {
      latestReviews.history.splice(0, latestReviews.history.length - 300);
    }
    await persistReviews(ROOT, latestReviews);
    res.json({
      ok: true,
      record,
      review_summary: reviewSummary(latestReviews),
      meta: { engine: run.engine, model: run.model, thinking_level: run.thinking_level, latency_ms: run.latency_ms },
    });
  })
);

app.post(
  "/api/review/revise",
  asyncRoute(async (req, res) => {
    const body = req.body || {};
    const chapterId = String(body.chapter_id || "");
    const [chapterTitle] = await loadChapterFile(chapterId);
    const reviews = await readReviews(ROOT);
    const latest = reviews.latest[chapterId];
    if (!latest) throw ApiError.badRequest("此章還沒有退修單，請先執行毒舌責編審稿。");
    const wanted =
      Array.isArray(body.ticket_ids) && body.ticket_ids.length > 0
        ? new Set(body.ticket_ids.map(Number))
        : null;
    const selected = latest.tickets.filter((t) =>
      wanted ? wanted.has(t.id) : !latest.resolved_ids.includes(t.id)
    );
    if (selected.length === 0) {
      throw ApiError.badRequest("沒有可處理的退修點（可能已全部修過，或尚未勾選）。");
    }
    const paragraphs = splitParagraphs(stripHeading(String(body.content || "")));
    if (paragraphs.length === 0) throw ApiError.badRequest("章節目前沒有正文，無法局部重寫。");

    const targets = new Map<number, Ticket[]>();
    const skipped: Array<Record<string, unknown>> = [];
    for (const ticket of selected) {
      const idx = resolveParagraph(paragraphs, ticket);
      if (idx === null) {
        skipped.push({
          ticket_id: ticket.id,
          issue: ticket.issue,
          reason: "退修單沒有可定位的「第N段」或原文引用，找不到對應段落。",
        });
      } else {
        const list = targets.get(idx) || [];
        list.push(ticket);
        targets.set(idx, list);
      }
    }
    if (targets.size === 0) {
      const firstIssue = skipped[0]?.issue ? `第一條：${skipped[0].issue}` : "";
      throw ApiError.badRequest(
        `退修單的段落位置與原文引用都無法對應到正文段落，請重新產生退修單（需含『第N段』或原文引用）。${firstIssue}`
      );
    }

    const ctxSize = clamp(cachedSettings.ctx_size ?? 8192, 2048, 32768);
    const [team, bible, outline] = await Promise.all([
      readTeam(ROOT),
      readBible(ROOT),
      readOutline(ROOT),
    ]);
    const writer = memberOrDefault(team, "lead_writer");
    const outlineText = outline.chapters[chapterId] ? outlineBlock(outline.chapters[chapterId]) : "";
    const [bibleLimit, contextLimit] = promptBudget(ctxSize);
    const [langLabel, langRule] = languageSpec(body.language);

    const changes: Array<Record<string, unknown>> = [];
    const failures: Array<Record<string, unknown>> = [];
    const appliedIds: number[] = [];

    for (const [index, tickets] of Array.from(targets.entries()).sort((a, b) => a[0] - b[0])) {
      const original = paragraphs[index];
      const neighborLimit = Math.max(250, Math.floor(contextLimit / 3));
      const previous =
        index > 0
          ? `【前一段（只讀，不要重寫）】\n${charSliceTail(paragraphs[index - 1].trim(), neighborLimit)}\n`
          : "";
      const next =
        index + 1 < paragraphs.length
          ? `【下一段（只讀，不要重寫）】\n${truncateChars(paragraphs[index + 1].trim(), neighborLimit)}\n`
          : "";
      const ticketLines = tickets
        .map(
          (t) =>
            `- #${t.id} [${t.kind || "其他"}／${t.severity}] 問題：${t.issue}；修改指令：${t.instruction}`
        )
        .join("\n");
      let prompt = "你是紙鳶工作室的專業創作團隊成員。直接輸出重寫後的段落，不要解釋、不要 Markdown 圍欄。\n";
      prompt += `${langRule}\n[輸出語言]${langLabel}\n${roleBlock(writer)}\n`;
      prompt += "[任務] 局部重寫：只重寫被退修的那一段，解決退修單指出的問題。保留角色、視角、時態、情節功能與段落長度（與原段相近）；不要輸出整章、不要輸出其他段落、不要解釋。\n";
      prompt += `[故事聖經節選]\n${truncateChars(bible.trim(), Math.min(bibleLimit, 1000))}\n`;
      if (outlineText.trim()) prompt += `[本章章綱]\n${truncateChars(outlineText.trim(), 500)}\n`;
      prompt += `[待重寫段落位置] 第${index + 1}段（共${paragraphs.length}段）\n${previous}${next}[退修單]\n${ticketLines}\n[原段落]\n${original}\n`;
      prompt += "再次提醒：只輸出重寫後的這一段正文（單一段落、不要空行），不要標題、不要解釋、不要引號、不要重寫前後段落。\n[輸出]\n";

      const nPredict = clamp(Math.round(countNonWs(original) * 1.9 + 140), 220, 1000);
      const temperature = clamp(writer.temperature - 0.12, 0.35, 0.9);
      try {
        const run = await runModel({
          roleId: "lead_writer",
          systemInstruction: `${langRule}\n${roleBlock(writer)}\n只輸出重寫後的這一段正文，不要標題、不要解釋、不要重寫前後段落。`,
          prompt,
          nPredict,
          temperature,
          ctxSize,
        });
        const raw = run.text;
        const revised = sanitizeRevisedParagraph(
          stripOutputWrapper(raw),
          original,
          index > 0 ? paragraphs[index - 1] : null,
          index + 1 < paragraphs.length ? paragraphs[index + 1] : null
        );
        if (!revised) {
          failures.push({
            paragraph_index: index,
            ticket_ids: tickets.map((t) => t.id),
            reason: "模型輸出重複了原段或相鄰段落，已忽略這次重寫。",
          });
          continue;
        }
        paragraphs[index] = revised;
        const ids = tickets.map((t) => t.id);
        appliedIds.push(...ids);
        changes.push({ paragraph_index: index, ticket_ids: ids, before: original, after: revised });
      } catch (err) {
        failures.push({
          paragraph_index: index,
          ticket_ids: tickets.map((t) => t.id),
          reason: err instanceof Error ? err.message : String(err),
        });
      }
    }

    if (appliedIds.length === 0) {
      throw ApiError.badRequest(`局部重寫全部失敗：${failures[0]?.reason || "未知錯誤"}`);
    }

    const revision = stripPlaceholderDialogue(paragraphs.join("\n\n"));
    const updatedRecord = {
      ...latest,
      resolved_ids: Array.from(new Set([...latest.resolved_ids, ...appliedIds])),
    };
    const latestReviews = await readReviews(ROOT);
    if (latestReviews.latest[chapterId]?.id === updatedRecord.id) {
      latestReviews.latest[chapterId] = updatedRecord;
    }
    for (let i = latestReviews.history.length - 1; i >= 0; i--) {
      if (latestReviews.history[i].id === updatedRecord.id) {
        latestReviews.history[i] = updatedRecord;
        break;
      }
    }
    await persistReviews(ROOT, latestReviews);
    res.json({
      ok: true,
      revision,
      changes,
      skipped: [...skipped, ...failures],
      applied_ticket_ids: appliedIds,
      title: chapterTitle,
      record: updatedRecord,
    });
  })
);

// Lore endpoints
app.post(
  "/api/lore/extract",
  asyncRoute(async (req, res) => {
    const body = req.body || {};
    const chapterId = String(body.chapter_id || "");
    const [title, fileBody] = await loadChapterFile(chapterId);
    const chBody =
      typeof body.content === "string" && body.content.trim()
        ? stripHeading(body.content)
        : fileBody;
    if (!chBody.trim()) throw ApiError.badRequest("章節目前沒有正文，無法提取設定。");
    const ctxSize = clamp(cachedSettings.ctx_size ?? 8192, 2048, 32768);
    const [team, bible] = await Promise.all([readTeam(ROOT), readBible(ROOT)]);
    const keeper = memberOrDefault(team, "lore_keeper");
    const [bibleLimit] = promptBudget(ctxSize);
    const bodyLimit = ctxSize <= 4096 ? 2400 : ctxSize <= 8192 ? 4800 : 7000;
    const [langLabel, langRule] = languageSpec(body.language);

    let prompt = "你是紙鳶工作室的專業團隊成員。只輸出規定的 JSON，不要 markdown 圍欄、不要解釋。\n";
    prompt += `${langRule}\n[輸出語言]${langLabel}\n${roleBlock(keeper)}\n`;
    prompt += "[任務] 設定提取：閱讀章節正文，只提取「故事聖經尚未記載或需要更新」的新設定。category 限：人物／道具／地點／時間線／規則／伏筆；name 寫名稱；fact 用 30 字內寫出對後續有約束力的新事實；evidence 引用原文 10 到 25 字。沒有新設定就回傳空陣列，不要硬湊。\n";
    prompt += '[只輸出 JSON] 格式：{"summary":"30字內摘要","entries":[{"category":"人物","name":"名稱","fact":"新事實","evidence":"原文引用"}]}\n';
    prompt += `[章節]${title}\n[故事聖經節錄]\n${truncateChars(bible.trim(), bibleLimit)}\n`;
    prompt += `[章節正文]\n${truncateChars(chBody.trim(), bodyLimit)}\n再次提醒：只輸出 JSON 物件，entries 最多 8 條。\n[輸出]\n`;

    const run = await runModel({
      roleId: "lore_keeper",
      systemInstruction: `${langRule}\n${roleBlock(keeper)}\n只輸出規定的 JSON 物件，不要 markdown 圍欄或任何解釋。`,
      prompt,
      nPredict: 900,
      temperature: clamp(keeper.temperature, 0.15, 0.5),
      ctxSize,
      responseSchema: LORE_EXTRACT_SCHEMA,
    });
    const raw = run.text;
    let parsed: { summary: string; entries: LoreEntry[] };
    try {
      parsed = parseLoreResponse(raw);
    } catch (err) {
      throw ApiError.badRequest(
        `設定師沒有回傳可解析的 JSON。原始輸出節錄：${err instanceof Error ? err.message : String(err)}`
      );
    }
    if (parsed.entries.length === 0) {
      return res.json({
        ok: true,
        suggestion: null,
        message: "設定師沒有找到需要新增的設定（可能都已在故事聖經中）。",
      });
    }
    const suggestion: LoreSuggestion = {
      id: `lore-${nowMillis()}`,
      chapter_id: chapterId,
      chapter_title: title,
      created: nowSeconds(),
      status: "pending",
      summary: parsed.summary,
      entries: parsed.entries,
      raw: truncateChars(raw.trim(), 3000),
    };
    const lore = await readLore(ROOT);
    lore.suggestions.push(suggestion);
    while (lore.suggestions.length > 60) {
      const doneIdx = lore.suggestions.findIndex((item) => item.status !== "pending");
      lore.suggestions.splice(doneIdx >= 0 ? doneIdx : 0, 1);
    }
    await persistLore(ROOT, lore);
    res.json({
      ok: true,
      suggestion,
      lore_pending: lore.suggestions.filter((item) => item.status === "pending"),
    });
  })
);

app.post(
  "/api/lore/apply",
  asyncRoute(async (req, res) => {
    const id = String(req.body?.id || "");
    const indexes = Array.isArray(req.body?.indexes) ? req.body.indexes.map(Number) : null;
    const lore = await readLore(ROOT);
    const entry = lore.suggestions.find((s) => s.id === id);
    if (!entry) throw ApiError.badRequest("找不到這筆設定提案（可能已處理）。");
    if (entry.status !== "pending") throw ApiError.badRequest("這筆設定提案已處理過。");
    const chosen =
      indexes && indexes.length > 0
        ? indexes
            .map((i: number) => entry.entries[i])
            .filter((x: LoreEntry | undefined): x is LoreEntry => Boolean(x))
        : entry.entries;
    if (chosen.length === 0) {
      throw ApiError.badRequest("請至少勾選一條要寫入故事聖經的設定。");
    }
    let bible = await readBible(ROOT);
    if (bible.trimEnd()) bible = `${bible.trimEnd()}\n`;
    const chapterTitle = entry.chapter_title.trim() || "未命名章節";
    bible += `\n## 設定補充｜${chapterTitle}（${dateKeyFromSecs(entry.created)}）\n`;
    if (entry.summary.trim()) bible += `> 設定師摘要：${entry.summary.trim()}\n`;
    for (const item of chosen) {
      const name = item.name.trim() || "未命名";
      const evidence = item.evidence.trim() ? `（依據：${item.evidence.trim()}）` : "";
      bible += `- **【${item.category}】${name}**：${item.fact}${evidence}\n`;
    }
    await fs.writeFile(path.join(ROOT, "bible.md"), bible, "utf8");
    entry.status = "applied";
    await persistLore(ROOT, lore);
    res.json({
      ok: true,
      bible,
      applied: chosen.length,
      lore_pending: lore.suggestions.filter((s) => s.status === "pending"),
    });
  })
);

app.post(
  "/api/lore/:id/dismiss",
  asyncRoute(async (req, res) => {
    const id = String(req.params.id);
    const lore = await readLore(ROOT);
    const entry = lore.suggestions.find((s) => s.id === id);
    if (!entry) throw ApiError.badRequest("找不到這筆設定提案（可能已處理）。");
    entry.status = "dismissed";
    await persistLore(ROOT, lore);
    res.json({
      ok: true,
      lore_pending: lore.suggestions.filter((s) => s.status === "pending"),
    });
  })
);

// Tracker endpoints
app.put(
  "/api/tracker/goals",
  asyncRoute(async (req, res) => {
    const tracker = await readTracker(ROOT);
    tracker.daily_goal = clamp(Number(req.body?.daily_goal) || 2000, 300, 20000);
    tracker.book_goal = clamp(Number(req.body?.book_goal) || 100000, 1000, 10_000_000);
    await persistTracker(ROOT, tracker);
    res.json({
      ok: true,
      daily_goal: tracker.daily_goal,
      book_goal: tracker.book_goal,
      tracker,
    });
  })
);

app.post(
  "/api/tracker/foreshadow",
  asyncRoute(async (req, res) => {
    const body = req.body || {};
    const title = String(body.title || "").trim();
    if (!title || charsCount(title) > 120) {
      throw ApiError.badRequest("伏筆標題必填，且需在 120 字以內。");
    }
    const tracker = await readTracker(ROOT);
    const now = nowSeconds();
    const rawStatus =
      typeof body.status === "string"
        ? body.status.trim() === "paid" ||
          body.status.trim() === "已回收" ||
          body.status.trim() === "回收"
          ? "paid"
          : body.status.trim() === "dropped" ||
              body.status.trim() === "棄置" ||
              body.status.trim() === "放棄"
            ? "dropped"
            : "open"
        : undefined;
    const reqId = typeof body.id === "string" ? body.id.trim() : "";
    const existing = reqId ? tracker.foreshadowing.find((f) => f.id === reqId) : undefined;
    let saved;
    if (existing) {
      existing.title = title;
      existing.planted_chapter = truncateChars(String(body.planted_chapter || "").trim(), 120);
      existing.planted_chapter_id = String(body.planted_chapter_id || "").trim();
      existing.note = truncateChars(String(body.note || "").trim(), 800);
      existing.payoff_chapter = truncateChars(String(body.payoff_chapter || "").trim(), 120);
      if (rawStatus) existing.status = rawStatus;
      existing.updated = now;
      saved = existing;
    } else {
      saved = {
        id: `fs-${nowMillis()}`,
        title,
        planted_chapter: truncateChars(String(body.planted_chapter || "").trim(), 120),
        planted_chapter_id: String(body.planted_chapter_id || "").trim(),
        note: truncateChars(String(body.note || "").trim(), 800),
        status: rawStatus || "open",
        payoff_chapter: truncateChars(String(body.payoff_chapter || "").trim(), 120),
        created: now,
        updated: now,
      };
      tracker.foreshadowing.push(saved);
    }
    await persistTracker(ROOT, tracker);
    res.json({ ok: true, item: saved, foreshadowing: tracker.foreshadowing });
  })
);

app.delete(
  "/api/tracker/foreshadow/:id",
  asyncRoute(async (req, res) => {
    const id = String(req.params.id);
    const tracker = await readTracker(ROOT);
    const before = tracker.foreshadowing.length;
    tracker.foreshadowing = tracker.foreshadowing.filter((f) => f.id !== id);
    if (tracker.foreshadowing.length === before) {
      throw ApiError.badRequest(`找不到伏筆：${id}`);
    }
    await persistTracker(ROOT, tracker);
    res.json({ ok: true, foreshadowing: tracker.foreshadowing });
  })
);

app.post(
  "/api/tracker/character",
  asyncRoute(async (req, res) => {
    const body = req.body || {};
    const name = String(body.name || "").trim();
    if (!name || charsCount(name) > 60) {
      throw ApiError.badRequest("角色名稱必填，且需在 60 字以內。");
    }
    const tracker = await readTracker(ROOT);
    const now = nowSeconds();
    const affection = clamp(Math.trunc(Number(body.affection) || 0), -100, 100);
    const reqId = typeof body.id === "string" ? body.id.trim() : "";
    const existing = reqId ? tracker.characters.find((c) => c.id === reqId) : undefined;
    let saved;
    if (existing) {
      existing.name = name;
      existing.role = truncateChars(String(body.role || "").trim(), 80);
      existing.status = truncateChars(String(body.status || "").trim(), 200);
      existing.affection = affection;
      existing.notes = truncateChars(String(body.notes || "").trim(), 800);
      existing.updated = now;
      saved = existing;
    } else {
      saved = {
        id: `char-${nowMillis()}`,
        name,
        role: truncateChars(String(body.role || "").trim(), 80),
        status: truncateChars(String(body.status || "").trim(), 200),
        affection,
        notes: truncateChars(String(body.notes || "").trim(), 800),
        updated: now,
      };
      tracker.characters.push(saved);
    }
    await persistTracker(ROOT, tracker);
    res.json({ ok: true, item: saved, characters: tracker.characters });
  })
);

app.delete(
  "/api/tracker/character/:id",
  asyncRoute(async (req, res) => {
    const id = String(req.params.id);
    const tracker = await readTracker(ROOT);
    const before = tracker.characters.length;
    tracker.characters = tracker.characters.filter((c) => c.id !== id);
    if (tracker.characters.length === before) {
      throw ApiError.badRequest(`找不到角色：${id}`);
    }
    await persistTracker(ROOT, tracker);
    res.json({ ok: true, characters: tracker.characters });
  })
);

// Bible endpoints
app.get(
  "/api/bible",
  asyncRoute(async (_req, res) => {
    res.json({ bible: await readBible(ROOT) });
  })
);

app.put(
  "/api/bible",
  asyncRoute(async (req, res) => {
    const bible = String(req.body?.bible ?? "");
    if (Buffer.byteLength(bible, "utf8") > 200_000) {
      throw ApiError.badRequest("故事聖經內容過長（上限 200,000 字元）。");
    }
    await fs.writeFile(path.join(ROOT, "bible.md"), bible, "utf8");
    res.json({ ok: true });
  })
);

// Models & runtime settings
app.get(
  "/api/models",
  asyncRoute(async (_req, res) => {
    const dir = path.join(ROOT, "models");
    const models: Array<Record<string, unknown>> = [];
    try {
      const files = await fs.readdir(dir);
      for (const name of files) {
        if (name.endsWith(".part") || name.startsWith(".")) continue;
        if (!name.toLowerCase().endsWith(".gguf")) continue;
        const full = path.join(dir, name);
        const stat = await fs.stat(full).catch(() => null);
        models.push({
          name,
          path: cleanWinPath(full),
          size: stat?.size ?? 0,
          updated: stat ? Math.floor(stat.mtimeMs / 1000) : null,
        });
      }
      models.sort((a, b) => String(a.name).localeCompare(String(b.name)));
    } catch {
      // models dir doesn't exist yet
    }
    res.json({ directory: cleanWinPath(dir), models });
  })
);

app.post(
  "/api/model/select",
  asyncRoute(async (req, res) => {
    res.json(await selectModelByPath(String(req.body?.path || "")));
  })
);

app.post("/api/model/upload", (req, res, next) => {
  const MAX_BYTES = 20 * 1024 * 1024 * 1024;
  const dir = path.join(ROOT, "models");
  let finished = false;
  let targetPath: string | null = null;
  let tempPath: string | null = null;
  let uploadError: ApiError | null = null;
  let filePromise: Promise<void> | null = null;

  const fail = (err: ApiError) => {
    if (finished) return;
    finished = true;
    if (tempPath) fs.unlink(tempPath).catch(() => undefined);
    next(err);
  };

  let bb;
  try {
    bb = busboy({ headers: req.headers });
  } catch (err) {
    return next(ApiError.badRequest(err instanceof Error ? err.message : String(err)));
  }

  bb.on("file", (_field, file, info) => {
    const filename = info.filename || "model.gguf";
    if (!filename.toLowerCase().endsWith(".gguf")) {
      file.resume();
      uploadError = ApiError.badRequest("只接受 .gguf 模型檔案。");
      return;
    }
    const safeName = filename.replace(/[^a-zA-Z0-9._-]/g, "");
    if (!safeName || safeName === ".gguf") {
      file.resume();
      uploadError = ApiError.badRequest("模型檔名無效。");
      return;
    }

    filePromise = (async () => {
      await fs.mkdir(dir, { recursive: true });
      const finalPath = path.join(dir, safeName);
      const partPath = path.join(dir, `${safeName}.part`);
      tempPath = partPath;
      const ws = createWriteStream(partPath);
      let written = 0;

      await new Promise<void>((resolve, reject) => {
        file.on("data", (chunk: Buffer) => {
          written += chunk.length;
          if (written > MAX_BYTES) {
            file.destroy();
            ws.destroy();
            reject(ApiError.badRequest("模型檔案不可超過 20 GB。"));
          }
        });
        file.on("error", reject);
        ws.on("error", reject);
        ws.on("finish", resolve);
        file.pipe(ws);
      });

      if (written < 10_000_000) {
        await fs.unlink(partPath).catch(() => undefined);
        throw ApiError.badRequest(
          "上傳檔案太小或中斷，無法作為 GGUF 模型；原有的本機模型未被覆蓋。"
        );
      }
      const handle = await fs.open(partPath, "r");
      try {
        const hdr = Buffer.alloc(4);
        await handle.read(hdr, 0, 4, 0);
        if (hdr.toString("ascii") !== "GGUF") {
          await fs.unlink(partPath).catch(() => undefined);
          throw ApiError.badRequest("檔案標頭不是 GGUF；原有的本機模型未被覆蓋。");
        }
      } finally {
        await handle.close();
      }
      await fs.rename(partPath, finalPath);
      tempPath = null;
      targetPath = finalPath;
    })().catch((err) => {
      uploadError = err instanceof ApiError ? err : ApiError.internal(err);
      if (tempPath) fs.unlink(tempPath).catch(() => undefined);
    });
  });

  bb.on("error", (err) => fail(ApiError.badRequest(err instanceof Error ? err.message : String(err))));
  bb.on("close", async () => {
    if (finished) return;
    if (filePromise) await filePromise;
    if (uploadError) return fail(uploadError);
    if (!targetPath) return fail(ApiError.badRequest("請選擇 GGUF 檔案。"));
    try {
      const result = await selectModelByPath(targetPath);
      finished = true;
      res.json(result);
    } catch (err) {
      fail(err instanceof ApiError ? err : ApiError.internal(err));
    }
  });

  req.pipe(bb);
});

app.post(
  "/api/settings/runtime",
  asyncRoute(async (req, res) => {
    const body = req.body || {};
    const next: Settings = { ...cachedSettings };
    if (typeof body.llama_cli_path === "string") {
      const trimmed = body.llama_cli_path.trim();
      next.llama_cli_path = trimmed || null;
    }
    if (typeof body.gpu_layers === "number") next.gpu_layers = clamp(Math.trunc(body.gpu_layers), 0, 999);
    if (typeof body.ctx_size === "number") next.ctx_size = clamp(Math.trunc(body.ctx_size), 2048, 32768);
    if (typeof body.temperature === "number") next.temperature = clamp(body.temperature, 0.1, 1.5);
    if (typeof body.repeat_penalty === "number") next.repeat_penalty = clamp(body.repeat_penalty, 0.8, 2.0);
    if (typeof body.top_p === "number") next.top_p = clamp(body.top_p, 0.1, 1.0);
    if (typeof body.context_previous_chapters === "number") {
      next.context_previous_chapters = clamp(Math.trunc(body.context_previous_chapters), 1, 20);
    }
    if (body.ai_engine === "gemini" || body.ai_engine === "local") {
      next.ai_engine = body.ai_engine;
    }
    if (typeof body.gemini_model === "string" && body.gemini_model.trim()) {
      next.gemini_model = normalizeGeminiModel(body.gemini_model);
    }
    await saveSettings(next);
    res.json({ ok: true, settings: next, ai_status: getAiStatus(next) });
  })
);

app.post(
  "/api/ai/test",
  asyncRoute(async (_req, res) => {
    const engine = cachedSettings.ai_engine === "local" ? "local" : "gemini";
    if (engine === "gemini") {
      const route = resolveRoleRoute("lead_writer", cachedSettings);
      const result = await runGeminiInteraction({
        model: route.model,
        thinkingLevel: "minimal",
        systemInstruction: "你是連線測試助理，只回覆「OK」兩個英文字母。",
        input: "請回覆 OK",
      });
      return res.json({
        ok: true,
        engine: "gemini",
        model: result.model,
        latency_ms: result.latency_ms,
        reply: truncateChars(result.text, 40),
      });
    }
    const started = Date.now();
    const out = await runLlama(cachedSettings, "請回覆 OK", 32, 0.2, cachedSettings.ctx_size ?? 4096);
    res.json({
      ok: true,
      engine: "local",
      model: cachedSettings.model_path ? path.basename(cachedSettings.model_path) : "llama-cli",
      latency_ms: Date.now() - started,
      reply: truncateChars(out, 40),
    });
  })
);

// Generate endpoint
app.post(
  "/api/generate",
  asyncRoute(async (req, res) => {
    const body = req.body || {};
    const brief = String(body.brief || "").trim();
    if (!brief) throw ApiError.badRequest("請先輸入本次創作的核心構想。");
    const team = await readTeam(ROOT);
    const skillId = typeof body.skill === "string" && body.skill ? body.skill : "chapter";
    let skill: string;
    if (["chapter", "outline", "dialogue", "review", "revision", "proofread"].includes(skillId)) {
      skill = skillInstruction(skillId);
    } else if (isCustomSkillId(skillId)) {
      try {
        skill = await fs.readFile(path.join(ROOT, "skills", skillId), "utf8");
      } catch (err) {
        throw ApiError.badRequest(`無法讀取自訂 Skill：${err instanceof Error ? err.message : String(err)}`);
      }
    } else {
      throw ApiError.badRequest("指定的 Skill 不存在或識別碼無效。");
    }

    const task =
      typeof body.task === "string" && body.task.trim()
        ? body.task.trim()
        : taskForSkill(skillId);
    const roleId =
      typeof body.role === "string" && body.role.trim()
        ? body.role.trim()
        : roleForSkill(skillId);
    const member = findMember(team, roleId);
    if (!member) throw ApiError.badRequest(`找不到職務角色：${roleId}`);
    if (!member.permissions.includes(task)) {
      throw ApiError.badRequest(
        `權限不足：${member.name}（${member.department}・${member.title}）無權執行「${taskLabel(task)}」。請切換對應職務的 Skill，或到「工作室編制」調整職務權限。`
      );
    }

    const safeContext = String(body.context || "");
    const stage = String(body.stage || "撰寫");
    const rating =
      body.rating === "r18"
        ? "R18（成人向，允許明確色情描寫，角色皆為明確同意的成年人）"
        : "一般（不含露骨性描寫）";
    const targetLen = clamp(Number(body.length) || 1200, 200, 4000);
    const nPredict = clamp(Math.round(targetLen * 1.6), 256, 2048);
    const ctxSize = clamp(Number(body.ctx_size) || cachedSettings.ctx_size || 8192, 2048, 32768);
    const temperature = clamp(
      Number(body.temperature ?? member.temperature ?? cachedSettings.temperature ?? 0.8),
      0.1,
      1.5
    );
    const repeatPenalty = clamp(
      Number(body.repeat_penalty ?? cachedSettings.repeat_penalty ?? 1.1),
      0.8,
      2.0
    );
    const topP = clamp(Number(body.top_p ?? cachedSettings.top_p ?? 0.92), 0.1, 1.0);

    const [bibleLimit, contextLimit, skillLimit] = promptBudget(ctxSize);
    const bible = await readBible(ROOT);
    const bibleBlock = bible.trim()
      ? truncateChars(bible.trim(), bibleLimit)
      : "（尚未設定；請遵守既有內容與使用者指示）";
    const contextTrimmed = stripPlaceholderDialogue(
      charSliceTail(cleanLlamaOutput(safeContext).trim(), contextLimit)
    );
    const [langLabel, langRule] = languageSpec(body.language);

    let outlineText = "";
    const chapterId = typeof body.chapter_id === "string" ? body.chapter_id.trim() : "";
    if (chapterId) {
      const outline = await readOutline(ROOT);
      if (outline.chapters[chapterId]) outlineText = outlineBlock(outline.chapters[chapterId]);
    }
    const outlineTrimmed = truncateChars(outlineText.trim(), Math.max(400, Math.floor(bibleLimit / 2)));

    let prompt =
      "你是紙鳶工作室的專業創作團隊成員。直接輸出內容，不要解釋、不要 Markdown 圍欄、不要重複指令。\n";
    prompt += `${langRule}\n[輸出語言]${langLabel}\n${roleBlock(member)}\n`;
    prompt += `[內容分級]${rating}\n[任務指示]\n${truncateChars(skill.trim(), skillLimit)}\n`;
    prompt += `[章節]${String(body.title || "").trim()}\n[階段]${stage}\n[目標字數]約${targetLen}字（可略少但要完整）\n`;
    prompt += `[故事聖經／不可違背]\n${bibleBlock.trim()}\n`;
    if (outlineTrimmed) prompt += `[本章三級大綱／必須遵守]\n${outlineTrimmed}\n`;
    prompt += `[本次指示]\n${brief}\n[前文／草稿（僅供銜接，嚴禁重複輸出）]\n${contextTrimmed.trim()}\n`;
    prompt += `再次提醒：只輸出「${langLabel}」的新內容，從前文最後一句之後直接續寫；不要重複前文、不要輸出任何思考過程、英文分析或對指令的解說。\n[輸出]\n`;

    const run = await runModel({
      roleId: member.id,
      systemInstruction: `${langRule}\n${roleBlock(member)}\n直接輸出內容，不要解釋、不要 Markdown 圍欄、不要重複前文或指令。`,
      prompt,
      nPredict,
      temperature,
      ctxSize,
    });
    let draft = run.text;
    draft = stripRepeatedContext(draft, safeContext);
    draft = stripPlaceholderDialogue(draft);
    res.json({
      draft,
      meta: {
        engine: run.engine,
        model: run.model,
        thinking_level: run.thinking_level,
        latency_ms: run.latency_ms,
        n_predict: nPredict,
        ctx_size: ctxSize,
        temperature,
        repeat_penalty: repeatPenalty,
        top_p: topP,
        language: langLabel,
        role: member.id,
        role_name: `${member.title}・${member.name}`,
        task,
      },
    });
  })
);

// Obsidian Vault endpoints
app.post(
  "/api/vault",
  asyncRoute(async (req, res) => {
    const raw = String(req.body?.path || "").trim();
    if (!raw) throw ApiError.badRequest("請指定 Obsidian Vault 資料夾。");
    let canonical: string;
    try {
      canonical = await fs.realpath(raw);
    } catch (err) {
      throw ApiError.badRequest(`無法開啟資料夾：${err instanceof Error ? err.message : String(err)}`);
    }
    const stat = await fs.stat(canonical);
    if (!stat.isDirectory()) throw ApiError.badRequest("請指定 Obsidian Vault 資料夾。");
    const displayPath = cleanWinPath(canonical);
    await saveSettings({ ...cachedSettings, vault_path: displayPath });
    res.json({ ok: true, path: displayPath });
  })
);

app.get(
  "/api/vault/notes",
  asyncRoute(async (_req, res) => {
    const vault = cachedSettings.vault_path;
    if (!vault) throw ApiError.badRequest("請先設定 Obsidian Vault 資料夾。");
    const notes: string[] = [];
    const stack: string[] = [vault];
    while (stack.length > 0 && notes.length < 500) {
      const dir = stack.pop()!;
      const entries = await fs.readdir(dir, { withFileTypes: true });
      for (const entry of entries) {
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) {
          if (!entry.name.startsWith(".")) stack.push(full);
        } else if (entry.isFile() && entry.name.endsWith(".md")) {
          notes.push(path.relative(vault, full).replace(/\\/g, "/"));
        }
        if (notes.length >= 500) break;
      }
    }
    notes.sort();
    res.json({ notes });
  })
);

app.post(
  "/api/vault/import",
  asyncRoute(async (req, res) => {
    const vault = cachedSettings.vault_path;
    if (!vault) throw ApiError.badRequest("請先設定 Obsidian Vault 資料夾。");
    const base = await fs.realpath(vault);
    const candidate = path.join(base, String(req.body?.path || ""));
    let canonical: string;
    try {
      canonical = await fs.realpath(candidate);
    } catch (err) {
      throw ApiError.badRequest(`找不到筆記：${err instanceof Error ? err.message : String(err)}`);
    }
    const rel = path.relative(base, canonical);
    if (rel.startsWith("..") || path.isAbsolute(rel) || !canonical.endsWith(".md")) {
      throw ApiError.badRequest("只允許匯入 Vault 內的 Markdown 筆記。");
    }
    const content = await fs.readFile(canonical, "utf8");
    const title = path.basename(canonical, ".md") || "Obsidian 筆記";
    res.json(await createChapterRecord(title, content));
  })
);

app.post(
  "/api/vault/export",
  asyncRoute(async (req, res) => {
    const vault = cachedSettings.vault_path;
    if (!vault) throw ApiError.badRequest("請先設定 Obsidian Vault 資料夾。");
    const dir = path.join(vault, "Rust Writing Studio");
    await fs.mkdir(dir, { recursive: true });
    const title = String(req.body?.title || "untitled");
    const baseName = slug(title).slice(0, 100);
    const filename = baseName ? `${baseName}.md` : `chapter-${nowMillis()}.md`;
    await fs.writeFile(
      path.join(dir, filename),
      `# ${title}\n\n${String(req.body?.content || "")}`,
      "utf8"
    );
    res.json({ ok: true });
  })
);

// Skills endpoints
app.get(
  "/api/skills",
  asyncRoute(async (_req, res) => {
    const dir = path.join(ROOT, "skills");
    await fs.mkdir(dir, { recursive: true });
    const entries = await fs.readdir(dir, { withFileTypes: true });
    const custom: Array<Record<string, unknown>> = [];
    for (const entry of entries) {
      if (!entry.isFile() || !entry.name.endsWith(".md")) continue;
      const content = await fs.readFile(path.join(dir, entry.name), "utf8");
      const meta = parseSkillMeta(content);
      const title =
        (meta.name && truncateChars(oneLine(meta.name), 80)) || entry.name.slice(0, -3);
      const description = meta.description ? truncateChars(oneLine(meta.description), 240) : "";
      custom.push({
        id: entry.name,
        name: title,
        description,
        custom: true,
        installed: Boolean(meta.installed_from),
        installed_from: meta.installed_from,
        size: Buffer.byteLength(content, "utf8"),
      });
    }
    custom.sort((a, b) => {
      const cmp = String(a.name).toLowerCase().localeCompare(String(b.name).toLowerCase());
      return cmp !== 0 ? cmp : String(a.id).localeCompare(String(b.id));
    });
    res.json({
      skills: [
        { id: "chapter", name: "輕小說章節生成", description: "波浪節奏、角色聲線、章尾鉤子" },
        { id: "outline", name: "長篇三級大綱", description: "總綱 → 卷綱 → 章綱" },
        { id: "dialogue", name: "角色對話工作坊", description: "動作、表情與潛台詞" },
        { id: "review", name: "雙輪檢討彙整", description: "閱讀檢查、編輯彙整、修改方向" },
        { id: "revision", name: "依檢討意見修訂", description: "保留原作核心，依審稿意見完成修訂稿" },
        { id: "proofread", name: "繁體中文校對", description: "用詞、標點與段落節奏" },
      ],
      custom,
    });
  })
);

app.post(
  "/api/skills",
  asyncRoute(async (req, res) => {
    const name = String(req.body?.name || "").trim();
    const content = String(req.body?.content || "").trim();
    if (!name || !content || name.length > 80 || content.length > 20_000) {
      throw ApiError.badRequest("Skill 名稱與內容必填；名稱最多 80 字，內容最多 20,000 字。");
    }
    const baseName = slug(name).slice(0, 100);
    const filename = baseName ? `${baseName}.md` : `skill-${nowMillis()}.md`;
    const dir = path.join(ROOT, "skills");
    await fs.mkdir(dir, { recursive: true });
    await fs.writeFile(path.join(dir, filename), content, "utf8");
    res.json({ ok: true, id: filename });
  })
);

app.post(
  "/api/skills/install",
  asyncRoute(async (_req, res) => {
    const MAX_DEPTH = 5;
    const SKIP_DIRS = new Set(["node_modules", "target", "dist", "build", "__pycache__"]);
    const dir = path.join(ROOT, "skills");
    await fs.mkdir(dir, { recursive: true });
    const stack: Array<{ dir: string; depth: number }> = [{ dir, depth: 0 }];
    const found: string[] = [];

    while (stack.length > 0) {
      const current = stack.pop()!;
      const entries = await fs.readdir(current.dir, { withFileTypes: true });
      const childDirs: string[] = [];
      for (const entry of entries) {
        const full = path.join(current.dir, entry.name);
        if (entry.isDirectory()) {
          if (
            current.depth >= MAX_DEPTH ||
            entry.name.startsWith(".") ||
            entry.name.startsWith("_") ||
            SKIP_DIRS.has(entry.name)
          ) {
            continue;
          }
          childDirs.push(full);
        } else if (entry.isFile() && entry.name.toLowerCase() === "skill.md") {
          found.push(full);
        }
      }
      childDirs.sort().reverse();
      for (const child of childDirs) stack.push({ dir: child, depth: current.depth + 1 });
    }
    found.sort();

    let installed = 0;
    let skipped = 0;
    const items: Array<Record<string, unknown>> = [];
    for (let index = 0; index < found.length; index++) {
      const filePath = found[index];
      const rel = path.relative(dir, filePath);
      const parentParts = path
        .dirname(rel)
        .split(path.sep)
        .filter((p) => p && p !== "." && p.toLowerCase() !== "skills")
        .map(sanitizeSlugPart)
        .filter(Boolean);
      const skillSlug = parentParts.join("__") || `skill-${index + 1}`;
      const id = `${skillSlug}.md`;
      const from = rel.replace(/\\/g, "/");
      const dest = path.join(dir, id);
      const existed = await fs
        .stat(dest)
        .then(() => true)
        .catch(() => false);
      const content = await fs.readFile(filePath, "utf8");
      const meta = parseSkillMeta(content);
      const title =
        (meta.name && truncateChars(oneLine(meta.name), 80)) || skillSlug.replace(/__/g, " / ");
      if (existed) {
        skipped++;
      } else {
        await fs.writeFile(dest, addFrontmatterField(content, "installed_from", from), "utf8");
        installed++;
      }
      items.push({ id, name: title, from, installed: !existed });
    }
    res.json({ ok: true, scanned: found.length, installed, skipped, skills: items });
  })
);

// Error handler matching Rust ApiError response format
app.use((err: unknown, _req: Request, res: Response, _next: NextFunction) => {
  if (err instanceof ApiError) {
    return sendError(res, err.status, err.message);
  }
  const message = err instanceof Error ? err.message : String(err);
  sendError(res, 500, message);
});

async function start() {
  await fs.mkdir(path.join(ROOT, "chapters"), { recursive: true });
  await seedInitialWorkspaceIfEmpty(ROOT);
  cachedSettings = await readSettings(ROOT);
  app.listen(PORT, HOST, () => {
    console.log(`紙鳶 Studio (Node.js) listening on http://${HOST}:${PORT}`);
  });
}

start().catch((err) => {
  console.error("Failed to start server:", err);
  process.exit(1);
});
