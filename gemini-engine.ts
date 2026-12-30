import { GoogleGenAI } from "@google/genai";

export interface GenerateRequest {
  system?: string;
  prompt: string;
  temperature?: number;
  maxTokens?: number;
  model?: string;
  engine?: "gemini" | "local";
  llamaServerUrl?: string;
}

export interface GenerateResult {
  text: string;
  model: string;
  engine: "gemini" | "local";
  durationMs: number;
  promptTokens?: number;
  evalTokens?: number;
}

export interface GeminiStatus {
  configured: boolean;
  model: string;
  routing: Array<{ task: string; model: string; note: string }>;
}

export interface LlamaServerStatus {
  online: boolean;
  status: string;
  url: string;
  latency_ms: number;
  model: string;
  managed_pid: number | null;
}

const DEFAULT_GEMINI_MODEL = "gemini-2.5-flash";

function resolveGeminiModel(requested?: string): string {
  const raw = (requested || process.env.GEMINI_MODEL || DEFAULT_GEMINI_MODEL).trim();
  if (!raw || raw === "gemini-helium") return process.env.GEMINI_MODEL || DEFAULT_GEMINI_MODEL;
  return raw;
}

export function isGeminiConfigured(): boolean {
  return Boolean((process.env.GEMINI_API_KEY || "").trim());
}

export function getGeminiStatus(requestedModel?: string): GeminiStatus {
  const model = resolveGeminiModel(requestedModel);
  return {
    configured: isGeminiConfigured(),
    model,
    routing: [
      { task: "章節寫作 / 局部修訂", model, note: "主力長文生成" },
      { task: "大綱推演 / 鉤子審核", model, note: "結構規劃與企劃" },
      { task: "陪審團檢討 / 設定提取", model, note: "品管與一致檢查" },
    ],
  };
}

export async function generateWithGemini(req: GenerateRequest): Promise<GenerateResult> {
  const apiKey = (process.env.GEMINI_API_KEY || "").trim();
  if (!apiKey) {
    throw new Error("尚未設定 GEMINI_API_KEY 環境變數，請在環境變數設定後再試，或切換至本機 llama-server 引擎。");
  }
  const model = resolveGeminiModel(req.model);
  const started = Date.now();
  const ai = new GoogleGenAI({ apiKey });

  const response = await ai.models.generateContent({
    model,
    contents: req.prompt,
    config: {
      systemInstruction: req.system || undefined,
      temperature: typeof req.temperature === "number" ? Math.max(0, Math.min(2, req.temperature)) : 0.8,
      maxOutputTokens: typeof req.maxTokens === "number" && req.maxTokens > 0 ? Math.min(8192, req.maxTokens) : 2048,
    },
  });

  const text = (response.text || "").trim();
  const usage = response.usageMetadata;
  return {
    text,
    model,
    engine: "gemini",
    durationMs: Date.now() - started,
    promptTokens: usage?.promptTokenCount,
    evalTokens: usage?.candidatesTokenCount,
  };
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
    const body = await res.text().catch(() => "");
    throw new Error(`本機 llama-server 回應錯誤（${res.status}）：${body.slice(0, 180)}`);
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
}

export async function runAiGeneration(req: GenerateRequest): Promise<GenerateResult> {
  if (req.engine === "local") {
    return generateWithLlamaServer(req);
  }
  return generateWithGemini(req);
}

export async function testAiConnection(opts: {
  engine: "gemini" | "local";
  model?: string;
  llamaServerUrl?: string;
}): Promise<{ engine: string; model: string; latency_ms: number; reply: string }> {
  const result = await runAiGeneration({
    engine: opts.engine,
    model: opts.model,
    llamaServerUrl: opts.llamaServerUrl,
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
