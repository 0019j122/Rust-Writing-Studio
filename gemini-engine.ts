import { GoogleGenAI } from "@google/genai";
import { ApiError } from "./studio.ts";
import type { Settings } from "./studio.ts";

export type ThinkingLevel = "minimal" | "low" | "medium" | "high";

export const ALLOWED_GEMINI_MODELS = ["gemini-helium", "gemini-3.5-flash-lite"] as const;
export type AllowedGeminiModel = (typeof ALLOWED_GEMINI_MODELS)[number];
export const DEFAULT_GEMINI_MODEL: AllowedGeminiModel = "gemini-helium";

export interface RoleRoute {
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

export function isGeminiConfigured(): boolean {
  return Boolean(process.env.GEMINI_API_KEY && process.env.GEMINI_API_KEY.trim().length > 0);
}

let cachedClient: GoogleGenAI | null = null;
let cachedKey = "";

function getClient(): GoogleGenAI {
  const apiKey = (process.env.GEMINI_API_KEY || "").trim();
  if (!apiKey) {
    throw ApiError.badRequest(
      "尚未偵測到伺服器端 Gemini API 金鑰。請在 AI Studio 的 Settings > Secrets 確認已設定 GEMINI_API_KEY，或切換至「本機 GGUF」引擎模式。"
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

/**
 * 部門級 AI 引擎路由：依職務分工配置模型與推理深度，取代「單一 4B 模型換皮」。
 */
export function getRoleRoutingTable(settings: Settings): RoleRoute[] {
  const primary = normalizeGeminiModel(settings.gemini_model);
  return [
    {
      role_id: "chief_editor",
      department: "企劃部",
      title: "總編",
      model: primary,
      thinking_level: "medium",
      purpose: "卷綱／章綱規劃、商業爽點與 3 條劇情走向推演（JSON 結構化）",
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
      purpose: "深度退修單審稿、連續性查核與複核（高推理 + JSON Schema）",
    },
    {
      role_id: "lore_keeper",
      department: "資料部",
      title: "設定師",
      model: "gemini-3.5-flash-lite",
      thinking_level: "minimal",
      purpose: "快速提取新設定並附原文依據（低成本 + 嚴格 JSON Schema）",
    },
  ];
}

export function resolveRoleRoute(roleId: string, settings: Settings): {
  model: AllowedGeminiModel;
  thinkingLevel: ThinkingLevel;
} {
  const table = getRoleRoutingTable(settings);
  const found = table.find((r) => r.role_id === roleId);
  if (found) {
    return { model: found.model, thinkingLevel: found.thinking_level };
  }
  return {
    model: normalizeGeminiModel(settings.gemini_model),
    thinkingLevel: "low",
  };
}

export function getAiStatus(settings: Settings) {
  const engine: "gemini" | "local" = settings.ai_engine === "local" ? "local" : "gemini";
  const model = normalizeGeminiModel(settings.gemini_model);
  const configured = isGeminiConfigured();
  return {
    engine,
    configured,
    model,
    ready: engine === "gemini" ? configured : Boolean(settings.model_path),
    available_models: [
      { id: "gemini-helium", label: "Gemini Helium（均衡高速，推薦）" },
      { id: "gemini-3.5-flash-lite", label: "Gemini 3.5 Flash Lite（極速低成本）" },
    ],
    routing: getRoleRoutingTable(settings),
  };
}

export const PLOT_OPTIONS_SCHEMA: Record<string, unknown> = {
  type: "array",
  items: {
    type: "object",
    properties: {
      title: { type: "string", description: "8字內標題" },
      direction: { type: "string", description: "40字內下一幕走向" },
      conflict: { type: "string", description: "20字內衝突與代價" },
      hook: { type: "string", description: "20字內留下的章尾鉤子" },
    },
    required: ["title", "direction", "conflict", "hook"],
  },
};

export const REVIEW_RECORD_SCHEMA: Record<string, unknown> = {
  type: "object",
  properties: {
    verdict: { type: "string", enum: ["revise", "pass"] },
    score: { type: "integer" },
    summary: { type: "string", description: "30字內總評" },
    tickets: {
      type: "array",
      items: {
        type: "object",
        properties: {
          type: { type: "string", description: "節奏／設定衝突／角色OOC／因果／鉤子／文筆／錯字／資訊量" },
          severity: { type: "string", enum: ["high", "medium", "low"] },
          location: { type: "string", description: "第N段、開頭或結尾" },
          quote: { type: "string", description: "正文中真實存在的原文短句" },
          issue: { type: "string", description: "具體缺點說明" },
          instruction: { type: "string", description: "可直接執行的修改指令" },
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
    summary: { type: "string", description: "30字內摘要" },
    entries: {
      type: "array",
      items: {
        type: "object",
        properties: {
          category: { type: "string", description: "人物／道具／地點／時間線／規則／伏筆" },
          name: { type: "string" },
          fact: { type: "string", description: "30字內對後續有約束力的新事實" },
          evidence: { type: "string", description: "原文短引用" },
        },
        required: ["category", "name", "fact", "evidence"],
      },
    },
  },
  required: ["summary", "entries"],
};

function mapGeminiError(err: unknown): ApiError {
  if (err instanceof ApiError) return err;
  const raw = err instanceof Error ? err.message : String(err);
  const status =
    typeof err === "object" && err !== null && "status" in err && typeof err.status === "number"
      ? err.status
      : 0;
  if (status === 403 || raw.includes("PERMISSION_DENIED") || raw.includes("API_KEY_INVALID")) {
    return ApiError.badRequest(
      "Gemini API 金鑰驗證失敗（403 / 無效金鑰）。請至 Settings > Secrets 檢查 GEMINI_API_KEY 設定。"
    );
  }
  if (status === 429 || raw.includes("RESOURCE_EXHAUSTED")) {
    return ApiError.badRequest(
      "Gemini API 呼叫配額暫時耗盡（429）。請稍候再試，或至 Settings > Secrets 升級為啟用帳單的 API 金鑰。"
    );
  }
  if (status === 404 || raw.includes("NOT_FOUND")) {
    return ApiError.badRequest(`找不到指定的 Gemini 模型：${raw}`);
  }
  return ApiError.badRequest(`Gemini 引擎呼叫失敗：${raw}`);
}

function isRetryableError(err: unknown): boolean {
  const status =
    typeof err === "object" && err !== null && "status" in err && typeof err.status === "number"
      ? err.status
      : 0;
  if (status >= 500 && status <= 599) return true;
  const msg = err instanceof Error ? err.message : String(err);
  return /ECONNRESET|ETIMEDOUT|fetch failed|network|temporarily unavailable/i.test(msg);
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
        throw ApiError.badRequest("Gemini 引擎沒有回傳文字內容，請稍後再試或調整指令。");
      }
      return {
        text,
        model,
        thinking_level: thinkingLevel,
        latency_ms: Date.now() - started,
      };
    } catch (err) {
      if (err instanceof ApiError) throw err;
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
