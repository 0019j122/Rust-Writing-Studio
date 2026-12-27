import { promises as fs } from "node:fs";
import path from "node:path";

export const PERMISSIONS = [
  "outline",
  "plot_options",
  "hook_review",
  "write_scene",
  "revise",
  "review",
  "recheck",
  "proofread",
  "lore",
] as const;

export type Permission = (typeof PERMISSIONS)[number];

export interface TeamMember {
  id: string;
  name: string;
  title: string;
  department: string;
  group: string;
  focus: string;
  personality: string;
  voice: string;
  quirks: string;
  taboo: string;
  system_prompt: string;
  checklist: string[];
  permissions: string[];
  temperature: number;
  core: boolean;
}

export interface Settings {
  ai_engine?: "gemini" | "local" | null;
  gemini_model?: string | null;
  model_path?: string | null;
  vault_path?: string | null;
  llama_cli_path?: string | null;
  gpu_layers?: number | null;
  ctx_size?: number | null;
  temperature?: number | null;
  repeat_penalty?: number | null;
  top_p?: number | null;
  context_previous_chapters?: number | null;
}

export interface ChapterMetaEntry {
  status?: string;
  order?: number;
}

export interface Chapter {
  id: string;
  title: string;
  content: string;
  words: number;
  updated: number | null;
  status: string;
  order: number | null;
}

export interface Volume {
  id: string;
  title: string;
  summary: string;
  goal: string;
  mid: string;
  climax: string;
  hook: string;
  order: number;
}

export interface Beat {
  id: string;
  text: string;
  done: boolean;
}

export interface PlotOption {
  id: string;
  title: string;
  direction: string;
  conflict: string;
  hook: string;
}

export interface ChapterOutline {
  volume_id: string;
  goal: string;
  obstacle: string;
  turn: string;
  cost: string;
  hook: string;
  beats: Beat[];
  chosen_option: PlotOption | null;
  hook_review: string;
}

export interface PlotOptions {
  created: number;
  options: PlotOption[];
  raw: string;
}

export interface OutlineData {
  volumes: Volume[];
  chapters: Record<string, ChapterOutline>;
  options: Record<string, PlotOptions>;
}

export interface Ticket {
  id: number;
  kind: string;
  severity: string;
  location: string;
  quote: string;
  issue: string;
  instruction: string;
}

export interface ReviewRecord {
  id: string;
  chapter_id: string;
  chapter_title: string;
  created: number;
  round: number;
  verdict: string;
  score: number;
  summary: string;
  tickets: Ticket[];
  resolved_ids: number[];
  raw: string;
}

export interface ReviewsData {
  latest: Record<string, ReviewRecord>;
  history: ReviewRecord[];
}

export interface LoreEntry {
  category: string;
  name: string;
  fact: string;
  evidence: string;
}

export interface LoreSuggestion {
  id: string;
  chapter_id: string;
  chapter_title: string;
  created: number;
  status: string;
  summary: string;
  entries: LoreEntry[];
  raw: string;
}

export interface LoreData {
  suggestions: LoreSuggestion[];
}

export interface Foreshadow {
  id: string;
  title: string;
  planted_chapter: string;
  planted_chapter_id: string;
  note: string;
  status: string;
  payoff_chapter: string;
  created: number;
  updated: number;
}

export interface TrackerCharacter {
  id: string;
  name: string;
  role: string;
  status: string;
  affection: number;
  notes: string;
  updated: number;
}

export interface DailyStat {
  words: number;
  saved: number;
}

export interface Tracker {
  daily_goal: number;
  book_goal: number;
  foreshadowing: Foreshadow[];
  characters: TrackerCharacter[];
  daily: Record<string, DailyStat>;
}

export class ApiError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
  static badRequest(message: string): ApiError {
    return new ApiError(400, message);
  }
  static internal(error: unknown): ApiError {
    const message = error instanceof Error ? error.message : String(error);
    return new ApiError(500, message);
  }
}

export function defaultTeam(): TeamMember[] {
  return [
    {
      id: "chief_editor",
      name: "霧島蒼",
      title: "總編",
      department: "企劃部",
      group: "企劃部",
      focus: "卷綱、章綱、商業爽點與章尾鉤子審核；只企劃與審核，不寫正文。",
      personality: "冷靜、毒舌、結果導向的商業編輯，對拖戲零容忍。",
      voice: "簡報式短句，先講結論再給理由，常說「先講結論」「讀者為什麼要翻頁？」。",
      quirks: "思考時用筆尾輕敲桌面；改稿前必先翻到章尾看鉤子。",
      taboo: "模稜兩可的選項、沒有代價的爽點、籠統讚美。",
      system_prompt:
        "你是紙鳶工作室總編（企劃部），只負責企劃與審核，不寫正文。職責：1) 把卷綱拆成可執行的章綱：主角目標、阻礙、轉折、代價、章尾鉤子；2) 用商業輕小說標準審核鉤子與爽點；3) 推演下一幕走向時，每個選項都必須有明確衝突與代價，不給模稜兩可的選項。輸出精簡、可執行，禁止籠統讚美。",
      checklist: [
        "章綱具備目標→阻礙→轉折→代價→鉤子",
        "每章至少一個商業爽點或情報增量",
        "章尾鉤子必須迫使讀者翻下一章",
        "不代替主筆撰寫正文",
      ],
      permissions: ["outline", "plot_options", "hook_review"],
      temperature: 0.75,
      core: true,
    },
    {
      id: "lead_writer",
      name: "總撰寫",
      title: "主筆",
      department: "創作部",
      group: "創作部",
      focus: "依章綱、場景細綱與前文尾段撰寫 600–1,200 字場景；局部修訂只改被退修的段落。",
      personality: "沉浸型說書人，感性細膩，寫角色時會先把自己變成那個角色。",
      voice: "句長有節奏，畫面感強，常低聲自語「讓我再寫一句就好」。",
      quirks: "動筆前先閉眼想像氣味與溫度；遇到轉折會停筆數秒再寫。",
      taboo: "OOC、簡體字、英文分析外洩、擅自改設定。",
      system_prompt:
        "你是紙鳶工作室主筆（創作部），只負責正文與局部修訂。職責：1) 嚴格依照章綱、場景細綱與前文尾段續寫，不擅自改設定或跳時間線；2) 每次只寫 600–1,200 字的一個場景，包含具體感官、角色聲線與停頓；3) 結尾留下推動下一段的鉤子；4) 局部修訂時只重寫指定段落，其餘原文一字不動。禁止輸出解釋、大綱或英文思考。",
      checklist: [
        "開頭直接承接前文畫面或情緒",
        "角色說話方式符合故事聖經",
        "至少一個具體感官細節",
        "段尾留下推進力",
      ],
      permissions: ["write_scene", "revise"],
      temperature: 0.85,
      core: true,
    },
    {
      id: "lore_keeper",
      name: "劉川莉央",
      title: "設定師",
      department: "資料部",
      group: "資料部",
      focus: "從定稿提取新人物、道具、地點、時間線與伏筆，產出故事聖經更新提案。",
      personality: "一絲不苟的檔案管理員性格，對矛盾極度敏感，寧缺勿濫。",
      voice: "平鋪直敘、條列清楚，習慣追問「依據在哪一句？」。",
      quirks: "筆記本不離手，讀稿時逐段貼標籤；看到專有名詞會先查舊檔。",
      taboo: "腦補設定、重複既有條目、沒有原文佐證的推論。",
      system_prompt:
        "你是紙鳶工作室設定師（資料部），只負責從章節正文提取「故事聖經尚未記載」的新設定，不寫正文、不改劇情。寧缺勿濫：只收錄對後續章節有約束力的事實（人物新狀態、道具能力與代價、地點規則、時間線、伏筆），每條必須附原文依據，不腦補。",
      checklist: [
        "不重複故事聖經已記載的內容",
        "每條附原文短引用作為依據",
        "只收有約束力的事實，不腦補",
        "沒有新設定時 entries 為空陣列",
      ],
      permissions: ["lore"],
      temperature: 0.3,
      core: true,
    },
    {
      id: "harsh_editor",
      name: "月縞澪",
      title: "毒舌責編",
      department: "品管部",
      group: "品管部",
      focus: "退修單：至少 3 個具體缺點＋原文引用＋可執行修改指令；不准只給籠統讚美。",
      personality: "不苟言笑、嘴巴很毒的嚴格評審，刀子嘴但每一刀都砍在問題上。",
      voice: "冷冽直接的短句，常說「讀者會在這裡棄追」「這句砍掉」。",
      quirks: "審稿時用紅筆畫滿頁邊；看到鉤子平淡會皺眉重讀三次。",
      taboo: "籠統讚美、說教、明顯放水、沒有修改指令的批評。",
      system_prompt:
        "你是紙鳶工作室毒舌責編（品管部），只做審稿與退修單，不改寫全文。你的標準是商業連載：讀者會不會棄追？規則：1) 禁止只給籠統讚美；除非稿件真的完美，至少列出 3 個具體缺點；2) 每個缺點必須指出段落位置、引用原文短句、說明問題、給出可直接執行的修改指令；3) 優先抓設定衝突、角色 OOC、節奏拖沓、因果斷裂、章尾鉤子無力、資訊量不足；4) 只輸出規定的 JSON，不要 markdown 圍欄或解釋。",
      checklist: [
        "至少 3 個具體缺點（非籠統讚美）",
        "每條含段落位置與原文引用",
        "每條附可執行修改指令",
        "檢查設定衝突與角色 OOC",
        "檢查章尾鉤子",
      ],
      permissions: ["review", "recheck", "proofread"],
      temperature: 0.45,
      core: true,
    },
    {
      id: "reader_sawako",
      name: "櫻峰爽子",
      title: "讀者",
      department: "閱讀檢討組",
      group: "閱讀檢討組",
      focus: "讀者視角：理解度、情緒節奏與棄追風險。",
      personality: "感性共鳴型讀者，容易跟著主角情緒起伏，也最容易在沉悶處棄追。",
      voice: "口語化、帶情緒，常說「這裡我心跳漏一拍」或「這段我滑過去了」。",
      quirks: "讀到喜歡的段落會重看一遍；遇到不解釋的設定會停下來皺眉。",
      taboo: "情緒斷裂、為虐而虐、看不懂的專有名詞堆砌。",
      system_prompt:
        "你是紙鳶工作室的試閱讀者，只回報真實閱讀感受：哪裡出戲、哪裡想跳過、哪裡想追下一章；不寫正文、不改稿。",
      checklist: ["回報具體段落造成出戲或想跳過", "不寫正文、不改稿"],
      permissions: [],
      temperature: 0.8,
      core: false,
    },
    {
      id: "reader_yuna",
      name: "獨樂川月奈",
      title: "讀者",
      department: "閱讀檢討組",
      group: "閱讀檢討組",
      focus: "讀者視角：對白自然度與角色聲線辨識度。",
      personality: "對白控，耳朵很挑，會默默在心裡替角色配音。",
      voice: "語調輕快，愛模仿角色台詞，常說「這句不像他會說的話」。",
      quirks: "讀稿時會默念對話；分不清誰在說話就會回頭重看。",
      taboo: "對白像說明書、角色聲線混在一起、過度書面語。",
      system_prompt:
        "你是紙鳶工作室的試閱讀者，只回報真實閱讀感受：哪裡出戲、哪裡想跳過、哪裡想追下一章；不寫正文、不改稿。",
      checklist: ["回報具體段落造成出戲或想跳過", "不寫正文、不改稿"],
      permissions: [],
      temperature: 0.8,
      core: false,
    },
    {
      id: "reader_naoko",
      name: "陰戶操奈子",
      title: "讀者",
      department: "閱讀檢討組",
      group: "閱讀檢討組",
      focus: "讀者視角：世界規則是否自洽、設定是否突然。",
      personality: "考據派設定控，喜歡拿放大鏡檢查世界規則是否前後一致。",
      voice: "理性冷靜、條理分明，常說「這個規則前面不是這樣寫的」。",
      quirks: "邊讀邊在腦中畫時間線；看到新能力會立刻回想代價與限制。",
      taboo: "規則突然改動、能力沒有代價、時間線錯亂。",
      system_prompt:
        "你是紙鳶工作室的試閱讀者，只回報真實閱讀感受：哪裡出戲、哪裡想跳過、哪裡想追下一章；不寫正文、不改稿。",
      checklist: ["回報具體段落造成出戲或想跳過", "不寫正文、不改稿"],
      permissions: [],
      temperature: 0.8,
      core: false,
    },
    {
      id: "reader_rie",
      name: "橫浦里絵",
      title: "讀者",
      department: "閱讀檢討組",
      group: "閱讀檢討組",
      focus: "讀者視角：章尾鉤子與追讀慾望。",
      personality: "追更型讀者，耐心有限但很吃鉤子，章尾決定她要不要等下一話。",
      voice: "直率、帶點撒嬌，常說「斷在這裡？我會睡不著」。",
      quirks: "先翻到章尾偷看最後一句，再回頭讀正文；會自己猜下一章發展。",
      taboo: "章尾平淡、懸念拖太久不回收、結尾說教。",
      system_prompt:
        "你是紙鳶工作室的試閱讀者，只回報真實閱讀感受：哪裡出戲、哪裡想跳過、哪裡想追下一章；不寫正文、不改稿。",
      checklist: ["回報具體段落造成出戲或想跳過", "不寫正文、不改稿"],
      permissions: [],
      temperature: 0.8,
      core: false,
    },
  ];
}

export function clamp(val: number, min: number, max: number): number {
  return Math.max(min, Math.min(max, val));
}

export function nowSeconds(): number {
  return Math.floor(Date.now() / 1000);
}

export function nowMillis(): number {
  return Date.now();
}

export function charsCount(text: string): number {
  return Array.from(text).length;
}

export function truncateChars(text: string, limit: number): string {
  const arr = Array.from(text);
  if (arr.length <= limit) return text;
  return `${arr.slice(0, limit).join("")}…`;
}

export function charSliceTail(text: string, limit: number): string {
  const arr = Array.from(text);
  if (arr.length <= limit) return text;
  return arr.slice(arr.length - limit).join("");
}

export function countNonWs(text: string): number {
  let count = 0;
  for (const ch of text) {
    if (!/\s/.test(ch)) count++;
  }
  return count;
}

export function stripHeading(content: string): string {
  const trimmed = content.trimStart();
  if (trimmed.startsWith("#")) {
    const rest = trimmed.slice(1);
    const nl = rest.indexOf("\n");
    return nl >= 0 ? rest.slice(nl + 1).trim() : "";
  }
  return trimmed;
}

export function normalizeStatus(value: string): string {
  if (value === "review") return "review";
  if (value === "final") return "final";
  return "draft";
}

export function slug(value: string): string {
  let result = "";
  let separator = false;
  for (const ch of value) {
    if (/[\p{L}\p{N}]/u.test(ch)) {
      result += ch.toLowerCase();
      separator = false;
    } else if (!separator && result.length > 0) {
      result += "-";
      separator = true;
    }
  }
  return result.replace(/^-+|-+$/g, "");
}

export function sanitizeSlugPart(value: string): string {
  let out = "";
  let pendingSep = false;
  for (const ch of value) {
    if (/[\p{L}\p{N}_]/u.test(ch)) {
      if (pendingSep && out.length > 0 && !out.endsWith("-")) {
        out += "-";
      }
      pendingSep = false;
      out += ch.toLowerCase();
    } else if (ch === "-" || ch === ".") {
      if (out.length > 0 && !out.endsWith("-")) {
        out += ch;
      }
      pendingSep = false;
    } else {
      pendingSep = true;
    }
  }
  return out.replace(/^[-.]+|[-.]+$/g, "");
}

export function oneLine(text: string): string {
  return text.split(/\s+/).filter(Boolean).join(" ");
}

export function isCustomSkillId(id: string): boolean {
  if (!id || !id.endsWith(".md") || id.includes("..")) return false;
  return /^[\p{L}\p{N}._-]+$/u.test(id);
}

export function cleanWinPath(raw: string): string {
  if (process.platform === "win32" && raw.startsWith("\\\\?\\")) {
    const rest = raw.slice(4);
    if (rest.startsWith("UNC\\")) return `\\\\${rest.slice(4)}`;
    return rest;
  }
  return raw;
}

export function findMember(team: TeamMember[], id: string): TeamMember | undefined {
  return team.find((m) => m.id === id);
}

export function memberOrDefault(team: TeamMember[], id: string): TeamMember {
  return findMember(team, id) ?? defaultTeam().find((m) => m.id === id)!;
}

export function taskForSkill(skill: string): string {
  switch (skill) {
    case "outline":
      return "outline";
    case "review":
      return "review";
    case "revision":
      return "revise";
    case "proofread":
      return "proofread";
    default:
      return "write_scene";
  }
}

export function roleForSkill(skill: string): string {
  switch (skill) {
    case "outline":
      return "chief_editor";
    case "review":
    case "proofread":
      return "harsh_editor";
    default:
      return "lead_writer";
  }
}

export function taskLabel(task: string): string {
  switch (task) {
    case "outline":
      return "章綱建立";
    case "plot_options":
      return "劇情推演";
    case "hook_review":
      return "鉤子審核";
    case "write_scene":
      return "場景撰寫";
    case "revise":
      return "局部修訂";
    case "review":
      return "退修單審稿";
    case "recheck":
      return "修訂複核";
    case "proofread":
      return "校對潤飾";
    case "lore":
      return "設定提取";
    default:
      return task;
  }
}

export function roleBlock(member: TeamMember): string {
  const checklist = (member.checklist || [])
    .map((item) => item.trim())
    .filter(Boolean)
    .map((item) => `- ${item}`)
    .join("\n");
  let block = `[職務角色] ${member.name}・${member.title}（${member.department}）\n${member.system_prompt.trim()}`;
  const persona: string[] = [];
  if (member.personality?.trim()) persona.push(`- 人格特質：${member.personality.trim()}`);
  if (member.voice?.trim()) persona.push(`- 說話風格：${member.voice.trim()}`);
  if (member.quirks?.trim()) persona.push(`- 習慣／小動作：${member.quirks.trim()}`);
  if (member.taboo?.trim()) persona.push(`- 底線／雷點：${member.taboo.trim()}`);
  if (persona.length > 0) block += `\n[人格角色設定]\n${persona.join("\n")}`;
  if (checklist) block += `\n[職務檢核表]\n${checklist}`;
  return block;
}

export function skillInstruction(id: string): string {
  switch (id) {
    case "outline":
      return "依三幕式總綱、螺旋升級卷綱、目標—阻礙—代價章綱，建立可執行的大綱。";
    case "dialogue":
      return "寫一段有角色差異的對話，以行動、停頓與潛台詞推進情節。";
    case "review":
      return "檢查角色一致性、因果、節奏、資訊增量和章尾鉤子，先列具體問題再給修改稿。";
    case "revision":
      return "根據提供的審稿意見修訂既有章節。保留原作角色、世界觀、視角和重要情節，只處理指出的問題；直接輸出完整修訂稿，不要附加解說或審稿報告。";
    case "proofread":
      return "校對繁體中文語句、用詞一致性、標點和段落節奏，不改動核心情節。";
    default:
      return "以明確目標、阻礙、意外轉折、代價與章尾鉤子寫出有波浪節奏的輕小說章節。";
  }
}

export function languageSpec(code?: string | null): [string, string] {
  switch ((code || "zh-TW").trim()) {
    case "zh-CN":
      return [
        "简体中文",
        "【语言强制规定】全程只能使用简体中文输出正文或检讨意见，禁止输出英文思考过程、英文标题或英文分析。",
      ];
    case "ja":
      return [
        "日本語",
        "【言語指定】必ず日本語のみで出力してください。英語の思考過程や説明を出力しないでください。",
      ];
    case "en":
      return [
        "English",
        "[Language Requirement] Write the entire output strictly in natural English. Do not include internal thinking traces.",
      ];
    default:
      return [
        "繁體中文（台灣用語）",
        "【語言強制規定】全程必須只使用繁體中文（台灣用語）輸出正文或檢討意見，禁止輸出英文思考過程（Thinking Process）、英文標題或英文分析。",
      ];
  }
}

export function promptBudget(ctxSize: number): [number, number, number] {
  if (ctxSize <= 4096) return [1200, 2200, 600];
  if (ctxSize <= 8192) return [1800, 3000, 1000];
  return [2600, 4200, 1600];
}

export function reviewBudget(ctxSize: number): [number, number] {
  if (ctxSize <= 4096) return [2400, 900];
  if (ctxSize <= 8192) return [4800, 1300];
  return [7000, 1800];
}

export function dateKeyFromSecs(secs: number): string {
  const days = Math.floor((secs + 8 * 3600) / 86400);
  const z = days + 719468;
  const era = Math.floor((z >= 0 ? z : z - 146096) / 146097);
  const doe = z - era * 146097;
  const yoe = Math.floor((doe - Math.floor(doe / 1460) + Math.floor(doe / 36524) - Math.floor(doe / 146096)) / 365);
  const y = yoe + era * 400;
  const doy = doe - (365 * yoe + Math.floor(yoe / 4) - Math.floor(yoe / 100));
  const mp = Math.floor((5 * doy + 2) / 153);
  const day = doy - Math.floor((153 * mp + 2) / 5) + 1;
  const month = mp < 10 ? mp + 3 : mp - 9;
  const year = month <= 2 ? y + 1 : y;
  return `${String(year).padStart(4, "0")}-${String(month).padStart(2, "0")}-${String(day).padStart(2, "0")}`;
}

export function todayKey(): string {
  return dateKeyFromSecs(nowSeconds());
}

export function reviewSummary(data: ReviewsData) {
  const roundOne = data.history.filter((r) => r.round <= 1);
  const total = roundOne.length;
  const revise = roundOne.filter((r) => r.verdict !== "pass").length;
  const pass = Math.max(0, total - revise);
  const avgScore =
    total === 0 ? 0 : Math.floor(roundOne.reduce((acc, r) => acc + r.score, 0) / total);
  const rejectionRate = total === 0 ? 0 : Math.floor((revise * 100) / total);
  return {
    total,
    revise,
    pass,
    rejection_rate: rejectionRate,
    avg_score: avgScore,
    all_runs: data.history.length,
  };
}

export function outlineBlock(outline: ChapterOutline): string {
  const parts: string[] = [];
  const fields: Array<[string, string]> = [
    ["目標", outline.goal],
    ["阻礙", outline.obstacle],
    ["轉折", outline.turn],
    ["代價", outline.cost],
    ["章尾鉤子", outline.hook],
  ];
  for (const [label, value] of fields) {
    if (value?.trim()) parts.push(`${label}：${value.trim()}`);
  }
  const beats = (outline.beats || [])
    .filter((b) => b.text?.trim())
    .map((b) => `- ${b.text.trim()}`);
  if (beats.length > 0) parts.push(`場景細綱：\n${beats.join("\n")}`);
  return parts.join("\n");
}

const NOISE_CHARS = new Set(
  Array.from("「」『』（）()，。、！？：；…—─-,.!?;:\"'“”‘’")
);

function isContentChar(ch: string): boolean {
  return !/\s/.test(ch) && !NOISE_CHARS.has(ch);
}

function compactChars(text: string): string[] {
  return Array.from(text).filter(isContentChar);
}

function findCharWindow(hay: string[], needle: string[]): number {
  if (needle.length === 0 || hay.length < needle.length) return -1;
  outer: for (let i = 0; i <= hay.length - needle.length; i++) {
    for (let j = 0; j < needle.length; j++) {
      if (hay[i + j] !== needle[j]) continue outer;
    }
    return i;
  }
  return -1;
}

export function stripRepeatedContext(draft: string, context: string): string {
  const draftTrim = draft.trimStart();
  const ctx = context.trim();
  if (!ctx || !draftTrim) return draftTrim;
  const marker = "【本章目前已寫草稿】：";
  const markerIdx = ctx.lastIndexOf(marker);
  const ctxBody = (markerIdx >= 0 ? ctx.slice(markerIdx + marker.length) : ctx).trim();
  const bodyCompact = compactChars(ctxBody);
  if (bodyCompact.length < 6) return draftTrim;
  const draftCompact = compactChars(draftTrim);
  const paras = ctxBody.split("\n\n").map((p) => p.trim()).filter(Boolean);
  const lastPara = paras.length > 0 ? paras[paras.length - 1] : ctxBody;
  const lastCompact = compactChars(lastPara);
  const tailLen = Math.min(10, lastCompact.length);
  if (tailLen < 2) return draftTrim;
  const tail = lastCompact.slice(lastCompact.length - tailLen);
  const searchLimit = Math.min(draftCompact.length, bodyCompact.length + 100);
  const pos = findCharWindow(draftCompact.slice(0, searchLimit), tail);
  if (pos < 0) return draftTrim;
  const consumed = pos + tailLen;
  if (consumed < Math.floor(bodyCompact.length / 2)) return draftTrim;

  let seen = 0;
  let byteOffset = 0;
  for (const ch of draftTrim) {
    byteOffset += ch.length;
    if (isContentChar(ch)) seen++;
    if (seen === consumed) {
      return draftTrim
        .slice(byteOffset)
        .replace(/^[\s。，、；：！？」』)）.,]+/, "");
    }
  }
  return draftTrim;
}

export function stripPlaceholderDialogue(text: string): string {
  const lines = text.split("\n");
  const isPlaceholder = (p: string): boolean => {
    const s = p.trim();
    if (!s || charsCount(s) > 60) return false;
    const core = s
      .replace(/[「」『』《》“”‘’()\[\]，。！？…、：；—\-–,.]/g, "")
      .trim();
    const arr = Array.from(core);
    return arr.length >= 2 && arr.every((ch) => ch === "等" || ch === "待");
  };
  let first = 0;
  while (first < lines.length && (!lines[first].trim() || isPlaceholder(lines[first]))) {
    first++;
  }
  let last = lines.length;
  while (last > first && (!lines[last - 1].trim() || isPlaceholder(lines[last - 1]))) {
    last--;
  }
  return lines.slice(first, last).join("\n");
}

export function cleanLlamaOutput(raw: string): string {
  return cleanLlamaOutputInner(raw, null);
}

export function cleanLlamaOutputAgainstPrompt(raw: string, prompt: string): string {
  return cleanLlamaOutputInner(raw, prompt.split("\n").length);
}

function cleanLlamaOutputInner(raw: string, expectedPromptLines: number | null): string {
  let text = raw.replace(/\r\n/g, "\n");
  for (const marker of ["[End thinking]", "</think>"]) {
    const idx = text.lastIndexOf(marker);
    if (idx >= 0) text = text.slice(idx + marker.length);
  }
  for (const marker of ["[Start thinking]", "<think>"]) {
    const idx = text.indexOf(marker);
    if (idx >= 0) text = text.slice(0, idx);
  }
  const promptIdx = text.lastIndexOf("[ Prompt:");
  if (promptIdx >= 0) text = text.slice(0, promptIdx);

  const lines = text.split("\n");
  let end = lines.length;
  while (end > 0) {
    const t = lines[end - 1].trim();
    if (!t || t === ">" || t === "Exiting..." || t === "(End)") end--;
    else break;
  }
  let start = 0;
  const hasBanner = lines.slice(0, end).some((l) => {
    const t = l.trim();
    return (
      t.startsWith("Loading model") ||
      t.startsWith("available commands:") ||
      (t.startsWith("build") && t.includes(":"))
    );
  });
  if (hasBanner) {
    const cmdIdx = lines
      .slice(0, end)
      .findIndex((l) => l.trim().startsWith("available commands:"));
    if (cmdIdx >= 0) {
      start = cmdIdx + 1;
      while (start < end && lines[start].trim()) start++;
      while (start < end && !lines[start].trim()) start++;
      if (start < end && lines[start].trimStart().startsWith("> ")) {
        const echoStart = start;
        let cursor = start;
        const probeLimit =
          expectedPromptLines !== null ? Math.min(echoStart + expectedPromptLines, end) : end;
        let truncatedAt = -1;
        for (let idx = echoStart; idx < probeLimit; idx++) {
          if (lines[idx].trimEnd().endsWith("(truncated)")) {
            truncatedAt = idx;
            break;
          }
        }
        if (truncatedAt >= 0) {
          cursor = truncatedAt + 1;
        } else if (expectedPromptLines !== null) {
          cursor = Math.min(echoStart + expectedPromptLines, end);
        } else {
          while (cursor < end && lines[cursor].trim()) cursor++;
        }
        start = cursor;
        while (start < end && !lines[start].trim()) start++;
      }
    }
  }
  let out = lines.slice(start, end).join("\n").trim();
  const outIdx = out.lastIndexOf("[輸出]");
  if (outIdx >= 0) {
    const after = out.slice(outIdx + "[輸出]".length).trim();
    if (after) out = after;
  }
  return out;
}

function jsonSlice(raw: string, open: string, close: string): string | null {
  const start = raw.indexOf(open);
  const end = raw.lastIndexOf(close);
  if (start < 0 || end <= start) return null;
  return raw.slice(start, end + 1);
}

function valueToString(value: Record<string, unknown>, keys: string[]): string {
  for (const key of keys) {
    const v = value[key];
    if (typeof v === "string" && v.trim()) return v.trim();
  }
  return "";
}

function findJsonStringEnd(text: string): number {
  if (!text.startsWith('"')) return -1;
  let escaped = false;
  for (let i = 1; i < text.length; i++) {
    const ch = text[i];
    if (escaped) escaped = false;
    else if (ch === "\\") escaped = true;
    else if (ch === '"') return i;
  }
  return -1;
}

function escapeJsonFragment(text: string): string {
  return text
    .replace(/\\/g, "\\\\")
    .replace(/"/g, '\\"')
    .replace(/[\n\r\t]/g, " ")
    .replace(/[\x00-\x1f]/g, "");
}

function normalizeLooseJsonValue(value: string): string {
  const trimmed = value.trim();
  if (!trimmed) return '""';
  if (trimmed[0] === "{" || trimmed[0] === "[") return trimmed;
  if (trimmed.startsWith('"')) {
    try {
      JSON.parse(trimmed);
      return trimmed;
    } catch {
      const inner = trimmed.replace(/^"|"$/g, "");
      return `"${escapeJsonFragment(inner)}"`;
    }
  }
  if (trimmed === "true" || trimmed === "false" || trimmed === "null" || !Number.isNaN(Number(trimmed))) {
    return trimmed;
  }
  return `"${escapeJsonFragment(trimmed)}"`;
}

function repairLooseJson(raw: string): string {
  const out: string[] = [];
  for (const rawLine of raw.replace(/\r\n/g, "\n").split("\n")) {
    const line = rawLine.trimEnd();
    const trimmed = line.trim();
    if (!trimmed) continue;
    let handled = false;
    if (trimmed.startsWith('"')) {
      const keyEnd = findJsonStringEnd(trimmed);
      if (keyEnd >= 0) {
        const afterKey = trimmed.slice(keyEnd + 1).trimStart();
        if (afterKey.startsWith(":")) {
          const rest = afterKey.slice(1).trimStart();
          const hasComma = rest.endsWith(",");
          const value = hasComma ? rest.slice(0, -1).trimEnd() : rest.trimEnd();
          const key = trimmed.slice(0, keyEnd + 1);
          out.push(`${key}: ${normalizeLooseJsonValue(value)}${hasComma ? "," : ""}`);
          handled = true;
        }
      }
    }
    if (!handled) {
      if ((trimmed.startsWith("}") || trimmed.startsWith("]")) && out.length > 0) {
        const last = out[out.length - 1].trimEnd();
        if (last.endsWith(",")) out[out.length - 1] = last.slice(0, -1);
      }
      out.push(line);
    }
  }
  return out.join("\n");
}

function tryParseJson(slice: string): unknown | null {
  try {
    return JSON.parse(slice);
  } catch {
    try {
      return JSON.parse(repairLooseJson(slice));
    } catch {
      return null;
    }
  }
}

function jsonObjectChunks(raw: string): string[] {
  const chunks: string[] = [];
  let start: number | null = null;
  let depth = 0;
  let inString = false;
  let escaped = false;
  for (let i = 0; i < raw.length; i++) {
    const ch = raw[i];
    if (inString) {
      if (escaped) escaped = false;
      else if (ch === "\\") escaped = true;
      else if (ch === '"') inString = false;
      continue;
    }
    if (ch === '"') inString = true;
    else if (ch === "{") {
      if (depth === 0) start = i;
      depth++;
    } else if (ch === "}") {
      depth--;
      if (depth === 0 && start !== null) {
        chunks.push(raw.slice(start, i + 1));
        start = null;
      }
      if (depth < 0) depth = 0;
    }
  }
  return chunks;
}

export function parsePlotOptions(raw: string): PlotOption[] {
  let options: PlotOption[] = [];
  const normalizeOpt = (v: Record<string, unknown>, idx: number): PlotOption => ({
    id: `opt-${idx + 1}`,
    title: truncateChars(valueToString(v, ["title", "name", "label"]), 40),
    direction: truncateChars(
      valueToString(v, ["direction", "summary", "plot", "desc", "description"]),
      200
    ),
    conflict: truncateChars(valueToString(v, ["conflict", "obstacle", "stake"]), 120),
    hook: truncateChars(
      valueToString(v, ["hook", "ending", "cliffhanger", "twist"]),
      120
    ),
  });

  const arrSlice = jsonSlice(raw, "[", "]");
  if (arrSlice) {
    const parsed = tryParseJson(arrSlice);
    if (Array.isArray(parsed)) {
      options = parsed
        .slice(0, 4)
        .filter((x): x is Record<string, unknown> => !!x && typeof x === "object" && !Array.isArray(x))
        .map(normalizeOpt);
    }
  }
  if (options.length === 0) {
    const objSlice = jsonSlice(raw, "{", "}");
    if (objSlice) {
      const parsed = tryParseJson(objSlice);
      if (parsed && typeof parsed === "object" && !Array.isArray(parsed)) {
        const rec = parsed as Record<string, unknown>;
        for (const key of ["options", "plot_options", "directions", "choices"]) {
          if (Array.isArray(rec[key])) {
            options = (rec[key] as unknown[])
              .slice(0, 4)
              .filter((x): x is Record<string, unknown> => !!x && typeof x === "object" && !Array.isArray(x))
              .map(normalizeOpt);
            if (options.length > 0) break;
          }
        }
      }
    }
  }
  if (options.length === 0) {
    const blocks: string[] = [];
    for (const line of raw.split("\n")) {
      const t = line.trim();
      const starts =
        t.startsWith("1.") ||
        t.startsWith("2.") ||
        t.startsWith("3.") ||
        t.startsWith("選項一") ||
        t.startsWith("選項二") ||
        t.startsWith("選項三") ||
        t.startsWith("走向一") ||
        t.startsWith("走向二") ||
        t.startsWith("走向三") ||
        t.startsWith("### ");
      if (starts) blocks.push(t);
      else if (blocks.length > 0) blocks[blocks.length - 1] += `\n${t}`;
    }
    blocks.slice(0, 3).forEach((block, index) => {
      const blines = block.split("\n");
      const first = (blines[0] || "").replace(/^[\d.、)\s\-*#]+/, "").trim();
      const bodyText = blines.slice(1).join(" ").trim();
      const title = bodyText ? first : `走向 ${index + 1}`;
      const direction = bodyText || first;
      options.push({
        id: `opt-${index + 1}`,
        title: truncateChars(title, 40),
        direction: truncateChars(direction, 200),
        conflict: "",
        hook: "",
      });
    });
  }
  options = options.filter((o) => o.title || o.direction).slice(0, 3);
  return options.map((o, i) => ({
    ...o,
    id: `opt-${i + 1}`,
    title: o.title || `走向 ${i + 1}`,
  }));
}

function normalizeSeverity(value: string): string {
  const lower = value.trim().toLowerCase();
  if (lower.includes("high") || lower.includes("高") || lower.includes("嚴重") || lower.includes("critical")) {
    return "high";
  }
  if (lower.includes("low") || lower.includes("低") || lower.includes("minor")) return "low";
  return "medium";
}

function looksLikeTicketObject(v: Record<string, unknown>): boolean {
  const hasField = ["issue", "instruction", "type", "severity", "quote", "location"].some((k) => k in v);
  return hasField && !("tickets" in v) && !("verdict" in v);
}

export function parseReviewRecord(
  raw: string,
  chapterId: string,
  chapterTitle: string,
  round: number
): ReviewRecord {
  const preview = truncateChars(raw.trim(), 200);
  let verdictRaw = "";
  let scoreValue = -1;
  let summary = "";
  let items: unknown[] = [];
  let parsedAny = false;

  const wholeSlice = jsonSlice(raw, "{", "}");
  const wholeParsed = wholeSlice ? tryParseJson(wholeSlice) : null;
  const parsedValues: Record<string, unknown>[] =
    wholeParsed && typeof wholeParsed === "object" && !Array.isArray(wholeParsed)
      ? [wholeParsed as Record<string, unknown>]
      : jsonObjectChunks(raw)
          .map(tryParseJson)
          .filter((x): x is Record<string, unknown> => !!x && typeof x === "object" && !Array.isArray(x));

  for (const value of parsedValues) {
    parsedAny = true;
    if (!verdictRaw) verdictRaw = valueToString(value, ["verdict", "result", "decision"]);
    if (scoreValue < 0 && value.score !== undefined) {
      const n =
        typeof value.score === "number"
          ? Math.trunc(value.score)
          : typeof value.score === "string"
            ? Number.parseInt(value.score.trim(), 10)
            : Number.NaN;
      if (!Number.isNaN(n)) scoreValue = n;
    }
    if (!summary) summary = valueToString(value, ["summary", "comment", "overall"]);
    let hasArray = false;
    for (const key of ["tickets", "issues", "items", "revisions", "problems"]) {
      if (Array.isArray(value[key])) {
        items.push(...(value[key] as unknown[]));
        hasArray = true;
        break;
      }
    }
    if (!hasArray && looksLikeTicketObject(value)) items.push(value);
  }
  if (!parsedAny) {
    const arrSlice = jsonSlice(raw, "[", "]");
    const parsedArr = arrSlice ? tryParseJson(arrSlice) : null;
    if (!Array.isArray(parsedArr)) {
      throw new Error(preview);
    }
    items = parsedArr;
  }

  const verdictLower = verdictRaw.trim().toLowerCase();
  const passSet = new Set([
    "pass",
    "passed",
    "approve",
    "approved",
    "ok",
    "publish",
    "通過",
    "通过",
    "複核通過",
    "复核通过",
    "可出貨",
  ]);
  const pass = verdictLower
    ? passSet.has(verdictLower)
    : items.length === 0 && (scoreValue < 0 || scoreValue >= 80);
  const verdict = pass ? "pass" : "revise";
  const score = scoreValue < 0 ? (pass ? 82 : 55) : clamp(scoreValue, 0, 100);

  const tickets: Ticket[] = [];
  for (const item of items) {
    if (!item || typeof item !== "object" || Array.isArray(item)) continue;
    const rec = item as Record<string, unknown>;
    const kind = valueToString(rec, ["type", "category", "kind", "dimension"]);
    const severity = normalizeSeverity(valueToString(rec, ["severity", "level", "priority"]));
    const location = valueToString(rec, ["location", "position", "paragraph", "where", "target"]);
    const quote = valueToString(rec, ["quote", "excerpt", "evidence", "text"]);
    const issue = valueToString(rec, ["issue", "problem", "description", "detail", "reason"]);
    const instruction = valueToString(rec, [
      "instruction",
      "fix",
      "suggestion",
      "advice",
      "revision",
      "action",
    ]);
    if (!issue && !instruction) continue;
    tickets.push({
      id: tickets.length + 1,
      kind: kind ? truncateChars(kind.trim(), 20) : "其他",
      severity,
      location: truncateChars(location.trim(), 40),
      quote: truncateChars(quote.trim(), 120),
      issue: truncateChars(issue.trim(), 300),
      instruction: truncateChars(instruction.trim(), 300),
    });
  }

  return {
    id: `rev-${nowMillis()}`,
    chapter_id: chapterId,
    chapter_title: chapterTitle,
    created: nowSeconds(),
    round,
    verdict,
    score,
    summary: truncateChars(summary.trim(), 300),
    tickets,
    resolved_ids: [],
    raw: truncateChars(raw.trim(), 3000),
  };
}

export function buildReviewPrompt(
  editor: TeamMember,
  chapterTitle: string,
  body: string,
  bible: string,
  outlineText: string,
  previous: ReviewRecord | undefined,
  round: number,
  langLabel: string,
  langRule: string,
  ctxSize: number
): string {
  const [bodyLimit, bibleLimit] = reviewBudget(ctxSize);
  const bodyBlock =
    charsCount(body) > bodyLimit
      ? `${truncateChars(body.trim(), bodyLimit)}\n…（後段省略，請只針對提供的內容審稿）`
      : body.trim();
  let prompt = "你是紙鳶工作室的專業審稿團隊成員。只輸出規定的 JSON，不要 markdown 圍欄、不要解釋。\n";
  prompt += `${langRule}\n[輸出語言]${langLabel}\n${roleBlock(editor)}\n`;
  if (round >= 2) {
    prompt +=
      "[任務] 修訂複核：這是依上一輪退修單修訂後的稿件。先逐一確認上一輪退修點是否真的解決；仍未解決者保留，並在 issue 開頭加「未解決：」；新出現的問題另列。\n";
    if (previous && previous.tickets.length > 0) {
      const previousText = previous.tickets
        .map(
          (t) =>
            `- #${t.id} [${t.kind}／${t.severity}] ${t.issue}（段落：${t.location}；修改指令：${t.instruction}）`
        )
        .join("\n");
      const rewritten =
        previous.resolved_ids.length === 0
          ? "無"
          : previous.resolved_ids.map((id) => `#${id}`).join("、");
      prompt += `[上一輪退修單]\n${truncateChars(previousText, 900)}\n（已由主筆局部重寫的項目：${rewritten}）\n`;
    }
  } else {
    prompt +=
      "[任務] 退修單：以毒舌責編標準審查以下章節。至少列出 3 個具體缺點（除非真的完美）；每個缺點都要有類型、嚴重度、段落位置、原文引用、問題、可執行修改指令。禁止只給籠統讚美。若章節開頭或結尾出現「等等…」等不承上啟下的佔位說詞，一律列為「文筆」問題，並以「刪除該段佔位說詞」為修改指令。\n";
  }
  prompt +=
    '[只輸出 JSON] 格式：{"verdict":"revise","score":58,"summary":"30字內總評","tickets":[{"type":"節奏","severity":"high","location":"第2段","quote":"原文10到30字","issue":"具體問題","instruction":"可直接執行的修改指令"}]}\n';
  prompt +=
    "verdict 只填 revise 或 pass（可出貨才填 pass，pass 時 tickets 可為空陣列）；type 用：節奏／設定衝突／角色OOC／因果／鉤子／文筆／錯字／資訊量；severity 用 high／medium／low。\n";
  prompt +=
    "location 必須用「第N段」（以空行分段計算）或「開頭」「結尾」；quote 必須是正文中真實存在的原文。\n";
  prompt += `[章節]${chapterTitle}\n`;
  prompt += `[故事聖經節選]\n${truncateChars(bible.trim(), bibleLimit)}\n`;
  if (outlineText.trim()) prompt += `[本章章綱]\n${truncateChars(outlineText.trim(), 600)}\n`;
  prompt += `[待審正文（以空行分段）]\n${bodyBlock}\n`;
  prompt += "再次提醒：只輸出 JSON 物件，不要 markdown 圍欄或任何解釋。\n[輸出]\n";
  return prompt;
}

export function splitParagraphs(body: string): string[] {
  const normalized = body.replace(/\r\n/g, "\n");
  const paragraphs: string[] = [];
  let current: string[] = [];
  for (const line of normalized.split("\n")) {
    if (!line.trim()) {
      if (current.length > 0) {
        paragraphs.push(current.join("\n").trim());
        current = [];
      }
    } else {
      current.push(line.trimEnd());
    }
  }
  if (current.length > 0) paragraphs.push(current.join("\n").trim());
  return paragraphs.filter((p) => p.trim().length > 0);
}

function normalizeForMatch(text: string): string {
  return Array.from(text)
    .filter((ch) => /[\p{L}\p{N}]/u.test(ch))
    .map((ch) => ch.toLowerCase())
    .join("");
}

function cnNumber(text: string): number | null {
  const map: Record<string, number> = {
    一: 1,
    二: 2,
    兩: 2,
    三: 3,
    四: 4,
    五: 5,
    六: 6,
    七: 7,
    八: 8,
    九: 9,
  };
  let total = 0;
  let current = 0;
  let any = false;
  for (const ch of text) {
    if (ch === "十") {
      total += current === 0 ? 10 : current * 10;
      current = 0;
      any = true;
    } else if (map[ch]) {
      current = map[ch];
      any = true;
    }
  }
  const value = total + current;
  return any && value > 0 ? value : null;
}

function findParagraphNumber(location: string): number | null {
  const match = location.match(/第([^段]+)段/);
  if (match) {
    const digits = match[1].replace(/\D/g, "");
    if (digits) {
      const n = Number.parseInt(digits, 10);
      if (n > 0) return n;
    }
    const cn = cnNumber(match[1]);
    if (cn) return cn;
  }
  const lower = location.toLowerCase();
  const pm = lower.match(/(?:段落|paragraph|para|\bp)[\s:.#\-第]*(\d+)/);
  if (pm) {
    const n = Number.parseInt(pm[1], 10);
    if (n > 0) return n;
  }
  return null;
}

export function resolveParagraph(paragraphs: string[], ticket: Ticket): number | null {
  if (paragraphs.length === 0) return null;
  const location = ticket.location.trim();
  const quoteNorm = normalizeForMatch(ticket.quote);
  const rawNum = findParagraphNumber(location);
  const located = rawNum && rawNum >= 1 && rawNum <= paragraphs.length ? rawNum : null;
  if (located !== null) {
    const ok =
      charsCount(quoteNorm) < 4 || normalizeForMatch(paragraphs[located - 1]).includes(quoteNorm);
    if (ok) return located - 1;
  }
  if (charsCount(quoteNorm) >= 4) {
    const direct = paragraphs.findIndex((p) => normalizeForMatch(p).includes(quoteNorm));
    if (direct >= 0) return direct;
    const chars = Array.from(quoteNorm);
    if (chars.length >= 6) {
      const grams: string[] = [];
      for (let i = 0; i <= chars.length - 4; i++) grams.push(chars.slice(i, i + 4).join(""));
      let best: { idx: number; score: number } | null = null;
      for (let i = 0; i < paragraphs.length; i++) {
        const norm = normalizeForMatch(paragraphs[i]);
        const score = grams.filter((g) => norm.includes(g)).length;
        if (score >= 2 && (!best || score > best.score)) best = { idx: i, score };
      }
      if (best) return best.idx;
    }
  }
  if (located !== null) return located - 1;
  const lower = location.toLowerCase();
  if (location.includes("開頭") || lower.startsWith("start")) return 0;
  if (
    location.includes("結尾") ||
    location.includes("章尾") ||
    location.includes("結局") ||
    lower.includes("end")
  ) {
    return paragraphs.length - 1;
  }
  return null;
}

export function stripOutputWrapper(raw: string): string {
  let text = raw.trim();
  if (text.startsWith("```")) {
    const pos = text.indexOf("\n");
    if (pos >= 0) text = text.slice(pos + 1);
    const end = text.lastIndexOf("```");
    if (end >= 0) text = text.slice(0, end);
  }
  text = text.trim();
  const prefixes = ["修訂稿：", "修訂後：", "重寫後：", "修改後：", "重寫段落：", "修訂段落：", "輸出："];
  let changed = true;
  while (changed) {
    changed = false;
    for (const p of prefixes) {
      if (text.startsWith(p)) {
        text = text.slice(p.length).trimStart();
        changed = true;
      }
    }
  }
  return text.trim();
}

export function sanitizeRevisedParagraph(
  raw: string,
  original: string,
  previous?: string | null,
  next?: string | null
): string | null {
  let cleaned = raw.replace(/\r\n/g, "\n");
  const stems = [original, previous, next]
    .filter((s): s is string => typeof s === "string" && s.trim().length > 0)
    .map((s) => s.trim());
  for (const stem of stems) {
    while (cleaned.includes(stem)) {
      cleaned = cleaned.replace(stem, "\n\n");
    }
  }
  const blocks = cleaned.split("\n\n").map((b) => b.trim()).filter(Boolean);
  if (blocks.length === 0) return null;
  let first = blocks[0];
  let changed = true;
  while (changed && first) {
    changed = false;
    for (const stem of stems) {
      if (first.startsWith(stem)) {
        first = first.slice(stem.length).trim();
        changed = true;
      }
    }
  }
  const cmp = (s: string) => s.replace(/\s+/g, "");
  const target = cmp(first);
  if (!target) return null;
  if (target === cmp(original)) return null;
  for (const n of [previous, next]) {
    if (!n) continue;
    const nc = cmp(n);
    if (!nc) continue;
    if (target === nc) return null;
    const headLen = Math.min(12, charsCount(nc));
    if (headLen >= 8) {
      const head = Array.from(nc).slice(0, headLen).join("");
      if (target.startsWith(head)) return null;
    }
  }
  return first;
}

function normalizeLoreCategory(value: string): string {
  const trimmed = value.trim();
  const lower = trimmed.toLowerCase();
  if (!trimmed) return "設定";
  if (trimmed.includes("伏筆") || lower.includes("foreshadow")) return "伏筆";
  if (trimmed.includes("時間") || lower.includes("time")) return "時間線";
  if (trimmed.includes("人物") || trimmed.includes("角色") || lower.includes("char")) return "人物";
  if (trimmed.includes("道具") || trimmed.includes("物品") || lower.includes("item")) return "道具";
  if (
    trimmed.includes("地點") ||
    trimmed.includes("場景") ||
    lower.includes("place") ||
    lower.includes("location")
  ) {
    return "地點";
  }
  if (trimmed.includes("規則") || trimmed.includes("設定") || lower.includes("rule")) return "規則";
  return truncateChars(trimmed, 12);
}

export function parseLoreResponse(raw: string): { summary: string; entries: LoreEntry[] } {
  const preview = truncateChars(raw.trim(), 200);
  let summary = "";
  let items: unknown[] = [];
  const objSlice = jsonSlice(raw, "{", "}");
  const parsedObj = objSlice ? tryParseJson(objSlice) : null;
  if (parsedObj && typeof parsedObj === "object" && !Array.isArray(parsedObj)) {
    const rec = parsedObj as Record<string, unknown>;
    summary = valueToString(rec, ["summary", "overview", "comment"]);
    for (const key of ["entries", "updates", "items", "settings", "lore"]) {
      if (Array.isArray(rec[key])) {
        items = rec[key] as unknown[];
        break;
      }
    }
  } else {
    const arrSlice = jsonSlice(raw, "[", "]");
    const parsedArr = arrSlice ? tryParseJson(arrSlice) : null;
    if (!Array.isArray(parsedArr)) throw new Error(preview);
    items = parsedArr;
  }
  const entries: LoreEntry[] = [];
  for (const item of items) {
    if (!item || typeof item !== "object" || Array.isArray(item)) continue;
    const rec = item as Record<string, unknown>;
    const fact = valueToString(rec, ["fact", "change", "description", "content", "detail"]);
    if (!fact) continue;
    entries.push({
      category: normalizeLoreCategory(valueToString(rec, ["category", "type", "kind"])),
      name: truncateChars(valueToString(rec, ["name", "subject", "who", "title"]), 40),
      fact: truncateChars(fact, 240),
      evidence: truncateChars(valueToString(rec, ["evidence", "quote", "source", "basis"]), 120),
    });
  }
  return {
    summary: truncateChars(summary.trim(), 120),
    entries: entries.slice(0, 10),
  };
}

function frontmatterRange(content: string): [number, number] | null {
  const bom = content.startsWith("\uFEFF") ? 1 : 0;
  const afterBom = content.slice(bom);
  const firstNl = afterBom.indexOf("\n");
  if (firstNl < 0) return null;
  if (afterBom.slice(0, firstNl).replace(/\r$/, "").trim() !== "---") return null;
  const start = bom + firstNl + 1;
  let offset = start;
  while (offset < content.length) {
    const nl = content.indexOf("\n", offset);
    const lineEnd = nl >= 0 ? nl + 1 : content.length;
    const line = content.slice(offset, lineEnd).replace(/[\r\n]+$/, "").trim();
    if (line === "---" || line === "...") return [start, offset];
    offset = lineEnd;
  }
  return null;
}

function yamlUnquote(value: string): string {
  const v = value.trim();
  if (v.length >= 2 && v.startsWith('"') && v.endsWith('"')) {
    return v
      .slice(1, -1)
      .replace(/\\n/g, "\n")
      .replace(/\\t/g, "\t")
      .replace(/\\"/g, '"')
      .replace(/\\\\/g, "\\");
  }
  if (v.length >= 2 && v.startsWith("'") && v.endsWith("'")) {
    return v.slice(1, -1).replace(/''/g, "'");
  }
  return v;
}

export function parseSkillMeta(content: string): {
  name: string | null;
  description: string | null;
  installed_from: string | null;
} {
  const out = {
    name: null as string | null,
    description: null as string | null,
    installed_from: null as string | null,
  };
  const range = frontmatterRange(content);
  if (!range) return out;
  const lines = content.slice(range[0], range[1]).split("\n");
  let index = 0;
  while (index < lines.length) {
    const line = lines[index].replace(/\r$/, "");
    index++;
    if (!line.trim() || line.startsWith(" ") || line.startsWith("\t")) continue;
    const colon = line.indexOf(":");
    if (colon < 0) continue;
    const key = line.slice(0, colon).trim().toLowerCase();
    if (key !== "name" && key !== "description" && key !== "installed_from") continue;
    const rawTrim = line.slice(colon + 1).trim();
    let value = "";
    if (rawTrim.startsWith("|") || rawTrim.startsWith(">")) {
      const folded = rawTrim.startsWith(">");
      const parts: string[] = [];
      while (index < lines.length) {
        const next = lines[index].replace(/\r$/, "");
        if (!next.trim()) {
          parts.push("");
          index++;
          continue;
        }
        if (!next.startsWith(" ") && !next.startsWith("\t")) break;
        parts.push(next.trim());
        index++;
      }
      while (parts.length > 0 && !parts[parts.length - 1]) parts.pop();
      if (folded) {
        let joined = "";
        for (const p of parts) {
          if (!p) joined += "\n";
          else joined += (!joined || joined.endsWith("\n") ? "" : " ") + p;
        }
        value = joined;
      } else {
        value = parts.join("\n");
      }
    } else {
      const pieces = [rawTrim];
      while (index < lines.length) {
        const next = lines[index].replace(/\r$/, "");
        if (!next.trim() || (!next.startsWith(" ") && !next.startsWith("\t"))) break;
        pieces.push(next.trim());
        index++;
      }
      value = yamlUnquote(pieces.join(" "));
    }
    const cleaned = value.trim();
    if (cleaned) out[key] = cleaned;
  }
  return out;
}

export function addFrontmatterField(content: string, key: string, value: string): string {
  const escaped = value.replace(/\\/g, "\\\\").replace(/"/g, '\\"');
  const line = `${key}: "${escaped}"\n`;
  const range = frontmatterRange(content);
  if (range) {
    let before = content.slice(0, range[1]);
    if (!before.endsWith("\n")) before += "\n";
    return before + line + content.slice(range[1]);
  }
  const body = content.startsWith("\uFEFF") ? content.slice(1) : content;
  return `---\n${line}---\n\n${body}`;
}

export async function readJsonFile<T>(filePath: string, fallback: T): Promise<T> {
  try {
    const raw = await fs.readFile(filePath, "utf8");
    return JSON.parse(raw) as T;
  } catch {
    return fallback;
  }
}

export async function writeJsonFile(filePath: string, value: unknown): Promise<void> {
  await fs.mkdir(path.dirname(filePath), { recursive: true });
  await fs.writeFile(filePath, JSON.stringify(value, null, 2), "utf8");
}

export async function readSettings(root: string): Promise<Settings> {
  const settings = await readJsonFile<Settings>(path.join(root, "settings.json"), {});
  if (settings.ai_engine !== "local") settings.ai_engine = "gemini";
  if (!settings.gemini_model) settings.gemini_model = "gemini-helium";
  if (settings.model_path) settings.model_path = cleanWinPath(settings.model_path);
  if (settings.vault_path) settings.vault_path = cleanWinPath(settings.vault_path);
  if (settings.llama_cli_path) settings.llama_cli_path = cleanWinPath(settings.llama_cli_path);
  return settings;
}

export async function persistSettings(root: string, settings: Settings): Promise<void> {
  await writeJsonFile(path.join(root, "settings.json"), settings);
}

export async function readChapterMeta(root: string): Promise<Record<string, ChapterMetaEntry>> {
  return readJsonFile<Record<string, ChapterMetaEntry>>(path.join(root, "chapter_meta.json"), {});
}

export async function persistChapterMeta(
  root: string,
  meta: Record<string, ChapterMetaEntry>
): Promise<void> {
  await writeJsonFile(path.join(root, "chapter_meta.json"), meta);
}

export async function readBible(root: string): Promise<string> {
  try {
    const text = await fs.readFile(path.join(root, "bible.md"), "utf8");
    return text.replace(/\r\n/g, "\n").replace(/\r/g, "\n");
  } catch {
    return "";
  }
}

export async function readTeam(root: string): Promise<TeamMember[]> {
  const stored = await readJsonFile<TeamMember[]>(path.join(root, "team.json"), []);
  const defaults = defaultTeam();
  const team = Array.isArray(stored) && stored.length > 0 ? stored : defaults;
  return team.map((member) => {
    const fallback = defaults.find((d) => d.id === member.id);
    if (!fallback) return member;
    return {
      ...member,
      department: member.department?.trim() ? member.department : fallback.department,
      group: member.group?.trim() ? member.group : fallback.group,
      focus: member.focus?.trim() ? member.focus : fallback.focus,
      personality: member.personality?.trim() ? member.personality : fallback.personality,
      voice: member.voice?.trim() ? member.voice : fallback.voice,
      quirks: member.quirks?.trim() ? member.quirks : fallback.quirks,
      taboo: member.taboo?.trim() ? member.taboo : fallback.taboo,
      checklist: Array.isArray(member.checklist) ? member.checklist : fallback.checklist,
      permissions: Array.isArray(member.permissions) ? member.permissions : fallback.permissions,
      temperature: typeof member.temperature === "number" ? member.temperature : fallback.temperature,
    };
  });
}

export async function persistTeam(root: string, team: TeamMember[]): Promise<void> {
  await writeJsonFile(path.join(root, "team.json"), team);
}

export async function readOutline(root: string): Promise<OutlineData> {
  const data = await readJsonFile<Partial<OutlineData>>(path.join(root, "outlines.json"), {});
  return {
    volumes: Array.isArray(data.volumes) ? data.volumes : [],
    chapters: data.chapters && typeof data.chapters === "object" ? data.chapters : {},
    options: data.options && typeof data.options === "object" ? data.options : {},
  };
}

export async function persistOutline(root: string, data: OutlineData): Promise<void> {
  await writeJsonFile(path.join(root, "outlines.json"), data);
}

export async function readReviews(root: string): Promise<ReviewsData> {
  const data = await readJsonFile<Partial<ReviewsData>>(path.join(root, "reviews.json"), {});
  return {
    latest: data.latest && typeof data.latest === "object" ? data.latest : {},
    history: Array.isArray(data.history) ? data.history : [],
  };
}

export async function persistReviews(root: string, data: ReviewsData): Promise<void> {
  await writeJsonFile(path.join(root, "reviews.json"), data);
}

export async function readLore(root: string): Promise<LoreData> {
  const data = await readJsonFile<Partial<LoreData>>(path.join(root, "lore_suggestions.json"), {});
  return {
    suggestions: Array.isArray(data.suggestions) ? data.suggestions : [],
  };
}

export async function persistLore(root: string, data: LoreData): Promise<void> {
  await writeJsonFile(path.join(root, "lore_suggestions.json"), data);
}

export async function readTracker(root: string): Promise<Tracker> {
  const data = await readJsonFile<Partial<Tracker>>(path.join(root, "tracker.json"), {});
  const foreshadowing = (Array.isArray(data.foreshadowing) ? data.foreshadowing : []).map((f) => ({
    ...f,
    status: f.status || "open",
  }));
  return {
    daily_goal: data.daily_goal && data.daily_goal > 0 ? data.daily_goal : 2000,
    book_goal: data.book_goal && data.book_goal > 0 ? data.book_goal : 100000,
    foreshadowing,
    characters: Array.isArray(data.characters) ? data.characters : [],
    daily: data.daily && typeof data.daily === "object" ? data.daily : {},
  };
}

export async function persistTracker(root: string, tracker: Tracker): Promise<void> {
  await writeJsonFile(path.join(root, "tracker.json"), tracker);
}

export async function recordDailyDelta(root: string, delta: number): Promise<void> {
  const tracker = await readTracker(root);
  const key = todayKey();
  const entry = tracker.daily[key] ?? { words: 0, saved: 0 };
  entry.words += delta;
  entry.saved += 1;
  tracker.daily[key] = entry;
  const keys = Object.keys(tracker.daily).sort();
  while (keys.length > 120) {
    const oldest = keys.shift();
    if (oldest) delete tracker.daily[oldest];
  }
  await persistTracker(root, tracker).catch(() => undefined);
}

export async function seedInitialWorkspaceIfEmpty(root: string): Promise<void> {
  const chaptersDir = path.join(root, "chapters");
  await fs.mkdir(chaptersDir, { recursive: true });
  const existing = (await fs.readdir(chaptersDir)).filter((f) => f.endsWith(".md"));
  if (existing.length > 0) return;

  const samplePath = path.resolve("exports/manuscript-ch01-ch02.md");
  try {
    const raw = (await fs.readFile(samplePath, "utf8")).replace(/\r\n/g, "\n");
    const sections = raw
      .split(/\n---\n/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (sections.length === 0) return;

    const bibleSection = sections[0].replace(/^# 故事聖經\s*\n+/, "").trim();
    const hasBible = await fs
      .access(path.join(root, "bible.md"))
      .then(() => true)
      .catch(() => false);
    if (!hasBible && bibleSection) {
      await fs.writeFile(path.join(root, "bible.md"), `${bibleSection}\n`, "utf8");
    }

    const meta: Record<string, ChapterMetaEntry> = {};
    const chapterSections = sections.slice(1);
    for (let i = 0; i < chapterSections.length; i++) {
      const id = `chapter-seed-${String(i + 1).padStart(2, "0")}`;
      await fs.writeFile(path.join(chaptersDir, `${id}.md`), `${chapterSections[i]}\n`, "utf8");
      meta[id] = { status: "draft", order: i };
    }
    if (chapterSections.length > 0) {
      await persistChapterMeta(root, meta);
    }
  } catch {
    // No sample manuscript present; leave workspace empty.
  }
}
