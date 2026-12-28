import { GoogleGenAI } from "@google/genai";

export type ThinkingLevel = "minimal" | "low" | "medium" | "high";

export const ALLOWED_GEMINI_MODELS = ["gemini-helium", "gemini-3.5-flash-lite"] as const;
export type AllowedGeminiModel = (typeof ALLOWED_GEMINI_MODELS)[number];
export const DEFAULT_GEMINI_MODEL: AllowedGeminiModel = "gemini-helium";

export interface GeminiRoleRoute {
  role_id: string;
  department: string;
  title: string;
  model: AllowedGeminiModel;
  thinking_level: ThinkingLevel;
  purpose: string;
}

export interface GeminiRunOptions {
  model?: string;
  thinkingLevel?: ThinkingLevel;
  systemInstruction?: string;
  input: string;
  responseSchema?: Record<string, unknown>;
}

export interface GeminiRunResult {
  text: string;
  model: string;
  thinking_level: ThinkingLevel;
  latency_ms: number;
}

export class EngineHttpError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
}

export function isGeminiConfigured(): boolean {
  return Boolean(process.env.GEMINI_API_KEY && process.env.GEMINI_API_KEY.trim().length > 0);
}

let cachedClient: GoogleGenAI | null = null;
let cachedKey = "";

function getClient(): GoogleGenAI {
  const apiKey = (process.env.GEMINI_API_KEY || "").trim();
  if (!apiKey) {
    throw new EngineHttpError(
      400,
      "尚未偵測到伺服器端 Gemini API 金鑰。請在 AI Studio 的 Settings > Secrets 設定 GEMINI_API_KEY，或切換至本機 llama-server / GGUF 模型。"
    );
  }
  if (!cachedClient || cachedKey !== apiKey) {
    cachedKey = apiKey;
    cachedClient = new GoogleGenAI({
      apiKey,
      httpOptions: { headers: { "User-Agent": "aistudio-build" } },
    });
  }
  return cachedClient;
}

export function normalizeGeminiModel(value?: string | null): AllowedGeminiModel {
  const trimmed = (value || "").trim();
  if ((ALLOWED_GEMINI_MODELS as readonly string[]).includes(trimmed)) {
    return trimmed as AllowedGeminiModel;
  }
  return DEFAULT_GEMINI_MODEL;
}

export function getRoleRoutingTable(primaryModel?: string | null): GeminiRoleRoute[] {
  const primary = normalizeGeminiModel(primaryModel);
  return [
    {
      role_id: "chief_editor",
      department: "企劃部",
      title: "總編",
      model: primary,
      thinking_level: "medium",
      purpose: "卷綱／章綱規劃、鉤子審核與 3 條劇情走向推演（JSON 結構化）",
    },
    {
      role_id: "lead_writer",
      department: "創作部",
      title: "主筆",
      model: primary,
      thinking_level: "low",
      purpose: "場景撰寫與局部段落重寫（低延遲、流暢敘事節奏）",
    },
    {
      role_id: "harsh_editor",
      department: "品管部",
      title: "毒舌責編",
      model: primary,
      thinking_level: "high",
      purpose: "深度退修單審稿、陪審團審查與複核（高推理 + JSON Schema）",
    },
    {
      role_id: "lore_keeper",
      department: "資料部",
      title: "設定師",
      model: "gemini-3.5-flash-lite",
      thinking_level: "minimal",
      purpose: "快速提取新設定並附原文依據（低成本 + JSON Schema）",
    },
  ];
}

export function resolveRoleRoute(roleId: string, primaryModel?: string | null): {
  model: AllowedGeminiModel;
  thinkingLevel: ThinkingLevel;
} {
  const table = getRoleRoutingTable(primaryModel);
  const found = table.find((r) => r.role_id === roleId);
  if (found) {
    return { model: found.model, thinkingLevel: found.thinking_level };
  }
  if (roleId.startsWith("reviewer") || roleId.startsWith("reader")) {
    return { model: normalizeGeminiModel(primaryModel), thinkingLevel: "medium" };
  }
  return { model: normalizeGeminiModel(primaryModel), thinkingLevel: "low" };
}

export const PLOT_OPTIONS_SCHEMA: Record<string, unknown> = {
  type: "array",
  items: {
    type: "object",
    properties: {
      title: { type: "string" },
      direction: { type: "string" },
      conflict: { type: "string" },
      hook: { type: "string" },
    },
    required: ["title", "direction", "conflict", "hook"],
  },
};

export const REVIEW_RECORD_SCHEMA: Record<string, unknown> = {
  type: "object",
  properties: {
    verdict: { type: "string", enum: ["revise", "pass"] },
    score: { type: "integer" },
    summary: { type: "string" },
    tickets: {
      type: "array",
      items: {
        type: "object",
        properties: {
          type: { type: "string" },
          severity: { type: "string", enum: ["high", "medium", "low"] },
          location: { type: "string" },
          quote: { type: "string" },
          issue: { type: "string" },
          instruction: { type: "string" },
        },
        required: ["type", "severity", "location", "quote", "issue", "instruction"],
      },
    },
  },
  required: ["verdict", "score", "summary", "tickets"],
};

export const LORE_EXTRACT_SCHEMA: Record<string, unknown> = {
  type: "object",
  properties: {
    summary: { type: "string" },
    entries: {
      type: "array",
      items: {
        type: "object",
        properties: {
          category: { type: "string" },
          name: { type: "string" },
          fact: { type: "string" },
          evidence: { type: "string" },
        },
        required: ["category", "name", "fact", "evidence"],
      },
    },
  },
  required: ["summary", "entries"],
};

function isRetryableError(err: unknown): boolean {
  const status =
    typeof err === "object" && err !== null && "status" in err && typeof err.status === "number"
      ? err.status
      : 0;
  if (status >= 500 && status <= 599) return true;
  const msg = err instanceof Error ? err.message : String(err);
  return /ECONNRESET|ETIMEDOUT|fetch failed|network|temporarily unavailable/i.test(msg);
}

function mapGeminiError(err: unknown): EngineHttpError {
  if (err instanceof EngineHttpError) return err;
  const msg = err instanceof Error ? err.message : String(err);
  if (/API_KEY_INVALID|403|permission denied|unauthenticated/i.test(msg)) {
    return new EngineHttpError(
      403,
      "Gemini API 金鑰無效或權限不足。請檢查 AI Studio Settings > Secrets 中的 GEMINI_API_KEY。"
    );
  }
  if (/RESOURCE_EXHAUSTED|429|quota|rate limit/i.test(msg)) {
    return new EngineHttpError(429, "Gemini API 目前請求配額已滿或超過速率限制，請稍後再試。");
  }
  if (/NOT_FOUND|404/i.test(msg)) {
    return new EngineHttpError(404, "指定的 Gemini 模型無法使用，請切換回 gemini-helium 或 gemini-3.5-flash-lite。");
  }
  return new EngineHttpError(502, `Gemini 引擎呼叫失敗：${msg.slice(0, 240)}`);
}

export async function runGeminiInteraction(options: GeminiRunOptions): Promise<GeminiRunResult> {
  const ai = getClient();
  const model = normalizeGeminiModel(options.model);
  const thinkingLevel: ThinkingLevel = options.thinkingLevel || "low";
  const started = Date.now();

  const params: Record<string, unknown> = {
    model,
    input: options.input,
    store: false,
    stream: false,
    generation_config: { thinking_level: thinkingLevel },
  };
  if (options.systemInstruction && options.systemInstruction.trim()) {
    params.system_instruction = options.systemInstruction.trim();
  }
  if (options.responseSchema) {
    params.response_format = {
      type: "text",
      mime_type: "application/json",
      schema: options.responseSchema,
    };
  }

  let lastErr: unknown;
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      const interaction = await ai.interactions.create(
        params as Parameters<typeof ai.interactions.create>[0]
      );
      const rawText =
        "output_text" in interaction && typeof interaction.output_text === "string"
          ? interaction.output_text
          : "";
      const text = rawText.trim();
      if (!text) {
        throw new EngineHttpError(400, "Gemini 引擎沒有回傳文字內容，請稍後再試或調整指令。");
      }
      return {
        text,
        model,
        thinking_level: thinkingLevel,
        latency_ms: Date.now() - started,
      };
    } catch (err) {
      if (err instanceof EngineHttpError) throw err;
      lastErr = err;
      if (attempt < 2 && isRetryableError(err)) {
        await new Promise((r) => setTimeout(r, 400 * Math.pow(2, attempt)));
        continue;
      }
      break;
    }
  }
  throw mapGeminiError(lastErr);
}
