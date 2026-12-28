import express from "express";
import type { NextFunction, Request, Response } from "express";
import busboy from "busboy";
import { spawn, spawnSync } from "node:child_process";
import type { ChildProcess } from "node:child_process";
import { createWriteStream, promises as fs } from "node:fs";
import os from "node:os";
import path from "node:path";
import {
  ApiError,
  activeBookContext,
  bookDir,
  buildReviewPrompt,
  charSliceTail,
  charsCount,
  clamp,
  cleanOutput,
  cleanWinPath,
  countNonWs,
  dateKeyFromSecs,
  findMember,
  focusBibleForContext,
  isCustomSkillId,
  languageSpec,
  memberOrDefault,
  normalizeStatus,
  nowMillis,
  nowSeconds,
  outlineBlock,
  parseLoreResponse,
  parsePlotOptions,
  parseReviewRecord,
  parseSkillMeta,
  persistBooks,
  persistChapterMeta,
  persistLore,
  persistOutline,
  persistReviews,
  persistSettings,
  persistTeam,
  persistTracker,
  personaLeakPhrases,
  promptBudget,
  readBible,
  readBooks,
  readChapterMeta,
  readChapters,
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
  scrubPersonaLeaks,
  seedInitialWorkspaceIfEmpty,
  skillInstruction,
  slug,
  splitParagraphs,
  stripHeading,
  stripOutputWrapper,
  stripRepeatedContext,
  taskForSkill,
  taskLabel,
  truncateChars,
} from "./studio.ts";
import type {
  BookEntry,
  ChapterOutline,
  LoreEntry,
  LoreSuggestion,
  ReviewPanelEntry,
  ReviewRecord,
  Settings,
  TeamMember,
  Ticket,
} from "./studio.ts";
import { buildAuditReport } from "./audit.ts";
import {
  EngineHttpError,
  LORE_EXTRACT_SCHEMA,
  PLOT_OPTIONS_SCHEMA,
  REVIEW_RECORD_SCHEMA,
  getRoleRoutingTable,
  isGeminiConfigured,
  normalizeGeminiModel,
  resolveRoleRoute,
  runGeminiInteraction,
} from "./gemini-engine.ts";

const PORT = Number(process.env.PORT) || 3000;
const HOST = "0.0.0.0";
const ROOT = path.resolve(process.env.STUDIO_DATA_DIR || "studio-data");
const WEB_INDEX = path.resolve("web/index.html");
const DEFAULT_LLAMA_SERVER_URL = "http://127.0.0.1:8080";

let cachedSettings: Settings = {};
let lastBenchmarkStats: Record<string, unknown> | null = null;
let inferenceQueue: Promise<unknown> = Promise.resolve();
let managedLlamaProcess: ChildProcess | null = null;
let managedLlamaLastError = "";
let managedLlamaStartedAt = 0;

function asyncRoute(fn: (req: Request, res: Response, next: NextFunction) => Promise<unknown>) {
  return (req: Request, res: Response, next: NextFunction) => {
    Promise.resolve(fn(req, res, next)).catch(next);
  };
}

function sendError(res: Response, status: number, message: string) {
  res.setHeader("Cache-Control", "no-store");
  res.status(status).json({ error: message });
}

function chapterFilePath(dir: string, id: string): string {
  if (!id || !/^[a-zA-Z0-9-]+$/.test(id)) {
    throw ApiError.badRequest("無效的章節識別碼。");
  }
  return path.join(dir, "chapters", `${id}.md`);
}

async function saveSettings(next: Settings): Promise<void> {
  await persistSettings(ROOT, next);
  cachedSettings = next;
}

function normalizeLlamaServerUrl(raw?: string | null): string {
  const input = (raw || "").trim() || DEFAULT_LLAMA_SERVER_URL;
  let parsed: URL;
  try {
    parsed = new URL(input);
  } catch {
    throw ApiError.badRequest("llama-server 網址格式無效，請使用例如 http://127.0.0.1:8080。");
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    throw ApiError.badRequest("llama-server 網址僅支援 http:// 或 https:// 協定。");
  }
  return `${parsed.origin}${parsed.pathname}`.replace(/\/+$/, "");
}

function safeLlamaServerUrl(raw?: string | null): string {
  try {
    return normalizeLlamaServerUrl(raw);
  } catch {
    return DEFAULT_LLAMA_SERVER_URL;
  }
}

interface LlamaServerProbe {
  url: string;
  online: boolean;
  status: string;
  latency_ms: number;
  model: string;
  error?: string;
}

async function probeLlamaServer(rawUrl?: string | null, timeoutMs = 1500): Promise<LlamaServerProbe> {
  const url = safeLlamaServerUrl(rawUrl);
  const started = Date.now();
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), timeoutMs);
  try {
    const healthRes = await fetch(`${url}/health`, {
      method: "GET",
      signal: ctrl.signal,
    });
    const latency_ms = Date.now() - started;
    if (!healthRes.ok) {
      let bodyStatus = `HTTP ${healthRes.status}`;
      try {
        const j = (await healthRes.json()) as { status?: string; error?: { message?: string } };
        if (j?.status) bodyStatus = j.status;
        else if (j?.error?.message) bodyStatus = j.error.message;
      } catch {
        // ignore JSON parse failure
      }
      return {
        url,
        online: false,
        status: healthRes.status === 503 ? "loading" : bodyStatus,
        latency_ms,
        model: "",
      };
    }
    let model = "";
    try {
      const mCtrl = new AbortController();
      const mTimer = setTimeout(() => mCtrl.abort(), 800);
      try {
        const mRes = await fetch(`${url}/v1/models`, { method: "GET", signal: mCtrl.signal });
        if (mRes.ok) {
          const mJson = (await mRes.json()) as { data?: Array<{ id?: string }> };
          model = mJson?.data?.[0]?.id || "";
        }
      } finally {
        clearTimeout(mTimer);
      }
    } catch {
      // optional endpoint
    }
    return { url, online: true, status: "ok", latency_ms, model };
  } catch (err) {
    const latency_ms = Date.now() - started;
    const message =
      err instanceof Error && err.name === "AbortError"
        ? "連線逾時"
        : err instanceof Error
          ? err.message
          : String(err);
    return { url, online: false, status: "offline", latency_ms, model: "", error: message };
  } finally {
    clearTimeout(timer);
  }
}

function resolveLocalBinaryArgs(settings: Settings, serverUrl: string): { bin: string; args: string[]; host: string; port: string } {
  const modelPath = (settings.model_path || "").trim();
  if (!modelPath) {
    throw ApiError.badRequest("啟動 llama-server 需要先在「模型與硬體」設定本機 GGUF 模型路徑。");
  }
  const parsed = new URL(serverUrl);
  const host = parsed.hostname || "127.0.0.1";
  const port = parsed.port || (parsed.protocol === "https:" ? "443" : "8080");
  const bin = settings.llama_server_path?.trim() || "llama-server";
  const args = [
    "-m",
    modelPath,
    "--host",
    host,
    "--port",
    port,
    "-c",
    String(settings.ctx_size ?? 8192),
    "-ngl",
    String(settings.gpu_layers ?? 999),
  ];
  if (settings.threads && settings.threads > 0) {
    args.push("-t", String(settings.threads));
  }
  if (settings.threads_batch && settings.threads_batch > 0) {
    args.push("-tb", String(settings.threads_batch));
  }
  if (settings.batch_size && settings.batch_size > 0) {
    args.push("-b", String(settings.batch_size));
  }
  if (settings.ubatch_size && settings.ubatch_size > 0) {
    args.push("-ub", String(settings.ubatch_size));
  }
  if (settings.flash_attn && settings.flash_attn !== "auto") {
    args.push("-fa", settings.flash_attn);
  }
  if (settings.cache_type_k && settings.cache_type_k !== "auto") {
    args.push("-ctk", settings.cache_type_k);
  }
  if (settings.cache_type_v && settings.cache_type_v !== "auto") {
    args.push("-ctv", settings.cache_type_v);
  }
  return { bin, args, host, port };
}

async function stopManagedLlamaServer(): Promise<{ stopped: boolean; pid: number | null }> {
  if (!managedLlamaProcess) return { stopped: false, pid: null };
  const proc = managedLlamaProcess;
  const pid = proc.pid ?? null;
  managedLlamaProcess = null;
  managedLlamaStartedAt = 0;
  try {
    proc.kill("SIGTERM");
    await new Promise<void>((resolve) => {
      const t = setTimeout(() => {
        try {
          proc.kill("SIGKILL");
        } catch {
          // ignore
        }
        resolve();
      }, 2000);
      proc.once("exit", () => {
        clearTimeout(t);
        resolve();
      });
    });
  } catch {
    // ignore kill errors
  }
  return { stopped: true, pid };
}

async function startManagedLlamaServer(settings: Settings): Promise<LlamaServerProbe & { managed_pid: number | null }> {
  const url = normalizeLlamaServerUrl(settings.llama_server_url);
  const existing = await probeLlamaServer(url, 1000);
  if (existing.online) {
    return { ...existing, managed_pid: managedLlamaProcess?.pid ?? null };
  }
  if (managedLlamaProcess) {
    await stopManagedLlamaServer();
  }
  const { bin, args } = resolveLocalBinaryArgs(settings, url);
  managedLlamaLastError = "";

  const spawnErr = await new Promise<Error | null>((resolve) => {
    const child = spawn(bin, args, { stdio: ["ignore", "ignore", "pipe"] });
    let stderrTail = "";
    let settled = false;
    child.stderr?.on("data", (d: Buffer) => {
      stderrTail = `${stderrTail}${d.toString("utf8")}`.slice(-1000);
    });
    child.once("error", (err: NodeJS.ErrnoException) => {
      managedLlamaProcess = null;
      managedLlamaStartedAt = 0;
      managedLlamaLastError =
        err.code === "ENOENT"
          ? `找不到 llama-server（目前設定：${bin}）。目前環境未安裝本機 llama.cpp，或請填入正確執行檔路徑。`
          : `啟動 llama-server 失敗：${err.message}`;
      if (!settled) {
        settled = true;
        resolve(ApiError.badRequest(managedLlamaLastError));
      }
    });
    child.once("exit", (code) => {
      if (managedLlamaProcess === child) {
        managedLlamaProcess = null;
        managedLlamaStartedAt = 0;
      }
      if (code && code !== 0) {
        managedLlamaLastError = `llama-server 已退出（代碼 ${code}）：${stderrTail.trim().slice(0, 220)}`;
      }
    });
    managedLlamaProcess = child;
    managedLlamaStartedAt = nowSeconds();
    setTimeout(() => {
      if (!settled) {
        settled = true;
        resolve(null);
      }
    }, 350);
  });

  if (spawnErr) throw spawnErr;

  // Poll /health for up to 15 seconds while the model loads into memory
  for (let i = 0; i < 30; i++) {
    if (!managedLlamaProcess) {
      throw ApiError.badRequest(managedLlamaLastError || "llama-server 在啟動途中意外結束。");
    }
    const probe = await probeLlamaServer(url, 800);
    if (probe.online) {
      return { ...probe, managed_pid: managedLlamaProcess?.pid ?? null };
    }
    await new Promise((r) => setTimeout(r, 500));
  }
  const finalProbe = await probeLlamaServer(url, 1000);
  return { ...finalProbe, managed_pid: managedLlamaProcess?.pid ?? null };
}

interface LlamaServerRunResult {
  text: string;
  model: string;
  latency_ms: number;
  eval_tokens: number;
  prompt_tokens: number;
  eval_tokens_per_sec: number;
  prompt_tokens_per_sec: number;
}

async function runLlamaServer(
  settings: Settings,
  opts: {
    systemInstruction?: string;
    prompt: string;
    nPredict: number;
    temperature: number;
  }
): Promise<LlamaServerRunResult> {
  const url = normalizeLlamaServerUrl(settings.llama_server_url);
  let probe = await probeLlamaServer(url, 1500);
  if (!probe.online && settings.llama_server_autostart && settings.model_path) {
    probe = await startManagedLlamaServer(settings);
  }
  if (!probe.online) {
    throw ApiError.badRequest(
      `無法連線至本機 llama-server（${url}，狀態：${probe.status}）。請先啟動 llama-server 常駐服務，或在「模型與硬體」切換至 Gemini 雲端引擎／llama-cli。`
    );
  }

  const started = Date.now();
  const ctrl = new AbortController();
  const timer = setTimeout(() => ctrl.abort(), 300_000);
  try {
    const messages: Array<{ role: "system" | "user"; content: string }> = [];
    if (opts.systemInstruction && opts.systemInstruction.trim()) {
      messages.push({ role: "system", content: opts.systemInstruction.trim() });
    }
    messages.push({ role: "user", content: opts.prompt });

    const chatRes = await fetch(`${url}/v1/chat/completions`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      signal: ctrl.signal,
      body: JSON.stringify({
        messages,
        temperature: opts.temperature,
        top_p: settings.top_p ?? 0.92,
        repeat_penalty: settings.repeat_penalty ?? 1.1,
        max_tokens: opts.nPredict,
        cache_prompt: true,
        stream: false,
      }),
    });

    if (chatRes.ok) {
      const payload = (await chatRes.json()) as {
        model?: string;
        choices?: Array<{ message?: { content?: string }; text?: string }>;
        usage?: { prompt_tokens?: number; completion_tokens?: number };
        timings?: {
          predicted_per_second?: number;
          prompt_per_second?: number;
          predicted_n?: number;
          prompt_n?: number;
        };
      };
      const rawText = payload?.choices?.[0]?.message?.content ?? payload?.choices?.[0]?.text ?? "";
      const text = cleanOutput(rawText);
      const latency_ms = Date.now() - started;
      const sec = Math.max(0.05, latency_ms / 1000);
      const evalTokens = payload?.timings?.predicted_n ?? payload?.usage?.completion_tokens ?? Math.max(1, Math.round(charsCount(text) * 1.4));
      const promptTokens = payload?.timings?.prompt_n ?? payload?.usage?.prompt_tokens ?? 0;
      const evalTps = payload?.timings?.predicted_per_second ?? evalTokens / sec;
      const promptTps = payload?.timings?.prompt_per_second ?? (promptTokens ? promptTokens / sec : 0);
      return {
        text,
        model: payload?.model || probe.model || "llama-server",
        latency_ms,
        eval_tokens: evalTokens,
        prompt_tokens: promptTokens,
        eval_tokens_per_sec: Number(evalTps.toFixed(1)),
        prompt_tokens_per_sec: Number(promptTps.toFixed(1)),
      };
    }

    // Fallback to native llama-server /completion endpoint if /v1/chat/completions is unavailable
    if (chatRes.status === 404 || chatRes.status === 405) {
      const mergedPrompt = opts.systemInstruction?.trim()
        ? `${opts.systemInstruction.trim()}\n\n${opts.prompt}`
        : opts.prompt;
      const compRes = await fetch(`${url}/completion`, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        signal: ctrl.signal,
        body: JSON.stringify({
          prompt: mergedPrompt,
          n_predict: opts.nPredict,
          temperature: opts.temperature,
          top_p: settings.top_p ?? 0.92,
          repeat_penalty: settings.repeat_penalty ?? 1.1,
          cache_prompt: true,
          stream: false,
        }),
      });
      if (!compRes.ok) {
        const errText = await compRes.text().catch(() => "");
        throw ApiError.badRequest(`llama-server /completion 錯誤（HTTP ${compRes.status}）：${errText.slice(0, 220)}`);
      }
      const payload = (await compRes.json()) as {
        content?: string;
        timings?: {
          predicted_per_second?: number;
          prompt_per_second?: number;
          predicted_n?: number;
          prompt_n?: number;
        };
      };
      const text = cleanOutput(payload?.content || "");
      const latency_ms = Date.now() - started;
      const sec = Math.max(0.05, latency_ms / 1000);
      const evalTokens = payload?.timings?.predicted_n ?? Math.max(1, Math.round(charsCount(text) * 1.4));
      const promptTokens = payload?.timings?.prompt_n ?? 0;
      const evalTps = payload?.timings?.predicted_per_second ?? evalTokens / sec;
      const promptTps = payload?.timings?.prompt_per_second ?? (promptTokens ? promptTokens / sec : 0);
      return {
        text,
        model: probe.model || "llama-server",
        latency_ms,
        eval_tokens: evalTokens,
        prompt_tokens: promptTokens,
        eval_tokens_per_sec: Number(evalTps.toFixed(1)),
        prompt_tokens_per_sec: Number(promptTps.toFixed(1)),
      };
    }

    const errText = await chatRes.text().catch(() => "");
    throw ApiError.badRequest(`llama-server 推論失敗（HTTP ${chatRes.status}）：${errText.slice(0, 220)}`);
  } catch (err) {
    if (err instanceof ApiError) throw err;
    if (err instanceof Error && err.name === "AbortError") {
      throw ApiError.badRequest("llama-server 推論逾時（超過 300 秒）。");
    }
    throw ApiError.badRequest(`連線 llama-server 失敗：${err instanceof Error ? err.message : String(err)}`);
  } finally {
    clearTimeout(timer);
  }
}

async function runLlama(
  settings: Settings,
  prompt: string,
  nPredict: number,
  temperature: number,
  ctxSize: number
): Promise<string> {
  const modelPath = (settings.model_path || "").trim();
  if (!modelPath) {
    throw ApiError.badRequest(
      "尚未設定本機 GGUF 模型。請在「模型與硬體」填入模型路徑，或切換至 llama-server / 雲端 Gemini 引擎。"
    );
  }
  const llamaCli = settings.llama_cli_path?.trim() || "llama-cli";
  const tmpFile = path.join(os.tmpdir(), `studio-prompt-${nowMillis()}.txt`);
  await fs.writeFile(tmpFile, prompt, "utf8");
  const args = [
    "-m",
    modelPath,
    "-f",
    tmpFile,
    "-n",
    String(nPredict),
    "-c",
    String(ctxSize),
    "--temp",
    String(temperature),
    "-ngl",
    String(settings.gpu_layers ?? 999),
    "--repeat-penalty",
    String(settings.repeat_penalty ?? 1.1),
    "--top-p",
    String(settings.top_p ?? 0.92),
    "--no-display-prompt",
  ];
  return new Promise<string>((resolve, reject) => {
    const child = spawn(llamaCli, args, { stdio: ["ignore", "pipe", "pipe"] });
    let stdout = "";
    let stderr = "";
    const timer = setTimeout(() => {
      child.kill("SIGKILL");
      reject(ApiError.badRequest("llama-cli 推論逾時（超過 300 秒）。"));
    }, 300_000);
    child.stdout.on("data", (d: Buffer) => {
      stdout += d.toString("utf8");
    });
    child.stderr.on("data", (d: Buffer) => {
      stderr += d.toString("utf8");
    });
    child.on("error", (err: NodeJS.ErrnoException) => {
      clearTimeout(timer);
      void fs.unlink(tmpFile).catch(() => undefined);
      if (err.code === "ENOENT") {
        reject(
          ApiError.badRequest(
            `找不到 llama-cli（目前設定：${llamaCli}）。目前環境未安裝本機 llama.cpp / GPU；建議使用 Gemini 雲端引擎，或連接本機 llama-server。`
          )
        );
      } else {
        reject(ApiError.badRequest(`執行 llama-cli 失敗：${err.message}`));
      }
    });
    child.on("close", (code) => {
      clearTimeout(timer);
      void fs.unlink(tmpFile).catch(() => undefined);
      if (code !== 0) {
        reject(ApiError.badRequest(`llama-cli 異常結束（${code}）：${stderr.slice(0, 260)}`));
        return;
      }
      resolve(cleanOutput(stdout));
    });
  });
}

function enqueueInference<T>(fn: () => Promise<T>): Promise<T> {
  const next = inferenceQueue.then(fn, fn);
  inferenceQueue = next.catch(() => undefined);
  return next;
}

function recordStats(stats: {
  label: string;
  mode: string;
  engine: string;
  model: string;
  duration_ms: number;
  eval_tokens: number;
  prompt_tokens: number;
  eval_tokens_per_sec: number;
  prompt_tokens_per_sec: number;
}) {
  lastBenchmarkStats = {
    ...stats,
    at: nowSeconds(),
  };
}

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
    const route = resolveRoleRoute(opts.roleId, cachedSettings.gemini_model);
    const res = await runGeminiInteraction({
      model: route.model,
      thinkingLevel: route.thinkingLevel,
      systemInstruction: opts.systemInstruction,
      input: opts.prompt,
      responseSchema: opts.responseSchema,
    });
    const outTokens = Math.max(1, Math.round(charsCount(res.text) * 1.4));
    const promptTokens = Math.max(1, Math.round((charsCount(opts.prompt) + charsCount(opts.systemInstruction || "")) * 1.2));
    const sec = Math.max(0.05, res.latency_ms / 1000);
    recordStats({
      label: opts.roleId,
      mode: `Gemini 雲端（${res.model}）`,
      engine: "gemini",
      model: res.model,
      duration_ms: res.latency_ms,
      eval_tokens: outTokens,
      prompt_tokens: promptTokens,
      eval_tokens_per_sec: Number((outTokens / sec).toFixed(1)),
      prompt_tokens_per_sec: Number((promptTokens / sec).toFixed(1)),
    });
    return {
      text: res.text,
      engine: "gemini",
      model: res.model,
      thinking_level: res.thinking_level,
      latency_ms: res.latency_ms,
    };
  }

  const localBackend = cachedSettings.local_backend === "cli" ? "cli" : "server";
  return enqueueInference(async () => {
    if (localBackend === "server") {
      const res = await runLlamaServer(cachedSettings, {
        systemInstruction: opts.systemInstruction,
        prompt: opts.prompt,
        nPredict: opts.nPredict,
        temperature: opts.temperature,
      });
      recordStats({
        label: opts.roleId,
        mode: "llama-server 常駐（KV Cache）",
        engine: "llama-server",
        model: res.model,
        duration_ms: res.latency_ms,
        eval_tokens: res.eval_tokens,
        prompt_tokens: res.prompt_tokens,
        eval_tokens_per_sec: res.eval_tokens_per_sec,
        prompt_tokens_per_sec: res.prompt_tokens_per_sec,
      });
      return {
        text: res.text,
        engine: "llama-server",
        model: res.model,
        latency_ms: res.latency_ms,
      };
    }
    const started = Date.now();
    const text = await runLlama(cachedSettings, opts.prompt, opts.nPredict, opts.temperature, opts.ctxSize);
    const duration_ms = Date.now() - started;
    const sec = Math.max(0.05, duration_ms / 1000);
    const outTokens = Math.max(1, Math.round(charsCount(text) * 1.4));
    const modelName = cachedSettings.model_path ? path.basename(cachedSettings.model_path) : "llama-cli";
    recordStats({
      label: opts.roleId,
      mode: "llama-cli 單次啟動",
      engine: "llama-cli",
      model: modelName,
      duration_ms,
      eval_tokens: outTokens,
      prompt_tokens: 0,
      eval_tokens_per_sec: Number((outTokens / sec).toFixed(1)),
      prompt_tokens_per_sec: 0,
    });
    return {
      text,
      engine: "llama-cli",
      model: modelName,
      latency_ms: duration_ms,
    };
  });
}

async function loadChapterFile(dir: string, id: string): Promise<[string, string]> {
  const file = chapterFilePath(dir, id);
  let content: string;
  try {
    content = await fs.readFile(file, "utf8");
  } catch {
    throw ApiError.notFound("找不到這個章節。");
  }
  const title = (content.split(/\r?\n/)[0] || "未命名章節").replace(/^#+/, "").trim() || "未命名章節";
  return [title, stripHeading(content)];
}

async function buildPrevChaptersContext(
  dir: string,
  chapterId: string,
  maxChars: number
): Promise<{ text: string; titles: string[] }> {
  const chapters = await readChapters(dir);
  const idx = chapters.findIndex((c) => c.id === chapterId);
  if (idx <= 0) return { text: "", titles: [] };
  const n = clamp(cachedSettings.context_previous_chapters ?? 3, 1, 20);
  const prev = chapters.slice(Math.max(0, idx - n), idx);
  if (prev.length === 0) return { text: "", titles: [] };
  const per = Math.max(200, Math.floor(maxChars / prev.length));
  const parts: string[] = [];
  const titles: string[] = [];
  for (const ch of prev) {
    const tail = charSliceTail(stripHeading(ch.content), per);
    if (tail.trim()) {
      parts.push(`【${ch.title}】尾段：\n${tail}`);
      titles.push(ch.title);
    }
  }
  return { text: parts.join("\n\n"), titles };
}

async function buildEngineReport() {
  const cpus = os.cpus();
  const ramTotalMb = Math.round(os.totalmem() / 1024 / 1024);
  const ramFreeMb = Math.round(os.freemem() / 1024 / 1024);
  const modelPath = (cachedSettings.model_path || "").trim();
  let modelExists = false;
  let modelSizeMb = 0;
  if (modelPath) {
    try {
      const stat = await fs.stat(modelPath);
      modelExists = stat.isFile();
      modelSizeMb = Math.round(stat.size / 1024 / 1024);
    } catch {
      modelExists = false;
    }
  }
  const llamaCli = cachedSettings.llama_cli_path?.trim() || "llama-cli";
  const llamaCheck = spawnSync(llamaCli, ["--version"], { encoding: "utf8", timeout: 2000 });
  const llamaServerBin = cachedSettings.llama_server_path?.trim() || "llama-server";
  const llamaServerBinCheck = spawnSync(llamaServerBin, ["--version"], { encoding: "utf8", timeout: 2000 });
  const serverProbe = await probeLlamaServer(cachedSettings.llama_server_url, 1200);
  const geminiReady = isGeminiConfigured();
  const activeEngine = cachedSettings.ai_engine === "local" ? "local" : "gemini";
  const localBackend = cachedSettings.local_backend === "cli" ? "cli" : "server";

  const mode =
    activeEngine === "gemini"
      ? geminiReady
        ? "Gemini 雲端雙層路由（就緒）"
        : "Gemini 待設定金鑰"
      : localBackend === "server"
        ? serverProbe.online
          ? "llama-server 常駐（就緒）"
          : "llama-server 未連線"
        : modelExists
          ? "本機 llama-cli（CPU / 混合）"
          : "未載入本機模型";

  const recThreads = Math.max(1, Math.min(cpus.length || 4, 8));
  const tips: string[] = [];
  if (activeEngine === "gemini") {
    if (geminiReady) {
      tips.push("目前啟用伺服器端 Gemini 部門級路由，可同時兼顧速度與審稿品質。");
      if (serverProbe.online) tips.push(`偵測到本機 llama-server 也在線（${serverProbe.url}），隨時可一鍵切換為離線寫作。`);
    } else {
      tips.push("尚未偵測到 GEMINI_API_KEY；請在 AI Studio 的 Settings > Secrets 新增金鑰。");
      tips.push("也可切換至本機「llama-server 常駐模式」，連接你電腦上的 llama.cpp 服務。");
    }
  } else if (localBackend === "server") {
    if (serverProbe.online) {
      tips.push(`已連線 llama-server（${serverProbe.url}），請求啟用 cache_prompt 以重用 KV Cache 加速續寫。`);
    } else {
      tips.push(`無法連線 ${serverProbe.url}；請於本機執行 llama-server -m <模型.gguf> --port 8080，或點擊「啟動 llama-server」。`);
      if (geminiReady) tips.push("若目前不想開本機服務，可直接切換回「Gemini 雲端 API」。");
    }
  } else {
    tips.push("llama-cli 每次請求都會重新載入模型；若改用 llama-server 常駐模式可大幅縮短首字延遲。");
  }

  return {
    active_engine: activeEngine,
    local_backend: localBackend,
    hardware: {
      cpu_name: cpus[0]?.model || "Cloud CPU",
      cpu_threads: cpus.length || 1,
      cpu_physical_cores: Math.max(1, Math.floor((cpus.length || 2) / 2)),
      ram_total_mb: ramTotalMb,
      ram_available_mb: ramFreeMb,
      gpu_name: activeEngine === "gemini" ? "Gemini Cloud TPU/GPU" : serverProbe.online ? "llama-server 常駐後端" : "未偵測到獨立 GPU",
      vram_total_mb: 0,
      vram_free_mb: 0,
    },
    model: {
      path: modelPath,
      name: modelPath ? path.basename(modelPath) : "",
      exists: modelExists,
      size_mb: modelSizeMb,
    },
    llama: {
      path: llamaCli,
      found: llamaCheck.status === 0,
      available: llamaCheck.status === 0,
      version: llamaCheck.status === 0 ? (llamaCheck.stdout || llamaCheck.stderr || "").trim().slice(0, 120) : "",
    },
    llama_server: {
      url: serverProbe.url,
      online: serverProbe.online,
      status: serverProbe.status,
      latency_ms: serverProbe.latency_ms,
      model: serverProbe.model,
      error: serverProbe.error || "",
      path: llamaServerBin,
      bin_found: llamaServerBinCheck.status === 0,
      autostart: Boolean(cachedSettings.llama_server_autostart),
      managed_pid: managedLlamaProcess?.pid ?? null,
      managed_started_at: managedLlamaStartedAt || null,
      last_error: managedLlamaLastError,
    },
    gemini: {
      configured: geminiReady,
      model: normalizeGeminiModel(cachedSettings.gemini_model),
      routing: getRoleRoutingTable(cachedSettings.gemini_model),
    },
    estimate: {
      mode,
      fits_full_gpu: false,
      recommended: {
        ctx_size: 8192,
        gpu_layers: 999,
        threads: recThreads,
        threads_batch: recThreads,
        batch_size: 512,
        ubatch_size: 512,
        flash_attn: "auto",
        cache_type_k: "q8_0",
        cache_type_v: "q8_0",
      },
    },
    stats: lastBenchmarkStats,
    tips,
  };
}

const app = express();
app.use(express.json({ limit: "8mb" }));

// Static assets & index
app.use("/assets", express.static(path.resolve("public/assets")));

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
    version: "0.3.0",
    engine: cachedSettings.ai_engine === "local" ? "local" : "gemini",
    local_backend: cachedSettings.local_backend === "cli" ? "cli" : "server",
    gemini_configured: isGeminiConfigured(),
    llama_server_url: safeLlamaServerUrl(cachedSettings.llama_server_url),
  });
});

// Multi-book endpoints
app.get(
  "/api/books",
  asyncRoute(async (_req, res) => {
    const data = await readBooks(ROOT);
    res.json({ active: data.active, books: data.books });
  })
);

app.post(
  "/api/books",
  asyncRoute(async (req, res) => {
    const title = String(req.body?.title || "").trim();
    if (!title) throw ApiError.badRequest("請輸入作品名稱。");
    const data = await readBooks(ROOT);
    const id = `book-${nowMillis()}`;
    const entry: BookEntry = { id, title: truncateChars(title, 80), created: nowSeconds(), legacy: false };
    data.books.push(entry);
    data.active = id;
    await persistBooks(ROOT, data);
    await seedInitialWorkspaceIfEmpty(bookDir(ROOT, id));
    res.json({ ok: true, active: data.active, book: entry, books: data.books });
  })
);

app.post(
  "/api/books/select",
  asyncRoute(async (req, res) => {
    const id = String(req.body?.id || "").trim();
    const data = await readBooks(ROOT);
    const found = data.books.find((b) => b.id === id);
    if (!found) throw ApiError.notFound("找不到這部作品。");
    data.active = found.id;
    await persistBooks(ROOT, data);
    await seedInitialWorkspaceIfEmpty(bookDir(ROOT, found.id));
    res.json({ ok: true, active: data.active, book: found, books: data.books });
  })
);

app.put(
  "/api/books/:id",
  asyncRoute(async (req, res) => {
    const id = String(req.params.id || "").trim();
    const title = String(req.body?.title || "").trim();
    if (!title) throw ApiError.badRequest("作品名稱不可空白。");
    const data = await readBooks(ROOT);
    const found = data.books.find((b) => b.id === id);
    if (!found) throw ApiError.notFound("找不到這部作品。");
    found.title = truncateChars(title, 80);
    await persistBooks(ROOT, data);
    res.json({ ok: true, book: found, books: data.books });
  })
);

app.delete(
  "/api/books/:id",
  asyncRoute(async (req, res) => {
    const id = String(req.params.id || "").trim();
    if (id === "default") throw ApiError.badRequest("「既有作品」保留原本資料，不可刪除。");
    const data = await readBooks(ROOT);
    const idx = data.books.findIndex((b) => b.id === id);
    if (idx < 0) throw ApiError.notFound("找不到這部作品。");
    data.books.splice(idx, 1);
    if (data.active === id) data.active = "default";
    await persistBooks(ROOT, data);
    await fs.rm(bookDir(ROOT, id), { recursive: true, force: true }).catch(() => undefined);
    res.json({ ok: true, active: data.active, books: data.books });
  })
);

// Workspace & audit
app.get(
  "/api/workspace",
  asyncRoute(async (_req, res) => {
    const { data: booksData, book, dir } = await activeBookContext(ROOT);
    await seedInitialWorkspaceIfEmpty(dir);
    const activeEngine = cachedSettings.ai_engine === "local" ? "local" : "gemini";
    const localBackend = cachedSettings.local_backend === "cli" ? "cli" : "server";
    const [chapters, team, bible, outline, reviews, lore, tracker, llamaProbe] = await Promise.all([
      readChapters(dir),
      readTeam(ROOT),
      readBible(dir),
      readOutline(dir),
      readReviews(dir),
      readLore(dir),
      readTracker(dir),
      activeEngine === "local" && localBackend === "server"
        ? probeLlamaServer(cachedSettings.llama_server_url, 800)
        : Promise.resolve(null),
    ]);
    const geminiReady = isGeminiConfigured();
    const audit = buildAuditReport({
      settings: cachedSettings,
      bible,
      chapters,
      team,
      outline,
      reviews,
      lore,
      tracker,
      llamaServerOnline: Boolean(llamaProbe?.online),
    });
    res.json({
      active_book: book.id,
      book_title: book.title,
      books: booksData.books,
      chapters,
      members: team,
      team,
      settings: cachedSettings,
      ai_status: {
        engine: activeEngine,
        local_backend: localBackend,
        gemini_configured: geminiReady,
        gemini_model: normalizeGeminiModel(cachedSettings.gemini_model),
        llama_server_url: safeLlamaServerUrl(cachedSettings.llama_server_url),
        llama_server_online: Boolean(llamaProbe?.online),
      },
      bible,
      outline,
      tracker,
      lore_pending: lore.suggestions.filter((s) => s.status === "pending"),
      reviews_latest: reviews.latest,
      review_summary: reviewSummary(reviews),
      audit,
    });
  })
);

app.get(
  "/api/audit",
  asyncRoute(async (_req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const activeEngine = cachedSettings.ai_engine === "local" ? "local" : "gemini";
    const localBackend = cachedSettings.local_backend === "cli" ? "cli" : "server";
    const [chapters, team, bible, outline, reviews, lore, tracker, llamaProbe] = await Promise.all([
      readChapters(dir),
      readTeam(ROOT),
      readBible(dir),
      readOutline(dir),
      readReviews(dir),
      readLore(dir),
      readTracker(dir),
      activeEngine === "local" && localBackend === "server"
        ? probeLlamaServer(cachedSettings.llama_server_url, 800)
        : Promise.resolve(null),
    ]);
    res.json(
      buildAuditReport({
        settings: cachedSettings,
        bible,
        chapters,
        team,
        outline,
        reviews,
        lore,
        tracker,
        llamaServerOnline: Boolean(llamaProbe?.online),
      })
    );
  })
);

// Chapters
app.post(
  "/api/chapter",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const title = String(req.body?.title || "未命名章節").trim() || "未命名章節";
    const bodyContent = typeof req.body?.content === "string" ? req.body.content : "";
    const id = `ch-${nowMillis()}`;
    const fullContent = bodyContent.trimStart().startsWith("#")
      ? bodyContent
      : `# ${title}\n\n${bodyContent}`;
    await fs.mkdir(path.join(dir, "chapters"), { recursive: true });
    await fs.writeFile(chapterFilePath(dir, id), fullContent, "utf8");
    const meta = await readChapterMeta(dir);
    const maxOrder = Object.values(meta).reduce((acc, m) => Math.max(acc, m.order ?? 0), 0);
    meta[id] = { status: "draft", order: maxOrder + 1 };
    await persistChapterMeta(dir, meta);
    const words = countNonWs(fullContent);
    if (words > 0) await recordDailyDelta(dir, words);
    res.json({ id, title, content: fullContent, words, updated: nowSeconds(), status: "draft", order: maxOrder + 1 });
  })
);

interface ChapterSnapshot {
  id: string;
  label: string;
  title: string;
  content: string;
  words: number;
  created: number;
  auto?: boolean;
}

function snapshotFilePath(dir: string, chapterId: string): string {
  if (!chapterId || !/^[a-zA-Z0-9-]+$/.test(chapterId)) {
    throw ApiError.badRequest("無效的章節識別碼。");
  }
  return path.join(dir, "snapshots", `${chapterId}.json`);
}

async function readSnapshots(dir: string, chapterId: string): Promise<ChapterSnapshot[]> {
  try {
    const raw = await fs.readFile(snapshotFilePath(dir, chapterId), "utf8");
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? parsed : [];
  } catch {
    return [];
  }
}

async function writeSnapshots(dir: string, chapterId: string, list: ChapterSnapshot[]): Promise<void> {
  const file = snapshotFilePath(dir, chapterId);
  await fs.mkdir(path.dirname(file), { recursive: true });
  await fs.writeFile(file, JSON.stringify(list.slice(0, 25), null, 2), "utf8");
}

async function pushSnapshot(
  dir: string,
  chapterId: string,
  entry: { label: string; title: string; content: string; auto?: boolean },
  skipIfIdentical = false
): Promise<ChapterSnapshot | null> {
  const list = await readSnapshots(dir, chapterId);
  if (skipIfIdentical && list[0] && list[0].content === entry.content) {
    return null;
  }
  const snap: ChapterSnapshot = {
    id: `snap-${nowMillis()}-${Math.floor(Math.random() * 900 + 100)}`,
    label: truncateChars(entry.label.trim() || "手動快照", 40),
    title: entry.title || "未命名章節",
    content: entry.content,
    words: countNonWs(stripHeading(entry.content)),
    created: nowSeconds(),
    auto: Boolean(entry.auto),
  };
  await writeSnapshots(dir, chapterId, [snap, ...list]);
  return snap;
}

function summarizeSnapshot(s: ChapterSnapshot) {
  const body = stripHeading(s.content).replace(/\s+/g, " ").trim();
  return {
    id: s.id,
    label: s.label,
    title: s.title,
    words: s.words,
    created: s.created,
    auto: Boolean(s.auto),
    preview: truncateChars(body, 110),
  };
}

app.put(
  "/api/chapter/:id",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const id = String(req.params.id || "");
    const file = chapterFilePath(dir, id);
    let oldContent = "";
    let oldWords = 0;
    try {
      oldContent = await fs.readFile(file, "utf8");
      oldWords = countNonWs(oldContent);
    } catch {
      throw ApiError.notFound("找不到這個章節。");
    }
    const title = String(req.body?.title || "未命名章節").trim() || "未命名章節";
    const raw = typeof req.body?.content === "string" ? req.body.content : "";
    const fullContent = raw.trimStart().startsWith("#") ? raw : `# ${title}\n\n${raw}`;
    // Auto-backup before overwriting meaningful edits (Scrivener-style safety net)
    const oldBody = stripHeading(oldContent).trim();
    const newBody = stripHeading(fullContent).trim();
    if (oldBody && oldBody !== newBody && Math.abs(oldContent.length - fullContent.length) >= 40) {
      const oldTitle = (oldContent.split(/\r?\n/)[0] || "未命名章節").replace(/^#+/, "").trim() || "未命名章節";
      await pushSnapshot(dir, id, { label: "存檔前自動備份", title: oldTitle, content: oldContent, auto: true }, true);
    }
    await fs.writeFile(file, fullContent, "utf8");
    const newWords = countNonWs(fullContent);
    const tracker = await recordDailyDelta(dir, newWords - oldWords);
    const meta = await readChapterMeta(dir);
    res.json({
      id,
      title,
      content: fullContent,
      words: newWords,
      updated: nowSeconds(),
      status: normalizeStatus(meta[id]?.status),
      order: meta[id]?.order ?? null,
      tracker,
    });
  })
);

app.get(
  "/api/chapter/:id/snapshots",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const id = String(req.params.id || "");
    const list = await readSnapshots(dir, id);
    res.json({ chapter_id: id, snapshots: list.map(summarizeSnapshot) });
  })
);

app.get(
  "/api/chapter/:id/snapshots/:snapId",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const id = String(req.params.id || "");
    const snapId = String(req.params.snapId || "");
    const list = await readSnapshots(dir, id);
    const snap = list.find((s) => s.id === snapId);
    if (!snap) throw ApiError.notFound("找不到這個版本快照。");
    res.json({ snapshot: { ...snap, body: stripHeading(snap.content) } });
  })
);

app.post(
  "/api/chapter/:id/snapshots",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const id = String(req.params.id || "");
    const file = chapterFilePath(dir, id);
    const saved = await fs.readFile(file, "utf8").catch(() => {
      throw ApiError.notFound("找不到這個章節。");
    });
    const label = String(req.body?.label || "").trim() || "手動快照";
    const providedContent = typeof req.body?.content === "string" ? req.body.content : null;
    const providedTitle = typeof req.body?.title === "string" ? req.body.title.trim() : "";
    const title = providedTitle || (saved.split(/\r?\n/)[0] || "未命名章節").replace(/^#+/, "").trim() || "未命名章節";
    const content =
      providedContent !== null
        ? providedContent.trimStart().startsWith("#")
          ? providedContent
          : `# ${title}\n\n${providedContent}`
        : saved;
    const snap = await pushSnapshot(dir, id, { label, title, content, auto: false });
    const list = await readSnapshots(dir, id);
    res.json({ ok: true, snapshot: snap ? summarizeSnapshot(snap) : null, snapshots: list.map(summarizeSnapshot) });
  })
);

app.post(
  "/api/chapter/:id/snapshots/:snapId/restore",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const id = String(req.params.id || "");
    const snapId = String(req.params.snapId || "");
    const list = await readSnapshots(dir, id);
    const snap = list.find((s) => s.id === snapId);
    if (!snap) throw ApiError.notFound("找不到這個版本快照。");
    const file = chapterFilePath(dir, id);
    const current = await fs.readFile(file, "utf8").catch(() => "");
    const oldWords = countNonWs(current);
    if (current.trim() && current !== snap.content) {
      const curTitle = (current.split(/\r?\n/)[0] || "未命名章節").replace(/^#+/, "").trim() || "未命名章節";
      await pushSnapshot(dir, id, { label: "還原前自動備份", title: curTitle, content: current, auto: true }, true);
    }
    await fs.writeFile(file, snap.content, "utf8");
    const newWords = countNonWs(snap.content);
    await recordDailyDelta(dir, newWords - oldWords);
    const updatedList = await readSnapshots(dir, id);
    res.json({
      ok: true,
      chapter: {
        id,
        title: snap.title,
        content: snap.content,
        body: stripHeading(snap.content),
        words: newWords,
        updated: nowSeconds(),
      },
      snapshots: updatedList.map(summarizeSnapshot),
    });
  })
);

app.delete(
  "/api/chapter/:id/snapshots/:snapId",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const id = String(req.params.id || "");
    const snapId = String(req.params.snapId || "");
    const list = await readSnapshots(dir, id);
    const next = list.filter((s) => s.id !== snapId);
    await writeSnapshots(dir, id, next);
    res.json({ ok: true, snapshots: next.map(summarizeSnapshot) });
  })
);

// Cross-project search & safe replace (Scrivener-inspired)
function countOccurrences(haystack: string, needle: string): number {
  if (!needle) return 0;
  let count = 0;
  let idx = 0;
  const lowHay = haystack.toLowerCase();
  const lowNeedle = needle.toLowerCase();
  while ((idx = lowHay.indexOf(lowNeedle, idx)) !== -1) {
    count++;
    idx += lowNeedle.length;
  }
  return count;
}

function makeSnippet(text: string, needle: string): string {
  const flat = text.replace(/\s+/g, " ").trim();
  const pos = flat.toLowerCase().indexOf(needle.toLowerCase());
  if (pos === -1) return truncateChars(flat, 90);
  const start = Math.max(0, pos - 28);
  const end = Math.min(flat.length, pos + needle.length + 46);
  return `${start > 0 ? "…" : ""}${flat.slice(start, end)}${end < flat.length ? "…" : ""}`;
}

app.get(
  "/api/search",
  asyncRoute(async (req, res) => {
    const q = String(req.query?.q || "").trim();
    if (!q) return res.json({ query: "", total_hits: 0, results: [] });
    const { dir } = await activeBookContext(ROOT);
    const [chapters, bible, outline] = await Promise.all([
      readChapters(dir),
      readBible(dir),
      readOutline(dir),
    ]);
    const results: Array<{
      kind: "chapter" | "bible" | "outline";
      id: string;
      title: string;
      count: number;
      snippet: string;
      chapter_id?: string;
    }> = [];
    let totalHits = 0;
    for (const ch of chapters) {
      const body = stripHeading(ch.content);
      const count = countOccurrences(ch.title, q) + countOccurrences(body, q);
      if (count > 0) {
        totalHits += count;
        results.push({
          kind: "chapter",
          id: ch.id,
          chapter_id: ch.id,
          title: ch.title,
          count,
          snippet: makeSnippet(body || ch.title, q),
        });
      }
    }
    const bibleCount = countOccurrences(bible, q);
    if (bibleCount > 0) {
      totalHits += bibleCount;
      results.push({
        kind: "bible",
        id: "bible",
        title: "故事聖經",
        count: bibleCount,
        snippet: makeSnippet(bible, q),
      });
    }
    for (const ch of chapters) {
      const co = outline.chapters[ch.id];
      if (!co) continue;
      const joined = [co.goal, co.obstacle, co.turn, co.cost, co.hook, ...(co.beats || []).map((b) => b.text)].join(" ");
      const count = countOccurrences(joined, q);
      if (count > 0) {
        totalHits += count;
        results.push({
          kind: "outline",
          id: `outline-${ch.id}`,
          chapter_id: ch.id,
          title: `章綱：${ch.title}`,
          count,
          snippet: makeSnippet(joined, q),
        });
      }
    }
    res.json({ query: q, total_hits: totalHits, results });
  })
);

app.post(
  "/api/search/replace",
  asyncRoute(async (req, res) => {
    const query = String(req.body?.query || "");
    const replacement = String(req.body?.replacement ?? "");
    const targetChapterId = typeof req.body?.chapter_id === "string" ? req.body.chapter_id.trim() : "";
    if (!query) throw ApiError.badRequest("請輸入要搜尋的文字。");
    if (query === replacement) throw ApiError.badRequest("取代文字與搜尋文字相同。");
    const { dir } = await activeBookContext(ROOT);
    const chapters = await readChapters(dir);
    const targets = targetChapterId ? chapters.filter((c) => c.id === targetChapterId) : chapters;
    let replacedCount = 0;
    let changedChapters = 0;
    for (const ch of targets) {
      const parts = ch.content.split(query);
      const count = parts.length - 1;
      if (count <= 0) continue;
      await pushSnapshot(dir, ch.id, { label: `取代前備份（${truncateChars(query, 10)}）`, title: ch.title, content: ch.content, auto: true }, true);
      const nextContent = parts.join(replacement);
      await fs.writeFile(chapterFilePath(dir, ch.id), nextContent, "utf8");
      replacedCount += count;
      changedChapters += 1;
    }
    res.json({ ok: true, replaced_count: replacedCount, changed_chapters: changedChapters });
  })
);

app.delete(
  "/api/chapter/:id",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const id = String(req.params.id || "");
    await fs.unlink(chapterFilePath(dir, id)).catch(() => undefined);
    await fs.unlink(snapshotFilePath(dir, id)).catch(() => undefined);
    const meta = await readChapterMeta(dir);
    delete meta[id];
    await persistChapterMeta(dir, meta);
    res.json({ ok: true });
  })
);

app.post(
  "/api/chapter/:id/status",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const id = String(req.params.id || "");
    const status = normalizeStatus(String(req.body?.status || "draft"));
    if (status === "final") {
      const [content, team] = await Promise.all([
        fs.readFile(chapterFilePath(dir, id), "utf8").catch(() => ""),
        readTeam(ROOT),
      ]);
      const leaks = personaLeakPhrases(team).filter((p) => p && content.includes(p));
      if (leaks.length > 0) {
        throw ApiError.badRequest(`章節包含員工口頭禪外洩（${leaks.join("、")}），請清除後再設為定稿。`);
      }
    }
    const meta = await readChapterMeta(dir);
    meta[id] = { ...(meta[id] || { status: "draft" }), status };
    await persistChapterMeta(dir, meta);
    res.json({ ok: true, id, status });
  })
);

app.post(
  "/api/chapter/order",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const ids = Array.isArray(req.body?.ids) ? req.body.ids.map(String) : [];
    const meta = await readChapterMeta(dir);
    ids.forEach((id: string, idx: number) => {
      meta[id] = { ...(meta[id] || { status: "draft" }), order: idx + 1 };
    });
    await persistChapterMeta(dir, meta);
    res.json({ ok: true, ids });
  })
);

function normalizeTeamUpdate(body: Record<string, any>, fallback?: TeamMember): TeamMember {
  const pick = (key: string, prev = "") =>
    typeof body[key] === "string" ? body[key].trim() : prev;
  const department = pick("department", fallback?.department || "讀者陪審團");
  const title = pick("title", fallback?.title || "試讀員");
  const name = pick("name", fallback?.name || "");
  const group = pick("group", fallback?.group || department);
  const focus = pick("focus", fallback?.focus || "");
  const personality = pick("personality", pick("persona", fallback?.personality || fallback?.persona || ""));
  const style = pick("style", fallback?.style || "");
  const voice = pick("voice", fallback?.voice || fallback?.catchphrase || "");
  const quirks = pick("quirks", fallback?.quirks || "");
  const taboo = pick("taboo", fallback?.taboo || "");
  const catchphrase = pick("catchphrase", fallback?.catchphrase || "");
  const rawSys = pick("system_prompt", fallback?.system_prompt || "");
  const system_prompt =
    rawSys ||
    `你是${department}的${title}「${name}」${focus ? `，專注於：${focus}` : ""}。${personality ? `人格特質：${personality}。` : ""}${style ? `文風：${style}。` : ""}${taboo ? `底線：${taboo}。` : ""}請給出符合角色性格與風格的內容。`;
  return {
    id: fallback?.id || `member-${nowMillis()}`,
    department,
    title,
    name,
    group,
    focus,
    persona: personality || pick("persona", fallback?.persona || ""),
    personality,
    style,
    voice,
    quirks,
    taboo,
    catchphrase,
    system_prompt,
    checklist: Array.isArray(body.checklist)
      ? body.checklist.map((x: any) => String(x).trim()).filter(Boolean)
      : fallback?.checklist || [],
    permissions: Array.isArray(body.permissions)
      ? body.permissions.map(String)
      : fallback?.permissions || ["review"],
    temperature:
      typeof body.temperature === "number" && Number.isFinite(body.temperature)
        ? clamp(body.temperature, 0.05, 1.5)
        : Number.isFinite(Number(body.temperature)) && body.temperature !== undefined
          ? clamp(Number(body.temperature), 0.05, 1.5)
          : fallback?.temperature ?? 0.6,
    core: fallback?.core ?? false,
  };
}

// Team endpoints
app.post(
  "/api/team",
  asyncRoute(async (req, res) => {
    const body = req.body || {};
    const team = await readTeam(ROOT);
    const name = String(body.name || "").trim();
    if (!name) throw ApiError.badRequest("請填寫成員名稱。");
    const member = normalizeTeamUpdate({ ...body, name });
    team.push(member);
    await persistTeam(ROOT, team);
    res.json({ ok: true, member, team });
  })
);

app.put(
  "/api/team/:id",
  asyncRoute(async (req, res) => {
    const id = String(req.params.id || "");
    const body = req.body || {};
    const team = await readTeam(ROOT);
    const idx = team.findIndex((m) => m.id === id);
    if (idx < 0) throw ApiError.notFound("找不到這位成員。");
    const cur = team[idx];
    team[idx] = normalizeTeamUpdate(body, cur);
    await persistTeam(ROOT, team);
    res.json({ ok: true, member: team[idx], team });
  })
);

app.delete(
  "/api/team/:id",
  asyncRoute(async (req, res) => {
    const id = String(req.params.id || "");
    const team = await readTeam(ROOT);
    const target = team.find((m) => m.id === id);
    if (!target) throw ApiError.notFound("找不到這位成員。");
    if (target.core) throw ApiError.badRequest("核心職務成員不可移除。");
    const next = team.filter((m) => m.id !== id);
    await persistTeam(ROOT, next);
    res.json({ ok: true, team: next });
  })
);

// Outlines & Plot options
app.post(
  "/api/outline/volume",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const body = req.body || {};
    const title = String(body.title || "").trim();
    if (!title) throw ApiError.badRequest("請填寫卷名。");
    const outline = await readOutline(dir);
    const id = typeof body.id === "string" && body.id.trim() ? body.id.trim() : `vol-${nowMillis()}`;
    const volume = {
      id,
      title,
      summary: String(body.summary || "").trim(),
      goal: String(body.goal || "").trim(),
      mid: String(body.mid || "").trim(),
      climax: String(body.climax || "").trim(),
      hook: String(body.hook || "").trim(),
    };
    const idx = outline.volumes.findIndex((v) => v.id === id);
    if (idx >= 0) outline.volumes[idx] = volume;
    else outline.volumes.push(volume);
    await persistOutline(dir, outline);
    res.json({ ok: true, volume, volumes: outline.volumes });
  })
);

app.delete(
  "/api/outline/volume/:id",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const id = String(req.params.id || "");
    const outline = await readOutline(dir);
    outline.volumes = outline.volumes.filter((v) => v.id !== id);
    await persistOutline(dir, outline);
    res.json({ ok: true, volumes: outline.volumes });
  })
);

app.put(
  "/api/outline/chapter/:id",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const id = String(req.params.id || "");
    const body = req.body || {};
    const outline = await readOutline(dir);
    const prev = outline.chapters[id];
    const beats = Array.isArray(body.beats)
      ? body.beats
          .map((b: Record<string, unknown>, i: number) => ({
            id: typeof b.id === "string" && b.id ? b.id : `beat-${nowMillis()}-${i}`,
            text: String(b.text || "").trim(),
            done: Boolean(b.done),
          }))
          .filter((b: { text: string }) => b.text)
      : prev?.beats || [];
    const entry: ChapterOutline = {
      volume_id: String(body.volume_id ?? prev?.volume_id ?? "").trim(),
      goal: String(body.goal ?? prev?.goal ?? "").trim(),
      obstacle: String(body.obstacle ?? prev?.obstacle ?? "").trim(),
      turn: String(body.turn ?? prev?.turn ?? "").trim(),
      cost: String(body.cost ?? prev?.cost ?? "").trim(),
      hook: String(body.hook ?? prev?.hook ?? "").trim(),
      beats,
      chosen_option: body.chosen_option !== undefined ? body.chosen_option : prev?.chosen_option ?? null,
      hook_review: typeof body.hook_review === "string" ? body.hook_review : prev?.hook_review ?? "",
    };
    outline.chapters[id] = entry;
    await persistOutline(dir, outline);
    res.json({ ok: true, chapter_id: id, outline: entry });
  })
);

app.post(
  "/api/plot/options",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const chapterId = String(req.body?.chapter_id || "").trim();
    if (!chapterId) throw ApiError.badRequest("請先選取章節。");
    const [title, chBody] = await loadChapterFile(dir, chapterId);
    const [team, bible, outline] = await Promise.all([
      readTeam(ROOT),
      readBible(dir),
      readOutline(dir),
    ]);
    const chief = memberOrDefault(team, "chief_editor");
    const chOutline = outline.chapters[chapterId];
    const volume = chOutline?.volume_id ? outline.volumes.find((v) => v.id === chOutline.volume_id) : null;
    const outlineText = chOutline ? outlineBlock(chOutline, volume) : "";
    const [langLabel, langRule] = languageSpec(req.body?.language);
    const focused = focusBibleForContext(bible, `${title}\n${outlineText}\n${chBody}`, 1600);
    const prompt =
      `你是企劃部總編，只輸出 JSON 陣列（3 個走向）。\n${langRule}\n[輸出語言]${langLabel}\n${roleBlock(chief)}\n` +
      `[章節]${title}\n[故事聖經]\n${focused.text}\n${outlineText ? `[三級大綱]\n${outlineText}\n` : ""}` +
      `${chBody ? `[目前已寫內容尾段]\n${charSliceTail(chBody, 900)}\n` : ""}` +
      `請推演 3 個不同風格的下一幕走向 JSON 陣列：[{"title":"標題","direction":"走向","conflict":"衝突與代價","hook":"章尾鉤子"}]`;
    const run = await runModel({
      roleId: "chief_editor",
      systemInstruction: `${langRule}\n${roleBlock(chief)}\n只輸出 JSON 陣列，不要解釋。`,
      prompt,
      nPredict: 900,
      temperature: 0.78,
      ctxSize: clamp(cachedSettings.ctx_size ?? 8192, 2048, 32768),
      responseSchema: PLOT_OPTIONS_SCHEMA,
    });
    const options = parsePlotOptions(run.text);
    outline.options[chapterId] = { created: nowSeconds(), options };
    await persistOutline(dir, outline);
    res.json({
      ok: true,
      chapter_id: chapterId,
      options,
      meta: { engine: run.engine, model: run.model, thinking_level: run.thinking_level, latency_ms: run.latency_ms },
    });
  })
);

app.post(
  "/api/plot/choose",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const chapterId = String(req.body?.chapter_id || "").trim();
    const optionId = String(req.body?.option_id || "").trim();
    const outline = await readOutline(dir);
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
    await persistOutline(dir, outline);
    res.json({ ok: true, chapter_id: chapterId, chosen_option: option, outline: entry });
  })
);

// Review tickets, panel & partial revision
app.post(
  "/api/review/tickets",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const body = req.body || {};
    const chapterId = String(body.chapter_id || "");
    const [chapterTitle, fileBody] = await loadChapterFile(dir, chapterId);
    const chBody = typeof body.content === "string" && body.content.trim() ? stripHeading(body.content) : fileBody;
    if (!chBody.trim()) throw ApiError.badRequest("章節目前沒有正文，請先生成或寫下初稿。");
    const ctxSize = clamp(cachedSettings.ctx_size ?? 8192, 2048, 32768);
    const [team, reviews, outline, bible, prevCtx] = await Promise.all([
      readTeam(ROOT),
      readReviews(dir),
      readOutline(dir),
      readBible(dir),
      buildPrevChaptersContext(dir, chapterId, 1200),
    ]);
    const editor = memberOrDefault(team, "harsh_editor");
    const round = clamp(Number(body.round) || 1, 1, 3);
    const chOutline = outline.chapters[chapterId];
    const volume = chOutline?.volume_id ? outline.volumes.find((v) => v.id === chOutline.volume_id) : null;
    const outlineText = chOutline ? outlineBlock(chOutline, volume) : "";
    const [langLabel, langRule] = languageSpec(body.language);
    const focused = focusBibleForContext(bible, `${chapterTitle}\n${outlineText}\n${chBody}`, 1300);
    const prompt = buildReviewPrompt(
      editor,
      chapterTitle,
      chBody,
      focused.text,
      outlineText,
      reviews.latest[chapterId],
      round,
      langLabel,
      langRule,
      ctxSize,
      prevCtx.text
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
    const record = parseReviewRecord(run.text, chapterId, chapterTitle, round, editor);
    record.context_chapters = prevCtx.titles;
    reviews.latest[chapterId] = record;
    reviews.history.push(record);
    if (reviews.history.length > 300) reviews.history.splice(0, reviews.history.length - 300);
    await persistReviews(dir, reviews);
    res.json({
      ok: true,
      record,
      review_summary: reviewSummary(reviews),
      meta: { engine: run.engine, model: run.model, thinking_level: run.thinking_level, latency_ms: run.latency_ms },
    });
  })
);

app.post(
  "/api/review/panel",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const body = req.body || {};
    const chapterId = String(body.chapter_id || "");
    const [chapterTitle, fileBody] = await loadChapterFile(dir, chapterId);
    const chBody = typeof body.content === "string" && body.content.trim() ? stripHeading(body.content) : fileBody;
    if (!chBody.trim()) throw ApiError.badRequest("章節目前沒有正文，無法進行陪審團審稿。");
    const ctxSize = clamp(cachedSettings.ctx_size ?? 8192, 2048, 32768);
    const [team, reviews, outline, bible, prevCtx] = await Promise.all([
      readTeam(ROOT),
      readReviews(dir),
      readOutline(dir),
      readBible(dir),
      buildPrevChaptersContext(dir, chapterId, 1200),
    ]);
    const requestedIds = Array.isArray(body.reviewer_ids) ? body.reviewer_ids.map(String) : [];
    const reviewers = requestedIds
      .map((id: string) => findMember(team, id))
      .filter((m: TeamMember | undefined): m is TeamMember => Boolean(m));
    if (reviewers.length < 2) throw ApiError.badRequest("陪審團至少需要 2 位審稿成員。");
    const round = clamp(Number(body.round) || 1, 1, 3);
    const chOutline = outline.chapters[chapterId];
    const volume = chOutline?.volume_id ? outline.volumes.find((v) => v.id === chOutline.volume_id) : null;
    const outlineText = chOutline ? outlineBlock(chOutline, volume) : "";
    const [langLabel, langRule] = languageSpec(body.language);
    const focused = focusBibleForContext(bible, `${chapterTitle}\n${outlineText}\n${chBody}`, 1300);

    const allTickets: Ticket[] = [];
    const panelEntries: ReviewPanelEntry[] = [];
    let scoreSum = 0;
    let passCount = 0;
    for (const reviewer of reviewers) {
      const prompt = buildReviewPrompt(
        reviewer,
        chapterTitle,
        chBody,
        focused.text,
        outlineText,
        reviews.latest[chapterId],
        round,
        langLabel,
        langRule,
        ctxSize,
        prevCtx.text
      );
      const run = await runModel({
        roleId: reviewer.id,
        systemInstruction: `${langRule}\n${roleBlock(reviewer)}\n只輸出規定的 JSON 物件。`,
        prompt,
        nPredict: 900,
        temperature: clamp(reviewer.temperature, 0.2, 0.8),
        ctxSize,
        responseSchema: REVIEW_RECORD_SCHEMA,
      });
      const rec = parseReviewRecord(run.text, chapterId, chapterTitle, round, reviewer);
      scoreSum += rec.score;
      if (rec.verdict === "pass") passCount++;
      panelEntries.push({
        reviewer_id: reviewer.id,
        reviewer_name: `${reviewer.name}（${reviewer.title}）`,
        department: reviewer.department,
        verdict: rec.verdict,
        score: rec.score,
        summary: rec.summary,
        ticket_count: rec.tickets.length,
      });
      for (const t of rec.tickets) {
        allTickets.push({ ...t, id: allTickets.length + 1 });
      }
    }
    const avgScore = Math.round(scoreSum / reviewers.length);
    const merged: ReviewRecord = {
      id: `rev-${nowMillis()}`,
      chapter_id: chapterId,
      chapter_title: chapterTitle,
      created: nowSeconds(),
      round,
      verdict: passCount === reviewers.length && avgScore >= 80 ? "pass" : "revise",
      score: avgScore,
      summary: `陪審團 ${reviewers.length} 組審畢：${passCount} 組通過，平均 ${avgScore} 分，共 ${allTickets.length} 項退修意見。`,
      tickets: allTickets,
      resolved_ids: [],
      raw: JSON.stringify(panelEntries, null, 2),
      panel: panelEntries,
      context_chapters: prevCtx.titles,
    };
    reviews.latest[chapterId] = merged;
    reviews.history.push(merged);
    if (reviews.history.length > 300) reviews.history.splice(0, reviews.history.length - 300);
    await persistReviews(dir, reviews);
    res.json({ ok: true, record: merged, review_summary: reviewSummary(reviews) });
  })
);

app.post(
  "/api/review/revise",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const body = req.body || {};
    const chapterId = String(body.chapter_id || "");
    const [chapterTitle] = await loadChapterFile(dir, chapterId);
    const reviews = await readReviews(dir);
    const latest = reviews.latest[chapterId];
    if (!latest) throw ApiError.badRequest("此章還沒有退修單，請先執行毒舌責編審稿。");
    const wanted =
      Array.isArray(body.ticket_ids) && body.ticket_ids.length > 0
        ? new Set(body.ticket_ids.map(Number))
        : null;
    const selected = latest.tickets.filter((t) =>
      wanted ? wanted.has(t.id) : !latest.resolved_ids.includes(t.id)
    );
    if (selected.length === 0) throw ApiError.badRequest("沒有可處理的退修點。");
    const paragraphs = splitParagraphs(stripHeading(String(body.content || "")));
    if (paragraphs.length === 0) throw ApiError.badRequest("章節目前沒有正文，無法局部重寫。");

    const targets = new Map<number, Ticket[]>();
    const skipped: Array<Record<string, unknown>> = [];
    for (const ticket of selected) {
      const idx = resolveParagraph(paragraphs, ticket);
      if (idx === null) {
        skipped.push({ ticket_id: ticket.id, issue: ticket.issue, reason: "找不到對應段落位置或原文引用。" });
      } else {
        const list = targets.get(idx) || [];
        list.push(ticket);
        targets.set(idx, list);
      }
    }
    if (targets.size === 0) {
      throw ApiError.badRequest("退修單的段落位置與原文引用皆無法對應正文，請重新產生退修單。");
    }
    const ctxSize = clamp(cachedSettings.ctx_size ?? 8192, 2048, 32768);
    const [team, bible, outline] = await Promise.all([readTeam(ROOT), readBible(dir), readOutline(dir)]);
    const writer = memberOrDefault(team, "lead_writer");
    const chOutline = outline.chapters[chapterId];
    const volume = chOutline?.volume_id ? outline.volumes.find((v) => v.id === chOutline.volume_id) : null;
    const outlineText = chOutline ? outlineBlock(chOutline, volume) : "";
    const [bibleLimit, contextLimit] = promptBudget(ctxSize);
    const [langLabel, langRule] = languageSpec(body.language);
    const changes: Array<Record<string, unknown>> = [];
    const failures: Array<Record<string, unknown>> = [];
    const appliedIds: number[] = [];

    for (const [index, tickets] of Array.from(targets.entries()).sort((a, b) => a[0] - b[0])) {
      const original = paragraphs[index];
      const neighborLimit = Math.max(250, Math.floor(contextLimit / 3));
      const previous = index > 0 ? `【前一段（只讀）】\n${charSliceTail(paragraphs[index - 1], neighborLimit)}\n` : "";
      const next = index + 1 < paragraphs.length ? `【下一段（只讀）】\n${truncateChars(paragraphs[index + 1], neighborLimit)}\n` : "";
      const ticketLines = tickets.map((t) => `- #${t.id} [${t.kind}] ${t.issue}；修改指令：${t.instruction}`).join("\n");
      const basePrompt =
        `${langRule}\n[輸出語言]${langLabel}\n${roleBlock(writer)}\n` +
        `[任務] 局部重寫第${index + 1}段，必須實質修改句子來解決退修點。\n` +
        `[故事聖經]\n${truncateChars(bible.trim(), Math.min(bibleLimit, 1000))}\n` +
        `${outlineText ? `[三級大綱]\n${truncateChars(outlineText, 500)}\n` : ""}` +
        `${previous}${next}[退修單]\n${ticketLines}\n[原段落]\n${original}\n只輸出重寫後的這一段正文：\n`;
      let revised: string | null = null;
      for (let attempt = 0; attempt < 2; attempt++) {
        const prompt =
          attempt === 0
            ? basePrompt
            : `${basePrompt}\n【重要提醒】上次輸出與原段落重複，這次請務必實質改寫句型與細節。\n`;
        const run = await runModel({
          roleId: "lead_writer",
          systemInstruction: `${langRule}\n${roleBlock(writer)}\n只輸出重寫後的單一段落正文，不要段號或解釋。`,
          prompt,
          nPredict: clamp(Math.round(countNonWs(original) * 1.9 + 140), 220, 1000),
          temperature: attempt === 0 ? 0.72 : 0.85,
          ctxSize,
        });
        const scrubbed = scrubPersonaLeaks(run.text, team).text;
        revised = sanitizeRevisedParagraph(
          scrubbed,
          original,
          index > 0 ? paragraphs[index - 1] : null,
          index + 1 < paragraphs.length ? paragraphs[index + 1] : null
        );
        if (revised) break;
      }
      if (!revised) {
        failures.push({ paragraph_index: index, ticket_ids: tickets.map((t) => t.id), reason: "連續兩次輸出與原段重複，已略過。" });
        continue;
      }
      paragraphs[index] = revised;
      const ids = tickets.map((t) => t.id);
      appliedIds.push(...ids);
      changes.push({ paragraph_index: index, ticket_ids: ids, before: original, after: revised });
    }
    if (appliedIds.length === 0) {
      throw ApiError.badRequest(`局部重寫全部失敗：${failures[0]?.reason || "未知錯誤"}`);
    }
    const revision = scrubPersonaLeaks(paragraphs.join("\n\n"), team).text;
    const updatedRecord = { ...latest, resolved_ids: Array.from(new Set([...latest.resolved_ids, ...appliedIds])) };
    reviews.latest[chapterId] = updatedRecord;
    await persistReviews(dir, reviews);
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
    const { dir } = await activeBookContext(ROOT);
    const body = req.body || {};
    const chapterId = String(body.chapter_id || "");
    const [title, fileBody] = await loadChapterFile(dir, chapterId);
    const chBody = typeof body.content === "string" && body.content.trim() ? stripHeading(body.content) : fileBody;
    if (!chBody.trim()) throw ApiError.badRequest("章節目前沒有正文，無法提取設定。");
    const [team, bible] = await Promise.all([readTeam(ROOT), readBible(dir)]);
    const keeper = memberOrDefault(team, "lore_keeper");
    const [langLabel, langRule] = languageSpec(body.language);
    const focused = focusBibleForContext(bible, `${title}\n${chBody}`, 1600);
    const prompt =
      `${langRule}\n[輸出語言]${langLabel}\n${roleBlock(keeper)}\n` +
      `[任務] 只提取故事聖經尚未記載的新設定。輸出 JSON：{"summary":"摘要","entries":[{"category":"人物","name":"名稱","fact":"新事實","evidence":"原文依據"}]}\n` +
      `[章節]${title}\n[故事聖經]\n${focused.text}\n[正文]\n${truncateChars(chBody, 4500)}\n`;
    const run = await runModel({
      roleId: "lore_keeper",
      systemInstruction: `${langRule}\n${roleBlock(keeper)}\n只輸出規定 JSON 物件。`,
      prompt,
      nPredict: 900,
      temperature: 0.25,
      ctxSize: clamp(cachedSettings.ctx_size ?? 8192, 2048, 32768),
      responseSchema: LORE_EXTRACT_SCHEMA,
    });
    const parsed = parseLoreResponse(run.text);
    if (parsed.entries.length === 0) {
      return res.json({ ok: true, suggestion: null, message: "設定師沒有找到需要新增的設定。" });
    }
    const suggestion: LoreSuggestion = {
      id: `lore-${nowMillis()}`,
      chapter_id: chapterId,
      chapter_title: title,
      created: nowSeconds(),
      status: "pending",
      summary: parsed.summary,
      entries: parsed.entries,
      raw: truncateChars(run.text, 3000),
    };
    const lore = await readLore(dir);
    lore.suggestions.push(suggestion);
    await persistLore(dir, lore);
    res.json({ ok: true, suggestion, lore_pending: lore.suggestions.filter((s) => s.status === "pending") });
  })
);

app.post(
  "/api/lore/apply",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const id = String(req.body?.id || "");
    const indexes = Array.isArray(req.body?.indexes) ? req.body.indexes.map(Number) : null;
    const lore = await readLore(dir);
    const entry = lore.suggestions.find((s) => s.id === id);
    if (!entry || entry.status !== "pending") throw ApiError.badRequest("找不到這筆待審設定提案。");
    const chosen: LoreEntry[] =
      indexes && indexes.length > 0
        ? indexes.map((i: number) => entry.entries[i]).filter((x: LoreEntry | undefined): x is LoreEntry => Boolean(x))
        : entry.entries;
    if (chosen.length === 0) throw ApiError.badRequest("請至少勾選一條要寫入故事聖經的設定。");
    let bible = await readBible(dir);
    if (bible.trimEnd()) bible = `${bible.trimEnd()}\n`;
    bible += `\n## 設定補充｜${entry.chapter_title}（${dateKeyFromSecs(entry.created)}）\n`;
    for (const item of chosen) {
      bible += `- **【${item.category}】${item.name}**：${item.fact}${item.evidence ? `（依據：${item.evidence}）` : ""}\n`;
    }
    await fs.writeFile(path.join(dir, "bible.md"), bible, "utf8");
    entry.status = "applied";
    await persistLore(dir, lore);
    res.json({ ok: true, bible, applied: chosen.length, lore_pending: lore.suggestions.filter((s) => s.status === "pending") });
  })
);

app.post(
  "/api/lore/:id/dismiss",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const id = String(req.params.id || "");
    const lore = await readLore(dir);
    const entry = lore.suggestions.find((s) => s.id === id);
    if (!entry) throw ApiError.badRequest("找不到這筆設定提案。");
    entry.status = "dismissed";
    await persistLore(dir, lore);
    res.json({ ok: true, lore_pending: lore.suggestions.filter((s) => s.status === "pending") });
  })
);

// Tracker endpoints
app.put(
  "/api/tracker/goals",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const tracker = await readTracker(dir);
    tracker.daily_goal = clamp(Number(req.body?.daily_goal) || 2000, 300, 50000);
    tracker.book_goal = clamp(Number(req.body?.book_goal) || 100000, 1000, 10000000);
    await persistTracker(dir, tracker);
    res.json({ ok: true, tracker });
  })
);

app.post(
  "/api/tracker/foreshadow",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const body = req.body || {};
    const tracker = await readTracker(dir);
    const id = typeof body.id === "string" && body.id.trim() ? body.id.trim() : `fs-${nowMillis()}`;
    const item = {
      id,
      title: String(body.title || "").trim(),
      note: String(body.note || "").trim(),
      planted_chapter_id: String(body.planted_chapter_id || "").trim(),
      planted_chapter: String(body.planted_chapter || "").trim(),
      payoff_chapter: String(body.payoff_chapter || "").trim(),
      status: (body.status === "paid" || body.status === "dropped" ? body.status : "open") as "open" | "paid" | "dropped",
    };
    if (!item.title) throw ApiError.badRequest("請填寫伏筆標題。");
    const idx = tracker.foreshadowing.findIndex((f) => f.id === id);
    if (idx >= 0) tracker.foreshadowing[idx] = item;
    else tracker.foreshadowing.push(item);
    await persistTracker(dir, tracker);
    res.json({ ok: true, item, foreshadowing: tracker.foreshadowing });
  })
);

app.delete(
  "/api/tracker/foreshadow/:id",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const tracker = await readTracker(dir);
    tracker.foreshadowing = tracker.foreshadowing.filter((f) => f.id !== String(req.params.id));
    await persistTracker(dir, tracker);
    res.json({ ok: true, foreshadowing: tracker.foreshadowing });
  })
);

function normalizeCharacterPayload(body: Record<string, any>, fallbackId?: string) {
  const noteText = String(body.notes ?? body.note ?? "").trim();
  return {
    id: typeof body.id === "string" && body.id.trim() ? body.id.trim() : fallbackId || `char-${nowMillis()}`,
    name: String(body.name || "").trim().slice(0, 80),
    role: String(body.role || "").trim().slice(0, 100),
    archetype: String(body.archetype || "").trim().slice(0, 80),
    age: String(body.age || "").trim().slice(0, 40),
    appearance: String(body.appearance || "").trim().slice(0, 500),
    personality: String(body.personality || "").trim().slice(0, 500),
    goal: String(body.goal || "").trim().slice(0, 400),
    weakness: String(body.weakness || "").trim().slice(0, 400),
    relationship: String(body.relationship || "").trim().slice(0, 400),
    status: String(body.status || "").trim().slice(0, 240),
    affection: clamp(Number(body.affection) || 0, -100, 100),
    note: noteText.slice(0, 800),
    notes: noteText.slice(0, 800),
  };
}

app.post(
  "/api/tracker/character",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const body = req.body || {};
    const tracker = await readTracker(dir);
    const item = normalizeCharacterPayload(body);
    if (!item.name) throw ApiError.badRequest("請填寫角色名稱。");
    const idx = tracker.characters.findIndex((c) => c.id === item.id);
    if (idx >= 0) tracker.characters[idx] = item;
    else tracker.characters.push(item);
    await persistTracker(dir, tracker);
    res.json({ ok: true, item, characters: tracker.characters });
  })
);

app.post(
  "/api/tracker/characters/import",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const incoming = Array.isArray(req.body?.characters) ? req.body.characters : [];
    if (!incoming.length) throw ApiError.badRequest("沒有可匯入的角色資料。");
    if (incoming.length > 50) throw ApiError.badRequest("單次最多匯入 50 張角色卡。");
    const tracker = await readTracker(dir);
    const baseMs = nowMillis();
    let added = 0;
    let updated = 0;
    incoming.forEach((raw: any, i: number) => {
      const item = normalizeCharacterPayload(raw || {}, `char-${baseMs}-${i}`);
      if (!item.name) return;
      const idx = tracker.characters.findIndex((c) => c.name === item.name);
      if (idx >= 0) {
        tracker.characters[idx] = { ...tracker.characters[idx], ...item, id: tracker.characters[idx].id };
        updated += 1;
      } else {
        tracker.characters.push(item);
        added += 1;
      }
    });
    await persistTracker(dir, tracker);
    res.json({ ok: true, added, updated, characters: tracker.characters });
  })
);

app.delete(
  "/api/tracker/character/:id",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const tracker = await readTracker(dir);
    tracker.characters = tracker.characters.filter((c) => c.id !== String(req.params.id));
    await persistTracker(dir, tracker);
    res.json({ ok: true, characters: tracker.characters });
  })
);

// Bible endpoints
app.get(
  "/api/bible",
  asyncRoute(async (_req, res) => {
    const { dir } = await activeBookContext(ROOT);
    res.json({ bible: await readBible(dir) });
  })
);

app.put(
  "/api/bible",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const bible = typeof req.body?.bible === "string" ? req.body.bible : "";
    await fs.writeFile(path.join(dir, "bible.md"), bible, "utf8");
    res.json({ ok: true });
  })
);

// Models & engine endpoints
app.get(
  "/api/models",
  asyncRoute(async (_req, res) => {
    const dir = path.join(ROOT, "models");
    await fs.mkdir(dir, { recursive: true });
    const entries = await fs.readdir(dir, { withFileTypes: true }).catch(() => []);
    const models: Array<{ name: string; path: string; size: number }> = [];
    for (const e of entries) {
      if (!e.isFile() || !e.name.toLowerCase().endsWith(".gguf")) continue;
      const full = path.join(dir, e.name);
      const stat = await fs.stat(full);
      models.push({ name: e.name, path: full, size: stat.size });
    }
    res.json({ directory: cleanWinPath(dir), models });
  })
);

app.post(
  "/api/model/select",
  asyncRoute(async (req, res) => {
    const p = cleanWinPath(String(req.body?.path || ""));
    if (!p) throw ApiError.badRequest("請提供模型路徑。");
    const next: Settings = { ...cachedSettings, model_path: p };
    await saveSettings(next);
    res.json({ ok: true, path: p, message: "GGUF 路徑已設定。" });
  })
);

app.post(
  "/api/model/upload",
  asyncRoute(async (req, res) => {
    const modelsDir = path.join(ROOT, "models");
    await fs.mkdir(modelsDir, { recursive: true });
    await new Promise<void>((resolve, reject) => {
      const bb = busboy({ headers: req.headers });
      let savedPath = "";
      bb.on("file", (_name, file, info) => {
        const safeName = path.basename(info.filename || `model-${nowMillis()}.gguf`);
        savedPath = path.join(modelsDir, safeName);
        file.pipe(createWriteStream(savedPath));
      });
      bb.on("finish", async () => {
        if (!savedPath) return reject(ApiError.badRequest("未收到上傳檔案。"));
        await saveSettings({ ...cachedSettings, model_path: savedPath });
        res.json({ ok: true, path: savedPath });
        resolve();
      });
      bb.on("error", reject);
      req.pipe(bb);
    });
  })
);

app.post(
  "/api/settings/runtime",
  asyncRoute(async (req, res) => {
    const b = req.body || {};
    const next: Settings = { ...cachedSettings };
    if (typeof b.llama_cli_path === "string") next.llama_cli_path = b.llama_cli_path.trim() || null;
    if (typeof b.llama_server_path === "string") next.llama_server_path = b.llama_server_path.trim() || null;
    if (typeof b.llama_server_url === "string") {
      next.llama_server_url = normalizeLlamaServerUrl(b.llama_server_url);
    }
    if (typeof b.llama_server_autostart === "boolean") {
      next.llama_server_autostart = b.llama_server_autostart;
    }
    if (b.local_backend === "server" || b.local_backend === "cli") {
      next.local_backend = b.local_backend;
    }
    if (typeof b.gpu_layers === "number") next.gpu_layers = clamp(Math.trunc(b.gpu_layers), 0, 999);
    if (typeof b.ctx_size === "number") next.ctx_size = clamp(Math.trunc(b.ctx_size), 2048, 32768);
    if (typeof b.temperature === "number") next.temperature = clamp(b.temperature, 0.1, 1.5);
    if (typeof b.repeat_penalty === "number") next.repeat_penalty = clamp(b.repeat_penalty, 0.8, 2.0);
    if (typeof b.top_p === "number") next.top_p = clamp(b.top_p, 0.1, 1.0);
    if (typeof b.context_previous_chapters === "number") {
      next.context_previous_chapters = clamp(Math.trunc(b.context_previous_chapters), 1, 20);
    }
    if (typeof b.threads === "number") next.threads = Math.max(0, Math.trunc(b.threads));
    if (typeof b.threads_batch === "number") next.threads_batch = Math.max(0, Math.trunc(b.threads_batch));
    if (typeof b.batch_size === "number") next.batch_size = Math.max(0, Math.trunc(b.batch_size));
    if (typeof b.ubatch_size === "number") next.ubatch_size = Math.max(0, Math.trunc(b.ubatch_size));
    if (typeof b.flash_attn === "string") next.flash_attn = b.flash_attn;
    if (typeof b.cache_type_k === "string") next.cache_type_k = b.cache_type_k;
    if (typeof b.cache_type_v === "string") next.cache_type_v = b.cache_type_v;
    if (b.ai_engine === "gemini" || b.ai_engine === "local") next.ai_engine = b.ai_engine;
    if (typeof b.gemini_model === "string" && b.gemini_model.trim()) {
      next.gemini_model = normalizeGeminiModel(b.gemini_model);
    }
    await saveSettings(next);
    res.json({ ok: true, settings: next, engine: await buildEngineReport() });
  })
);

app.get(
  "/api/engine",
  asyncRoute(async (_req, res) => {
    res.json(await buildEngineReport());
  })
);

app.post(
  "/api/engine/llama-server/start",
  asyncRoute(async (_req, res) => {
    const status = await startManagedLlamaServer(cachedSettings);
    res.json({ ok: status.online, status, engine: await buildEngineReport() });
  })
);

app.post(
  "/api/engine/llama-server/stop",
  asyncRoute(async (_req, res) => {
    const stopped = await stopManagedLlamaServer();
    res.json({ ok: true, ...stopped, engine: await buildEngineReport() });
  })
);

app.post(
  "/api/ai/test",
  asyncRoute(async (req, res) => {
    const requestedEngine = req.body?.engine === "local" ? "local" : req.body?.engine === "gemini" ? "gemini" : (cachedSettings.ai_engine === "local" ? "local" : "gemini");
    const requestedBackend = req.body?.local_backend === "cli" ? "cli" : req.body?.local_backend === "server" ? "server" : (cachedSettings.local_backend === "cli" ? "cli" : "server");
    const testSettings: Settings = {
      ...cachedSettings,
      ai_engine: requestedEngine,
      local_backend: requestedBackend,
      ...(typeof req.body?.gemini_model === "string" && req.body.gemini_model.trim()
        ? { gemini_model: normalizeGeminiModel(req.body.gemini_model) }
        : {}),
      ...(typeof req.body?.llama_server_url === "string" && req.body.llama_server_url.trim()
        ? { llama_server_url: normalizeLlamaServerUrl(req.body.llama_server_url) }
        : {}),
    };

    if (requestedEngine === "gemini") {
      const route = resolveRoleRoute("lead_writer", testSettings.gemini_model);
      const run = await runGeminiInteraction({
        model: route.model,
        thinkingLevel: "minimal",
        systemInstruction: "你是連線測試助理，請用繁體中文回覆一句 15 字內的短句。",
        input: "請回覆「連線成功」。",
      });
      return res.json({
        ok: true,
        engine: "gemini",
        model: run.model,
        latency_ms: run.latency_ms,
        reply: truncateChars(run.text.trim(), 80),
      });
    }

    if (requestedBackend === "server") {
      const run = await runLlamaServer(testSettings, {
        systemInstruction: "你是連線測試助理，請用繁體中文回覆一句 15 字內的短句。",
        prompt: "請回覆「常駐連線成功」。",
        nPredict: 32,
        temperature: 0.2,
      });
      recordStats({
        label: "連線測試",
        mode: "llama-server 常駐（KV Cache）",
        engine: "llama-server",
        model: run.model,
        duration_ms: run.latency_ms,
        eval_tokens: run.eval_tokens,
        prompt_tokens: run.prompt_tokens,
        eval_tokens_per_sec: run.eval_tokens_per_sec,
        prompt_tokens_per_sec: run.prompt_tokens_per_sec,
      });
      return res.json({
        ok: true,
        engine: "llama-server",
        model: run.model,
        latency_ms: run.latency_ms,
        eval_tokens_per_sec: run.eval_tokens_per_sec,
        reply: truncateChars(run.text.trim(), 80),
      });
    }

    const started = Date.now();
    const text = await runLlama(testSettings, "請回覆「CLI 連線成功」。", 32, 0.2, 2048);
    const latency_ms = Date.now() - started;
    return res.json({
      ok: true,
      engine: "llama-cli",
      model: testSettings.model_path ? path.basename(testSettings.model_path) : "llama-cli",
      latency_ms,
      reply: truncateChars(text.trim(), 80),
    });
  })
);

app.post(
  "/api/engine/benchmark",
  asyncRoute(async (_req, res) => {
    const engine = cachedSettings.ai_engine === "local" ? "local" : "gemini";
    if (engine === "gemini") {
      const route = resolveRoleRoute("lead_writer", cachedSettings.gemini_model);
      const run = await runGeminiInteraction({
        model: route.model,
        thinkingLevel: "minimal",
        systemInstruction: "你是效能基準測試助理，請用繁體中文回覆一句 20 字以內的短句。",
        input: "請測試輸出速度並回覆一句話。",
      });
      const outTokens = Math.max(12, Math.round(charsCount(run.text) * 1.4));
      const sec = Math.max(0.05, run.latency_ms / 1000);
      recordStats({
        label: "基準測試",
        mode: `Gemini 雲端（${run.model}）`,
        engine: "gemini",
        model: run.model,
        duration_ms: run.latency_ms,
        eval_tokens: outTokens,
        prompt_tokens: 40,
        eval_tokens_per_sec: Number((outTokens / sec).toFixed(1)),
        prompt_tokens_per_sec: Number((40 / sec).toFixed(1)),
      });
      return res.json({ ok: true, stats: lastBenchmarkStats });
    }
    const localBackend = cachedSettings.local_backend === "cli" ? "cli" : "server";
    if (localBackend === "server") {
      const run = await runLlamaServer(cachedSettings, {
        systemInstruction: "你是效能基準測試助理，請用繁體中文回覆一句 20 字以內的短句。",
        prompt: "請測試常駐推論速度並回覆一句話。",
        nPredict: 48,
        temperature: 0.2,
      });
      recordStats({
        label: "基準測試",
        mode: "llama-server 常駐（KV Cache）",
        engine: "llama-server",
        model: run.model,
        duration_ms: run.latency_ms,
        eval_tokens: run.eval_tokens,
        prompt_tokens: run.prompt_tokens,
        eval_tokens_per_sec: run.eval_tokens_per_sec,
        prompt_tokens_per_sec: run.prompt_tokens_per_sec,
      });
      return res.json({ ok: true, stats: lastBenchmarkStats });
    }
    const started = Date.now();
    const text = await runLlama(cachedSettings, "請回覆一句 15 字內的測試句。", 48, 0.2, 2048);
    const duration_ms = Date.now() - started;
    const sec = Math.max(0.05, duration_ms / 1000);
    const outTokens = Math.max(10, Math.round(charsCount(text) * 1.4));
    recordStats({
      label: "基準測試",
      mode: "llama-cli 單次啟動",
      engine: "llama-cli",
      model: cachedSettings.model_path ? path.basename(cachedSettings.model_path) : "llama-cli",
      duration_ms,
      eval_tokens: outTokens,
      prompt_tokens: 0,
      eval_tokens_per_sec: Number((outTokens / sec).toFixed(1)),
      prompt_tokens_per_sec: 0,
    });
    res.json({ ok: true, stats: lastBenchmarkStats });
  })
);

// Generate endpoint
app.post(
  "/api/generate",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const body = req.body || {};
    const team = await readTeam(ROOT);
    const skillId = typeof body.skill === "string" && body.skill ? body.skill : "chapter";
    let skill: string;
    if (["chapter", "outline", "dialogue", "review", "revision", "proofread"].includes(skillId)) {
      skill = skillInstruction(skillId);
    } else if (isCustomSkillId(skillId)) {
      skill = await fs.readFile(path.join(ROOT, "skills", skillId), "utf8");
    } else {
      throw ApiError.badRequest("指定的 Skill 不存在。");
    }
    const task = typeof body.task === "string" && body.task.trim() ? body.task.trim() : taskForSkill(skillId);
    const roleId = typeof body.role === "string" && body.role.trim() ? body.role.trim() : roleForSkill(skillId);
    const member = findMember(team, roleId) || memberOrDefault(team, "lead_writer");
    const permAliases: Record<string, string[]> = {
      draft: ["draft", "write_scene"],
      write_scene: ["write_scene", "draft"],
      dialogue: ["dialogue", "write_scene", "draft"],
      plot: ["plot", "plot_options"],
      plot_options: ["plot_options", "plot"],
      review: ["review", "recheck"],
      recheck: ["recheck", "review"],
    };
    const acceptedPerms = permAliases[task] || [task];
    if (!acceptedPerms.some((perm) => member.permissions.includes(perm))) {
      throw ApiError.badRequest(
        `權限不足：${member.name}（${member.department}・${member.title}）無權執行「${taskLabel(task)}」。`
      );
    }

    const chapterId = typeof body.chapter_id === "string" ? body.chapter_id.trim() : "";
    const outline = await readOutline(dir);
    const chOutline = chapterId ? outline.chapters[chapterId] : undefined;
    const volume = chOutline?.volume_id ? outline.volumes.find((v) => v.id === chOutline.volume_id) : null;
    const outlineText = chOutline ? outlineBlock(chOutline, volume) : "";

    let brief = String(body.brief || "").trim();
    let autoBrief = false;
    if (!brief) {
      if (chOutline?.chosen_option) {
        brief = `依已拍板走向「${chOutline.chosen_option.title}」推進：${chOutline.chosen_option.direction}`;
        autoBrief = true;
      } else if (outlineText) {
        brief = "依照本章三級大綱與待寫場景細綱 [ ] 依序推進劇情。";
        autoBrief = true;
      } else {
        throw ApiError.badRequest("請先輸入本次創作的故事構想，或先填寫本章三級大綱。");
      }
    }

    const safeContext = String(body.context || "");
    const targetLen = clamp(Number(body.length) || 1200, 200, 4000);
    const ctxSize = clamp(Number(body.ctx_size) || cachedSettings.ctx_size || 8192, 2048, 32768);
    const [bibleLimit, contextLimit, skillLimit] = promptBudget(ctxSize);
    const bible = await readBible(dir);
    const focused = focusBibleForContext(bible, `${body.title || ""}\n${brief}\n${outlineText}\n${safeContext}`, bibleLimit);
    const contextTrimmed = charSliceTail(cleanOutput(safeContext), contextLimit);
    const [langLabel, langRule] = languageSpec(body.language);
    const rating =
      body.rating === "r18"
        ? "R18（成人向，所有角色皆明確成年且彼此合意）"
        : "一般（不含露骨性描寫）";

    let prompt = `${langRule}\n[輸出語言]${langLabel}\n${roleBlock(member)}\n`;
    prompt += `[內容分級]${rating}\n[任務指示]\n${truncateChars(skill.trim(), skillLimit)}\n`;
    prompt += `[章節]${String(body.title || "").trim()}\n[階段]${String(body.stage || "撰寫")}\n[目標字數]約${targetLen}字\n`;
    prompt += `[故事聖經（聚焦注入）]\n${focused.text || "（尚未設定）"}\n`;
    if (outlineText) prompt += `[本章三級大綱／必須遵守]\n${outlineText}\n`;
    prompt += `[本次指示]\n${brief}\n[前文／草稿（僅供銜接，嚴禁重複輸出）]\n${contextTrimmed}\n`;
    prompt += "直接從前文之後續寫新內容，嚴禁重複前文或自身句子、不要解釋。\n[輸出]\n";

    const run = await runModel({
      roleId: member.id,
      systemInstruction: `${langRule}\n${roleBlock(member)}\n直接輸出內容，不要解釋、不要重複前文、不要輸出員工口頭禪。`,
      prompt,
      nPredict: clamp(Math.round(targetLen * 1.6), 256, 2048),
      temperature: clamp(Number(body.temperature ?? member.temperature ?? 0.8), 0.1, 1.5),
      ctxSize,
    });
    const scrubbed = scrubPersonaLeaks(run.text, team);
    const draft = stripRepeatedContext(scrubbed.text, safeContext);
    res.json({
      draft,
      meta: {
        engine: run.engine,
        model: run.model,
        thinking_level: run.thinking_level,
        latency_ms: run.latency_ms,
        language: langLabel,
        role: member.id,
        role_name: `${member.title}・${member.name}`,
        task,
        outline_injected: Boolean(outlineText),
        auto_brief: autoBrief,
        lore_keyword_mode: focused.mode,
        lore_focus: focused.focus,
        lore_omitted: focused.omitted,
        persona_leaks_removed: scrubbed.removed,
      },
    });
  })
);

// Obsidian Vault endpoints
app.post(
  "/api/vault",
  asyncRoute(async (req, res) => {
    const vaultPath = cleanWinPath(String(req.body?.path || ""));
    if (!vaultPath) throw ApiError.badRequest("請提供 Vault 路徑。");
    await saveSettings({ ...cachedSettings, vault_path: vaultPath });
    res.json({ ok: true, path: vaultPath });
  })
);

app.get(
  "/api/vault/notes",
  asyncRoute(async (_req, res) => {
    const vault = (cachedSettings.vault_path || "").trim();
    if (!vault) return res.json({ notes: [] });
    const entries = await fs.readdir(vault).catch(() => [] as string[]);
    res.json({ notes: entries.filter((f) => f.endsWith(".md")) });
  })
);

app.post(
  "/api/vault/import",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const vault = (cachedSettings.vault_path || "").trim();
    const note = path.basename(String(req.body?.note || ""));
    if (!vault || !note) throw ApiError.badRequest("請先設定 Vault 並選擇筆記。");
    const content = await fs.readFile(path.join(vault, note), "utf8");
    const title = note.replace(/\.md$/i, "");
    const id = `ch-${nowMillis()}`;
    const full = content.trimStart().startsWith("#") ? content : `# ${title}\n\n${content}`;
    await fs.writeFile(chapterFilePath(dir, id), full, "utf8");
    res.json({ id, title, content: full, words: countNonWs(full), updated: nowSeconds(), status: "draft" });
  })
);

app.post(
  "/api/vault/export",
  asyncRoute(async (req, res) => {
    const { dir } = await activeBookContext(ROOT);
    const vault = (cachedSettings.vault_path || "").trim();
    if (!vault) throw ApiError.badRequest("請先設定 Vault 路徑。");
    const chapterId = String(req.body?.chapter_id || "");
    const [title, body] = await loadChapterFile(dir, chapterId);
    const exportDir = path.join(vault, "Rust Writing Studio");
    await fs.mkdir(exportDir, { recursive: true });
    await fs.writeFile(path.join(exportDir, `${sanitizeSlugPart(title) || chapterId}.md`), `# ${title}\n\n${body}\n`, "utf8");
    res.json({ ok: true });
  })
);

// Skills endpoints
const BUILTIN_SKILLS = [
  { id: "chapter", name: "章節撰寫", description: "依故事聖經與三級大綱撰寫輕小說章節" },
  { id: "outline", name: "大綱規劃", description: "總編規劃目標、阻礙、轉折、代價與鉤子" },
  { id: "dialogue", name: "對話強化", description: "強化角色語氣差異與潛台詞" },
  { id: "review", name: "毒舌審稿", description: "列出具體問題與可執行修改建議" },
  { id: "revision", name: "局部修訂", description: "只修訂指定問題段落，保留其餘內容" },
  { id: "proofread", name: "繁中校對", description: "校對標點、錯字與重複句" },
];

async function listCustomSkills() {
  const skillsDir = path.join(ROOT, "skills");
  await fs.mkdir(skillsDir, { recursive: true });
  const entries = await fs.readdir(skillsDir, { withFileTypes: true }).catch(() => []);
  const out: Array<Record<string, unknown>> = [];
  for (const e of entries) {
    if (!e.isFile() || !e.name.endsWith(".md")) continue;
    const raw = await fs.readFile(path.join(skillsDir, e.name), "utf8");
    const meta = parseSkillMeta(raw);
    out.push({
      id: e.name,
      name: meta.name || e.name.replace(/\.md$/i, ""),
      description: meta.description || "",
      custom: true,
      installed: Boolean(meta.installed_from),
      installed_from: meta.installed_from || "",
    });
  }
  return out;
}

app.get(
  "/api/skills",
  asyncRoute(async (_req, res) => {
    res.json({ skills: BUILTIN_SKILLS, custom: await listCustomSkills() });
  })
);

app.post(
  "/api/skills",
  asyncRoute(async (req, res) => {
    const name = String(req.body?.name || "").trim();
    const content = String(req.body?.content || "").trim();
    if (!name || !content) throw ApiError.badRequest("請填寫 Skill 名稱與內容。");
    const filename = `${slug(name)}.md`;
    const skillsDir = path.join(ROOT, "skills");
    await fs.mkdir(skillsDir, { recursive: true });
    await fs.writeFile(path.join(skillsDir, filename), content, "utf8");
    res.json({ ok: true, id: filename });
  })
);

app.post(
  "/api/skills/install",
  asyncRoute(async (_req, res) => {
    const skillsDir = path.join(ROOT, "skills");
    await fs.mkdir(skillsDir, { recursive: true });
    const found: string[] = [];
    async function walk(cur: string, depth: number) {
      if (depth > 5) return;
      const entries = await fs.readdir(cur, { withFileTypes: true }).catch(() => []);
      for (const e of entries) {
        if (e.name.startsWith(".") || e.name.startsWith("_")) continue;
        const full = path.join(cur, e.name);
        if (e.isDirectory()) {
          if (["node_modules", "target", "dist"].includes(e.name)) continue;
          await walk(full, depth + 1);
        } else if (e.name === "SKILL.md") {
          found.push(full);
        }
      }
    }
    await walk(skillsDir, 0);
    let installed = 0;
    let skipped = 0;
    for (const file of found) {
      const rel = path.relative(skillsDir, file);
      const raw = await fs.readFile(file, "utf8");
      const meta = parseSkillMeta(raw);
      const destName = `${slug(meta.name || path.basename(path.dirname(file)))}.md`;
      const dest = path.join(skillsDir, destName);
      try {
        await fs.access(dest);
        skipped++;
      } catch {
        const body = raw.startsWith("---")
          ? raw.replace(/^---\r?\n/, `---\ninstalled_from: ${rel}\n`)
          : `---\nname: ${meta.name || path.basename(path.dirname(file))}\ninstalled_from: ${rel}\n---\n\n${raw}`;
        await fs.writeFile(dest, body, "utf8");
        installed++;
      }
    }
    res.json({ ok: true, scanned: found.length, installed, skipped, skills: await listCustomSkills() });
  })
);

// Error handler
app.use((err: unknown, _req: Request, res: Response, _next: NextFunction) => {
  if (err instanceof ApiError || err instanceof EngineHttpError) {
    return sendError(res, err.status, err.message);
  }
  const msg = err instanceof Error ? err.message : String(err);
  sendError(res, 500, msg || "伺服器發生未知錯誤。");
});

async function main() {
  await seedInitialWorkspaceIfEmpty(ROOT);
  cachedSettings = await readSettings(ROOT);
  const server = app.listen(PORT, HOST, () => {
    console.log(`紙鳶 Studio v0.3.0 running on http://${HOST}:${PORT}`);
  });
  const shutdown = () => {
    void stopManagedLlamaServer().finally(() => {
      server.close(() => process.exit(0));
    });
  };
  process.once("SIGTERM", shutdown);
  process.once("SIGINT", shutdown);
}

void main();
