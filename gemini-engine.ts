import { GoogleGenAI } from "@google/genai";

export type EngineKind = "gemini" | "external" | "local";

export interface GenerateRequest {
  system?: string;
  prompt: string;
  temperature?: number;
  maxTokens?: number;
  model?: string;
  engine?: EngineKind;
  llamaServerUrl?: string;
  externalBaseUrl?: string;
  externalModel?: string;
}

export interface GenerateResult {
  text: string;
  model: string;
  engine: EngineKind;
  durationMs: number;
  promptTokens?: number;
  evalTokens?: number;
}

export interface GeminiStatus {
  configured: boolean;
  model: string;
  routing: Array<{ department: string; title: string; model: string; thinking_level: string }>;
}

export interface ExternalApiStatus {
  enabled: boolean;
  configured: boolean;
  has_key: boolean;
  key_hint: string;
  base_url: string;
  model: string;
  host: string;
}

export interface LlamaServerStatus {
  online: boolean;
  status: string;
  url: string;
  latency_ms: number;
  model: string;
  managed_pid: number | null;
}

const DEFAULT_GEMINI_MODEL = "gemini-helium";

function resolveGeminiModel(requested?: string): string {
  const raw = (requested || process.env.GEMINI_MODEL || DEFAULT_GEMINI_MODEL).trim();
  return raw || DEFAULT_GEMINI_MODEL;
}

export function formatAiError(err: unknown, engine: EngineKind = "gemini"): string {
  const errObj = err && typeof err === "object" ? (err as { message?: unknown; body?: unknown; statusCode?: unknown; status?: unknown }) : null;
  const rawMessage = err instanceof Error ? err.message : String(err || "未知錯誤");
  const rawBody = typeof errObj?.body === "string" ? errObj.body : "";
  const statusCode = Number(errObj?.statusCode || errObj?.status || 0);
  const combined = `${rawMessage}\n${rawBody}`.toLowerCase();

  if (
    combined.includes("api_key_invalid") ||
    combined.includes("api key not valid") ||
    combined.includes("invalid_api_key") ||
    (engine === "gemini" && (statusCode === 400 || rawMessage.startsWith("400 ")) && combined.includes("api error occurred"))
  ) {
    return engine === "external"
      ? "外部 API 金鑰（OPENAI_API_KEY）無效，請確認 AI Studio「Settings > Secrets」中的金鑰是否正確。"
      : "Gemini 連線被拒絕（400）：請確認 AI Studio「Settings > Secrets」中的 GEMINI_API_KEY 是否有效，或切換主力模型（如 gemini-helium / gemini-3.5-flash-lite）後再試。";
  }
  if (statusCode === 401 || combined.includes("401") || combined.includes("unauthenticated") || combined.includes("unauthorized")) {
    return engine === "external"
      ? "外部 API 驗證失敗（401），請確認「Settings > Secrets」中的 OPENAI_API_KEY。"
      : "Gemini API 驗證失敗（401），請確認「Settings > Secrets」中的 GEMINI_API_KEY。";
  }
  if (statusCode === 403 || combined.includes("403") || combined.includes("permission_denied") || combined.includes("forbidden")) {
    return engine === "external"
      ? "外部 API 拒絕存取（403），請確認金鑰權限與帳戶額度。"
      : "Gemini API 拒絕存取（403），請確認 GEMINI_API_KEY 權限或專案設定。";
  }
  if (statusCode === 404 || combined.includes("404") || combined.includes("not_found") || combined.includes("not found")) {
    return engine === "external"
      ? "找不到指定的外部 API 端點或模型（404），請檢查 Base URL 與模型名稱。"
      : "找不到指定的 Gemini 模型或端點（404），請切換主力模型（如 gemini-helium 或 gemini-3.5-flash-lite）後再試。";
  }
  if (statusCode === 429 || combined.includes("429") || combined.includes("resource_exhausted") || combined.includes("quota") || combined.includes("rate limit")) {
    return "API 呼叫頻率或額度已達上限（429），請稍後再試或切換至其他模型／引擎。";
  }
  if (combined.includes("abort") || combined.includes("timeout") || combined.includes("timed out")) {
    return "連線逾時，請檢查網路狀態或確認模型服務是否正常回應。";
  }
  if (combined.includes("fetch failed") || combined.includes("econnrefused") || combined.includes("enotfound")) {
    return engine === "local"
      ? "無法連線至本機 llama-server，請確認位址與服務是否已啟動。"
      : "無法連線至外部 AI 服務端點，請檢查 Base URL 或網路狀態。";
  }

  // Try extracting clean message from JSON API error payloads
  for (const candidate of [rawBody, rawMessage]) {
    const trimmed = candidate.trim();
    if (trimmed.startsWith("{")) {
      try {
        const parsed = JSON.parse(trimmed) as { error?: { message?: string; code?: number } };
        const msg = parsed?.error?.message;
        if (msg) {
          const code = parsed?.error?.code ? `（${parsed.error.code}）` : "";
          return `AI 服務回應錯誤${code}：${msg}`;
        }
      } catch {
        // fall through
      }
    }
  }
  return rawMessage.length > 260 ? `${rawMessage.slice(0, 260)}…` : rawMessage;
}

export function isGeminiConfigured(): boolean {
  return Boolean((process.env.GEMINI_API_KEY || "").trim());
}

export function getExternalApiKey(): string {
  return (process.env.OPENAI_API_KEY || "").trim();
}

export function maskApiKey(raw: string): string {
  const key = raw.trim();
  if (!key) return "";
  if (key.length <= 8) return "••••••••";
  return `${key.slice(0, 3)}…${key.slice(-4)}`;
}

function isBlockedHostnameOrIp(hostname: string): boolean {
  const h = hostname.trim().toLowerCase().replace(/^\[|\]$/g, "");
  if (!h) return true;
  if (
    h === "localhost" ||
    h === "0.0.0.0" ||
    h === "::1" ||
    h.endsWith(".localhost") ||
    h.endsWith(".local") ||
    h === "metadata.google.internal" ||
    h === "metadata"
  ) {
    return true;
  }
  const ipv4 = h.match(/^(\d{1,3})\.(\d{1,3})\.(\d{1,3})\.(\d{1,3})$/);
  if (ipv4) {
    const [a, b] = [Number(ipv4[1]), Number(ipv4[2])];
    if (a === 10 || a === 127 || a === 0) return true;
    if (a === 169 && b === 254) return true;
    if (a === 172 && b >= 16 && b <= 31) return true;
    if (a === 192 && b === 168) return true;
    if (a === 100 && b >= 64 && b <= 127) return true;
  }
  if (h.startsWith("fc") || h.startsWith("fd") || h.startsWith("fe80")) return true;
  return false;
}

export function validateExternalBaseUrl(raw: string): string {
  const trimmed = String(raw || "").trim();
  if (!trimmed) {
    throw new Error("請輸入外部 API Base URL（例如 https://api.openai.com/v1）。");
  }
  if (trimmed.length > 500 || /[\s\u0000-\u001f]/.test(trimmed)) {
    throw new Error("API Base URL 格式無效或包含空白字元。");
  }
  let parsed: URL;
  try {
    parsed = new URL(trimmed);
  } catch {
    throw new Error("API Base URL 格式不正確，需以 https:// 開頭。");
  }
  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
    throw new Error("API Base URL 僅接受 http:// 或 https://。");
  }
  if (parsed.username || parsed.password) {
    throw new Error("請勿將帳號密碼寫入 API Base URL。");
  }
  if (parsed.search || parsed.hash) {
    throw new Error("API Base URL 不可包含查詢字串或 # 片段。");
  }
  if (isBlockedHostnameOrIp(parsed.hostname)) {
    throw new Error("基於安全考量，外部 API 代理不允許連線至本機或內網位址。");
  }
  return trimmed.replace(/\/+$/, "");
}

export function getExternalApiStatus(opts: { enabled?: boolean; base_url?: string; model?: string }): ExternalApiStatus {
  const key = getExternalApiKey();
  const baseUrl = String(opts.base_url || process.env.OPENAI_API_BASE_URL || "").trim().replace(/\/+$/, "");
  const model = String(opts.model || process.env.OPENAI_API_MODEL || "").trim();
  let host = "";
  try {
    if (baseUrl) host = new URL(baseUrl).host;
  } catch {
    host = "";
  }
  return {
    enabled: Boolean(opts.enabled),
    configured: Boolean(baseUrl && model && key),
    has_key: Boolean(key),
    key_hint: maskApiKey(key),
    base_url: baseUrl,
    model,
    host,
  };
}

export function getGeminiStatus(requestedModel?: string): GeminiStatus {
  const model = resolveGeminiModel(requestedModel);
  return {
    configured: isGeminiConfigured(),
    model,
    routing: [
      { department: "企劃部", title: "總編", model, thinking_level: "high" },
      { department: "創作部", title: "主筆", model, thinking_level: "medium" },
      { department: "資料部", title: "設定師", model, thinking_level: "low" },
      { department: "品管部", title: "責編", model, thinking_level: "high" },
    ],
  };
}

function chatEndpoint(baseUrl: string): string {
  return baseUrl.toLowerCase().endsWith("/chat/completions") ? baseUrl : `${baseUrl}/chat/completions`;
}

function modelsEndpoint(baseUrl: string): string {
  const clean = baseUrl.replace(/\/chat\/completions\/?$/i, "").replace(/\/+$/, "");
  return `${clean}/models`;
}

export async function fetchExternalModels(baseUrl: string): Promise<string[]> {
  const validBase = validateExternalBaseUrl(baseUrl);
  const key = getExternalApiKey();
  if (!key) {
    throw new Error("尚未在伺服器環境變數設定 OPENAI_API_KEY。");
  }
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 15000);
  try {
    const res = await fetch(modelsEndpoint(validBase), {
      method: "GET",
      headers: { Authorization: `Bearer ${key}` },
      redirect: "error",
      signal: controller.signal,
    });
    if (!res.ok) {
      throw new Error(`外部 API 回傳錯誤（${res.status}），請確認 Base URL 與環境金鑰。`);
    }
    const data = (await res.json()) as { data?: Array<{ id?: string }> };
    return (data.data || [])
      .map((item) => String(item?.id || "").trim())
      .filter(Boolean)
      .slice(0, 200);
  } catch (err) {
    throw new Error(formatAiError(err, "external"));
  } finally {
    clearTimeout(timer);
  }
}

export async function generateWithExternalApi(req: GenerateRequest): Promise<GenerateResult> {
  const validBase = validateExternalBaseUrl(req.externalBaseUrl || process.env.OPENAI_API_BASE_URL || "");
  const model = String(req.externalModel || process.env.OPENAI_API_MODEL || "").trim();
  if (!model) {
    throw new Error("請先指定外部 API 模型名稱（例如 gpt-4o-mini、deepseek-chat）。");
  }
  const key = getExternalApiKey();
  if (!key) {
    throw new Error("尚未在伺服器環境變數設定 OPENAI_API_KEY，請設定後再試。");
  }
  const started = Date.now();
  const messages: Array<{ role: string; content: string }> = [];
  if (req.system) messages.push({ role: "system", content: req.system });
  messages.push({ role: "user", content: req.prompt });

  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), 120000);
  try {
    const res = await fetch(chatEndpoint(validBase), {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Authorization: `Bearer ${key}`,
      },
      redirect: "error",
      body: JSON.stringify({
        model,
        messages,
        temperature: typeof req.temperature === "number" ? Math.max(0, Math.min(2, req.temperature)) : 0.8,
        max_tokens: typeof req.maxTokens === "number" && req.maxTokens > 0 ? Math.min(8192, req.maxTokens) : 2048,
        stream: false,
      }),
      signal: controller.signal,
    });
    if (!res.ok) {
      throw new Error(`外部 API 回應錯誤（${res.status}），請確認端點、模型名稱與 OPENAI_API_KEY。`);
    }
    const data = (await res.json()) as {
      choices?: Array<{ message?: { content?: string }; text?: string }>;
      usage?: { prompt_tokens?: number; completion_tokens?: number };
      model?: string;
    };
    const text = String(data.choices?.[0]?.message?.content ?? data.choices?.[0]?.text ?? "").trim();
    if (!text) {
      throw new Error("外部 API 未回傳有效文字內容。");
    }
    return {
      text,
      model: data.model || model,
      engine: "external",
      durationMs: Date.now() - started,
      promptTokens: data.usage?.prompt_tokens,
      evalTokens: data.usage?.completion_tokens,
    };
  } catch (err) {
    throw new Error(formatAiError(err, "external"));
  } finally {
    clearTimeout(timer);
  }
}

export async function generateWithGemini(req: GenerateRequest): Promise<GenerateResult> {
  const apiKey = (process.env.GEMINI_API_KEY || "").trim();
  if (!apiKey) {
    throw new Error("尚未偵測到 GEMINI_API_KEY，請在 AI Studio 的「Settings > Secrets」設定後再試，或切換至外部相容 API／本機引擎。");
  }
  const model = resolveGeminiModel(req.model);
  const started = Date.now();
  const ai = new GoogleGenAI({
    apiKey,
    httpOptions: { headers: { "User-Agent": "aistudio-build" } },
  });

  try {
    const interaction = await ai.interactions.create({
      model,
      input: req.prompt,
      system_instruction: req.system || undefined,
      store: false,
      generation_config: {
        temperature: typeof req.temperature === "number" ? Math.max(0, Math.min(2, req.temperature)) : 0.8,
        max_output_tokens: typeof req.maxTokens === "number" && req.maxTokens > 0 ? Math.min(8192, req.maxTokens) : 2048,
      },
    });

    const text = String(interaction.output_text ?? "").trim();
    const usage = interaction.usage as
      | { total_input_tokens?: number; total_output_tokens?: number }
      | undefined;
    return {
      text,
      model,
      engine: "gemini",
      durationMs: Date.now() - started,
      promptTokens: usage?.total_input_tokens,
      evalTokens: usage?.total_output_tokens,
    };
  } catch (err) {
    throw new Error(formatAiError(err, "gemini"));
  }
}

export async function checkLlamaServer(url: string): Promise<LlamaServerStatus> {
  const base = (url || process.env.LLAMA_SERVER_URL || "http://127.0.0.1:8080").replace(/\/+$/, "");
  const started = Date.now();
  try {
    const controller = new AbortController();
    const timer = setTimeout(() => controller.abort(), 1500);
    const res = await fetch(`${base}/health`, { signal: controller.signal });
    clearTimeout(timer);
    if (!res.ok) {
      return { online: false, status: `http_${res.status}`, url: base, latency_ms: Date.now() - started, model: "", managed_pid: null };
    }
    return { online: true, status: "ok", url: base, latency_ms: Date.now() - started, model: "llama-server", managed_pid: null };
  } catch {
    return { online: false, status: "offline", url: base, latency_ms: 0, model: "", managed_pid: null };
  }
}

export async function generateWithLlamaServer(req: GenerateRequest): Promise<GenerateResult> {
  const base = (req.llamaServerUrl || process.env.LLAMA_SERVER_URL || "http://127.0.0.1:8080").replace(/\/+$/, "");
  const started = Date.now();
  const messages: Array<{ role: string; content: string }> = [];
  if (req.system) messages.push({ role: "system", content: req.system });
  messages.push({ role: "user", content: req.prompt });

  try {
    const res = await fetch(`${base}/v1/chat/completions`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({
        messages,
        temperature: typeof req.temperature === "number" ? req.temperature : 0.8,
        max_tokens: typeof req.maxTokens === "number" && req.maxTokens > 0 ? req.maxTokens : 2048,
        stream: false,
      }),
    });
    if (!res.ok) {
      throw new Error(`本機 llama-server 回應錯誤（${res.status}）。`);
    }
    const data = (await res.json()) as {
      choices?: Array<{ message?: { content?: string } }>;
      usage?: { prompt_tokens?: number; completion_tokens?: number };
      model?: string;
    };
    const text = (data.choices?.[0]?.message?.content || "").trim();
    return {
      text,
      model: data.model || "llama-server",
      engine: "local",
      durationMs: Date.now() - started,
      promptTokens: data.usage?.prompt_tokens,
      evalTokens: data.usage?.completion_tokens,
    };
  } catch (err) {
    throw new Error(formatAiError(err, "local"));
  }
}

export async function runAiGeneration(req: GenerateRequest): Promise<GenerateResult> {
  if (req.engine === "local") return generateWithLlamaServer(req);
  if (req.engine === "external") return generateWithExternalApi(req);
  return generateWithGemini(req);
}

export async function testAiConnection(opts: {
  engine: EngineKind;
  model?: string;
  llamaServerUrl?: string;
  externalBaseUrl?: string;
  externalModel?: string;
}): Promise<{ engine: string; model: string; latency_ms: number; reply: string }> {
  const result = await runAiGeneration({
    engine: opts.engine,
    model: opts.model,
    llamaServerUrl: opts.llamaServerUrl,
    externalBaseUrl: opts.externalBaseUrl,
    externalModel: opts.externalModel,
    system: "你是一個連線測試助手，請只回覆「連線成功」。",
    prompt: "請回覆連線成功",
    temperature: 0,
    maxTokens: 32,
  });
  return {
    engine: opts.engine,
    model: result.model,
    latency_ms: result.durationMs,
    reply: result.text || "連線成功",
  };
}
