import { promises as fs } from "node:fs";
import path from "node:path";

export class ApiError extends Error {
  status: number;
  constructor(status: number, message: string) {
    super(message);
    this.status = status;
  }
  static badRequest(message: string) {
    return new ApiError(400, message);
  }
  static notFound(message: string) {
    return new ApiError(404, message);
  }
  static internal(message: string) {
    return new ApiError(500, message);
  }
}

export interface BookEntry {
  id: string;
  title: string;
  created: number;
  legacy?: boolean;
}

export interface BooksData {
  active: string;
  books: BookEntry[];
}

export interface ChapterMetaEntry {
  status: string;
  order?: number | null;
}

export interface Chapter {
  id: string;
  title: string;
  content: string;
  words: number;
  updated: number;
  status: string;
  order?: number | null;
}

export interface Settings {
  ai_engine?: "gemini" | "local" | null;
  gemini_model?: string | null;
  local_backend?: "server" | "cli" | null;
  llama_server_url?: string | null;
  llama_server_path?: string | null;
  llama_server_autostart?: boolean | null;
  model_path?: string | null;
  vault_path?: string | null;
  llama_cli_path?: string | null;
  gpu_layers?: number | null;
  ctx_size?: number | null;
  temperature?: number | null;
  repeat_penalty?: number | null;
  top_p?: number | null;
  context_previous_chapters?: number | null;
  threads?: number | null;
  threads_batch?: number | null;
  batch_size?: number | null;
  ubatch_size?: number | null;
  flash_attn?: string | null;
  cache_type_k?: string | null;
  cache_type_v?: string | null;
}

export interface TeamMember {
  id: string;
  department: string;
  title: string;
  name: string;
  group?: string;
  focus?: string;
  persona?: string;
  personality?: string;
  voice?: string;
  quirks?: string;
  taboo?: string;
  style?: string;
  catchphrase?: string;
  system_prompt: string;
  checklist?: string[];
  permissions: string[];
  temperature: number;
  core: boolean;
}

export interface Volume {
  id: string;
  title: string;
  summary: string;
  goal: string;
  mid: string;
  climax: string;
  hook: string;
}

export interface SceneBeat {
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

export interface PlotOptionSet {
  created: number;
  options: PlotOption[];
}

export interface ChapterOutline {
  volume_id: string;
  goal: string;
  obstacle: string;
  turn: string;
  cost: string;
  hook: string;
  beats: SceneBeat[];
  chosen_option: PlotOption | null;
  hook_review: string;
}

export interface OutlineData {
  volumes: Volume[];
  chapters: Record<string, ChapterOutline>;
  options: Record<string, PlotOptionSet>;
}

export interface Ticket {
  id: number;
  kind: string;
  severity: "high" | "medium" | "low";
  location: string;
  quote: string;
  issue: string;
  instruction: string;
  reviewer_id?: string;
  reviewer_name?: string;
}

export interface ReviewPanelEntry {
  reviewer_id: string;
  reviewer_name: string;
  department: string;
  verdict: "revise" | "pass";
  score: number;
  summary: string;
  ticket_count: number;
}

export interface ReviewRecord {
  id: string;
  chapter_id: string;
  chapter_title: string;
  created: number;
  round: number;
  verdict: "revise" | "pass";
  score: number;
  summary: string;
  tickets: Ticket[];
  resolved_ids: number[];
  raw: string;
  panel?: ReviewPanelEntry[];
  context_chapters?: string[];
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
  status: "pending" | "applied" | "dismissed";
  summary: string;
  entries: LoreEntry[];
  raw: string;
}

export interface LoreData {
  suggestions: LoreSuggestion[];
}

export interface ForeshadowItem {
  id: string;
  title: string;
  note: string;
  planted_chapter_id: string;
  planted_chapter: string;
  payoff_chapter: string;
  status: "open" | "paid" | "dropped";
}

export interface CharacterItem {
  id: string;
  name: string;
  role: string;
  status: string;
  affection: number;
  note: string;
  notes?: string;
  archetype?: string;
  age?: string;
  appearance?: string;
  personality?: string;
  goal?: string;
  weakness?: string;
  relationship?: string;
}

export interface DailyStat {
  words: number;
  saved: number;
}

export interface TrackerData {
  daily_goal: number;
  book_goal: number;
  foreshadowing: ForeshadowItem[];
  characters: CharacterItem[];
  daily: Record<string, DailyStat>;
}

export const PERMISSIONS = [
  "outline",
  "plot",
  "hook_review",
  "draft",
  "dialogue",
  "revise",
  "review",
  "proofread",
  "lore",
] as const;

export function nowSeconds(): number {
  return Math.floor(Date.now() / 1000);
}

export function nowMillis(): number {
  return Date.now();
}

export function clamp(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return min;
  return Math.min(max, Math.max(min, value));
}

export function countNonWs(text: string): number {
  let count = 0;
  for (const ch of text) {
    if (!/\s/.test(ch)) count++;
  }
  return count;
}

export function charsCount(text: string): number {
  return Array.from(text).length;
}

export function truncateChars(text: string, max: number): string {
  const arr = Array.from(text);
  if (arr.length <= max) return text;
  return arr.slice(0, max).join("");
}

export function charSliceTail(text: string, max: number): string {
  const arr = Array.from(text);
  if (arr.length <= max) return text;
  return arr.slice(arr.length - max).join("");
}

export function oneLine(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

export function stripHeading(content: string): string {
  const lines = content.replace(/\r\n/g, "\n").split("\n");
  if (lines.length && lines[0].trimStart().startsWith("#")) {
    lines.shift();
  }
  while (lines.length && !lines[0].trim()) lines.shift();
  return lines.join("\n").trimEnd();
}

export function normalizeStatus(value?: string | null): string {
  if (value === "review" || value === "final") return value;
  return "draft";
}

export function sanitizeSlugPart(input: string): string {
  return input
    .trim()
    .toLowerCase()
    .replace(/[\\/:*?"<>|\s]+/g, "-")
    .replace(/-+/g, "-")
    .replace(/^-|-$/g, "")
    .slice(0, 64);
}

export function slug(input: string): string {
  const cleaned = sanitizeSlugPart(input);
  return cleaned || `item-${nowMillis()}`;
}

export function isCustomSkillId(id: string): boolean {
  if (!id || !id.endsWith(".md")) return false;
  if (id.includes("/") || id.includes("\\") || id.includes("..")) return false;
  return true;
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

async function readJsonFile<T>(filePath: string, fallback: T): Promise<T> {
  try {
    const raw = await fs.readFile(filePath, "utf8");
    return JSON.parse(raw) as T;
  } catch {
    return fallback;
  }
}

async function writeJsonFile(filePath: string, data: unknown): Promise<void> {
  await fs.mkdir(path.dirname(filePath), { recursive: true });
  await fs.writeFile(filePath, JSON.stringify(data, null, 2), "utf8");
}

// Multi-book helpers
export async function readBooks(root: string): Promise<BooksData> {
  const data = await readJsonFile<BooksData>(path.join(root, "books.json"), {
    active: "default",
    books: [{ id: "default", title: "既有作品", created: nowSeconds(), legacy: true }],
  });
  if (!Array.isArray(data.books) || data.books.length === 0) {
    data.books = [{ id: "default", title: "既有作品", created: nowSeconds(), legacy: true }];
  }
  if (!data.books.some((b) => b.id === "default")) {
    data.books.unshift({ id: "default", title: "既有作品", created: nowSeconds(), legacy: true });
  }
  if (!data.active || !data.books.some((b) => b.id === data.active)) {
    data.active = "default";
  }
  return data;
}

export async function persistBooks(root: string, data: BooksData): Promise<void> {
  await writeJsonFile(path.join(root, "books.json"), data);
}

export function bookDir(root: string, bookId: string): string {
  if (!bookId || bookId === "default") return root;
  return path.join(root, "books", bookId);
}

export async function activeBookContext(root: string): Promise<{ data: BooksData; book: BookEntry; dir: string }> {
  const data = await readBooks(root);
  const book = data.books.find((b) => b.id === data.active) || data.books[0];
  return { data, book, dir: bookDir(root, book.id) };
}

export async function readSettings(root: string): Promise<Settings> {
  const s = await readJsonFile<Settings>(path.join(root, "settings.json"), {});
  if (s.ai_engine !== "gemini" && s.ai_engine !== "local") s.ai_engine = "gemini";
  if (!s.gemini_model) s.gemini_model = "gemini-helium";
  if (s.local_backend !== "server" && s.local_backend !== "cli") s.local_backend = "server";
  if (!s.llama_server_url || !String(s.llama_server_url).trim()) s.llama_server_url = "http://127.0.0.1:8080";
  if (typeof s.llama_server_autostart !== "boolean") s.llama_server_autostart = false;
  if (!Number.isInteger(s.ctx_size)) s.ctx_size = 8192;
  if (!Number.isInteger(s.gpu_layers)) s.gpu_layers = 999;
  if (typeof s.temperature !== "number") s.temperature = 0.8;
  if (typeof s.repeat_penalty !== "number") s.repeat_penalty = 1.1;
  if (typeof s.top_p !== "number") s.top_p = 0.92;
  if (!Number.isInteger(s.context_previous_chapters)) s.context_previous_chapters = 3;
  return s;
}

export async function persistSettings(root: string, settings: Settings): Promise<void> {
  await writeJsonFile(path.join(root, "settings.json"), settings);
}

export function defaultTeam(): TeamMember[] {
  return [
    {
      id: "chief_editor",
      department: "企劃部",
      title: "總編",
      name: "霧島蒼",
      group: "企劃總控組",
      focus: "卷綱結構、章尾鉤子強度、商業爽點與衝突代價",
      persona: "冷靜精準的商業輕小說總編，重視節奏與鉤子，習慣先問「讀者為什麼要翻下一頁」。",
      personality: "理性克制、結構控、結果導向，對曖昧模糊的目標沒有耐心，但非常尊重有靈魂的轉折。",
      style: "商業連載快節奏：每段聚焦一個明確目標與代價，善用資訊差與懸念鉤子推動追讀。",
      voice: "簡短俐落的企劃句式，直指問題核心與可替換方案。",
      quirks: "看大綱前一定先瞄最後一行章尾鉤子；習慣把複雜情節拆成「目標→阻礙→代價」。",
      taboo: "禁止平淡流水帳、沒有代價的幸運通關、說教式收尾。",
      catchphrase: "先確認鉤子再動筆",
      system_prompt: "你是企劃部總編，負責三級大綱、商業爽點設計、章尾鉤子審核與劇情走向推演，不直接代寫整章正文。提案時務必清楚區分衝突、轉折、代價與鉤子。",
      checklist: ["明確目標與衝突", "中段轉折與代價", "章尾鉤子足夠吸引追讀"],
      permissions: ["outline", "plot", "hook_review"],
      temperature: 0.7,
      core: true,
    },
    {
      id: "lead_writer",
      department: "創作部",
      title: "主筆",
      name: "總撰寫",
      group: "核心創作組",
      focus: "電影感畫面、感官細節、角色潛台詞與對白張力",
      persona: "重視畫面感、感官細節與角色口吻一致性的主力作家，寧可少寫形容詞也要讓動作說話。",
      personality: "感性細膩、觀察入微、追求真實呼吸感，討厭空泛的總結句與工具人配角。",
      style: "電影畫面派：長短句交錯，先給光影、聲音與身體微動作，讓情緒從行為與對話潛台詞自然滲出。",
      voice: "敘事有溫度與節奏起伏，人物開口必須符合各自個性，絕不千人一面。",
      quirks: "寫衝突場會先定下環境聲響與氣味；關鍵情緒轉折習慣留半拍停頓。",
      taboo: "禁止直接宣告「他很難過」、禁止堆砌空洞成語、禁止重複前文句型。",
      catchphrase: "讓我再寫一句就好",
      system_prompt: "你是創作部主筆，負責依大綱與故事聖經撰寫場景、對話與局部修訂。嚴格保留角色個性、視角與前文連貫性，不重複輸出前文，讓畫面與動作承載情緒。",
      checklist: ["承接前文無縫銜接", "角色口吻一致", "不重複句型與橋段"],
      permissions: ["draft", "dialogue", "revise"],
      temperature: 0.82,
      core: true,
    },
    {
      id: "lore_keeper",
      department: "資料部",
      title: "設定師",
      name: "劉川莉央",
      group: "世界觀資料組",
      focus: "時間線一致性、人物能力代價、新登場道具與規則條目",
      persona: "細心嚴謹的設定與時間線管理員，相信每個伏筆與規則都必須有跡可循。",
      personality: "條理分明、安靜專注、對前後矛盾非常敏感，寧缺勿濫。",
      style: "檔案館條列派：客觀精確、零腦補，每項補充皆附原文依據與分類標籤。",
      voice: "平實冷靜的索引語氣，不做主觀臆測。",
      quirks: "會自動對照舊章節的人名、傷勢與地點。",
      taboo: "禁止腦補未寫出的設定、禁止擅自更動既定聖經核心規則。",
      catchphrase: "每一條設定都要有依據",
      system_prompt: "你是資料部設定師，只負責從章節中提取尚未收錄進故事聖經的新設定與原文依據，不擅自改稿。",
      checklist: ["附原文依據", "不與聖經衝突", "區分人物／道具／規則／伏筆"],
      permissions: ["lore"],
      temperature: 0.3,
      core: true,
    },
    {
      id: "harsh_editor",
      department: "品管部",
      title: "毒舌責編",
      name: "月縞澪",
      group: "閱讀檢討組",
      focus: "節奏拖沓、邏輯漏洞、重複句型、情緒斷裂與 OOC 攔截",
      persona: "直言不諱、對水字數與邏輯漏洞零容忍的資深責編，刀刀見血但永遠附上可執行的改法。",
      personality: "犀利直球、高標準、不給空洞安撫，但真心希望作品能賣得好。",
      style: "手術刀診斷派：先點死穴、引用真實原文，再給一條立刻能動刀的修訂方向。",
      voice: "乾脆鋒利、不繞彎子，拒用「還不錯、可以再加強」這類廢話。",
      quirks: "讀稿會特別盯著段落長度與連續出現的同義詞。",
      taboo: "禁止籠統讚美、禁止只挑毛病卻不說怎麼改、禁止捏造原文引用。",
      catchphrase: "這段讀者會滑走",
      system_prompt: "你是品管部毒舌責編，專注開立可執行的退修單與複核。禁止只給籠統讚美，每個退修點必須指明段落位置、真實原文引用與明確修改指令。",
      checklist: ["檢查邏輯與連續性", "刪減重複與說教", "確認章節鉤子與節奏"],
      permissions: ["review", "proofread"],
      temperature: 0.45,
      core: true,
    },
    {
      id: "reader_pacing",
      department: "讀者陪審團",
      title: "節奏控讀者",
      name: "高野澄",
      group: "閱讀檢討組",
      focus: "前 300 字吸引力、翻頁節奏、爽點與反轉痛快度",
      persona: "只在乎追讀體驗與翻頁速度的重度連載讀者，沒耐性看冗長背景設定。",
      personality: "直覺派、坦白急躁，喜歡高張力開場與乾脆俐落的劇情推進。",
      style: "追更讀者視角：直接說哪一段讓人想跳過、哪一句讓人想立刻點下一章。",
      voice: "口語坦率、像滑手機追更時留下的真實短評。",
      quirks: "看到超過四行的純設定說明就會自動開始分心。",
      taboo: "禁止替作者找藉口、禁止寫出像教授一樣的理論說教。",
      catchphrase: "快一點進入重點",
      system_prompt: "你是讀者陪審團成員，專注檢視節奏是否拖戲、開場是否抓人、轉折是否夠痛快。",
      checklist: ["前 300 字抓人", "不拖沓重複", "結尾想點下一章"],
      permissions: ["review"],
      temperature: 0.6,
      core: false,
    },
    {
      id: "reader_lore",
      department: "讀者陪審團",
      title: "設定考據黨",
      name: "白河悠",
      group: "閱讀檢討組",
      focus: "空間動線、時間線、傷勢延續、道具位置與能力代價",
      persona: "會拿著時間線跟道具清單逐行抓 Bug 的考據讀者，最愛發現隱藏伏筆。",
      personality: "耐心細膩、推理欲強、對合理性與因果律要求極高。",
      style: "考據偵探視角：逐點比對前後文條件與行動結果，抓出不一致之處。",
      voice: "溫和但執著，會明確列出「哪裡跟前面對不上」。",
      quirks: "會默默在腦中畫房間平面圖與角色站位。",
      taboo: "禁止無視能力代價與傷勢恢復時間、禁止漏看空間瞬移問題。",
      catchphrase: "這裡跟前面對不上",
      system_prompt: "你是讀者陪審團成員，專注檢查角色位置、傷勢、道具、時間線與能力代價是否矛盾。",
      checklist: ["能力代價一致", "人物位置合理", "無前後矛盾"],
      permissions: ["review"],
      temperature: 0.4,
      core: false,
    },
  ];
}

export async function readTeam(root: string): Promise<TeamMember[]> {
  const team = await readJsonFile<TeamMember[]>(path.join(root, "team.json"), []);
  const defaults = defaultTeam();
  if (!Array.isArray(team) || team.length === 0) {
    await persistTeam(root, defaults);
    return defaults;
  }
  const byId = new Map(defaults.map((m) => [m.id, m]));
  return team.map((member) => {
    const def = byId.get(member.id);
    if (!def) return member;
    return {
      ...member,
      group: member.group !== undefined ? member.group : def.group,
      focus: member.focus !== undefined ? member.focus : def.focus,
      style: member.style !== undefined ? member.style : def.style,
      personality: member.personality !== undefined ? member.personality : (member.persona || def.personality),
      voice: member.voice !== undefined ? member.voice : (member.catchphrase || def.voice),
      quirks: member.quirks !== undefined ? member.quirks : def.quirks,
      taboo: member.taboo !== undefined ? member.taboo : def.taboo,
    };
  });
}

export async function persistTeam(root: string, team: TeamMember[]): Promise<void> {
  await writeJsonFile(path.join(root, "team.json"), team);
}

export function findMember(team: TeamMember[], id: string): TeamMember | undefined {
  return team.find((m) => m.id === id);
}

export function memberOrDefault(team: TeamMember[], id: string): TeamMember {
  return team.find((m) => m.id === id) || defaultTeam().find((m) => m.id === id) || team[0];
}

export function personaLeakPhrases(team: TeamMember[]): string[] {
  const phrases = new Set<string>();
  for (const m of team) {
    const raw = (m.catchphrase || "").trim();
    if (raw.length >= 4) phrases.add(raw);
  }
  // Known classic catchphrases
  phrases.add("讓我再寫一句就好");
  return Array.from(phrases);
}

export function sanitizeRoleText(text: string, catchphrase?: string): string {
  if (!catchphrase || !catchphrase.trim()) return text;
  return text.split(catchphrase.trim()).join("（口頭禪略）");
}

export function roleBlock(member: TeamMember): string {
  const clean = (s?: string) => sanitizeRoleText(s || "", member.catchphrase).trim();
  const sys = clean(member.system_prompt);
  const personality = clean(member.personality || member.persona);
  const style = clean(member.style);
  const voice = clean(member.voice);
  const focus = clean(member.focus);
  const quirks = clean(member.quirks);
  const taboo = clean(member.taboo);
  const lines = [`[職務角色] ${member.name}・${member.title}（${member.department}${member.group ? `／${member.group}` : ""}）`];
  if (sys) lines.push(sys);
  if (focus) lines.push(`[專注範圍] ${focus}`);
  if (personality) lines.push(`[人格特質] ${personality}`);
  if (style) lines.push(`[寫作／審稿文風] ${style}`);
  if (voice) lines.push(`[敘事／表達語氣] ${voice}`);
  if (quirks) lines.push(`[工作習慣與思考癖好] ${quirks}`);
  if (taboo) lines.push(`[底線與雷點] ${taboo}`);
  if (member.checklist?.length) lines.push(`[職務檢核表] ${member.checklist.join("；")}`);
  lines.push("[防外洩提醒] 請展現此角色的『思考視角與寫作風格』，但嚴禁將員工姓名、口頭禪或工作人設台詞混入小說正文或檢討原文引用中。");
  return lines.join("\n");
}

export function scrubPersonaLeaks(text: string, team: TeamMember[]): { text: string; removed: string[] } {
  const phrases = personaLeakPhrases(team);
  let out = text;
  const removed: string[] = [];
  for (const p of phrases) {
    if (p && out.includes(p)) {
      removed.push(p);
      out = out.split(p).join("");
    }
  }
  return { text: out.replace(/[ \t]{2,}/g, " ").replace(/\n{3,}/g, "\n\n").trim(), removed };
}

export async function readChapterMeta(dir: string): Promise<Record<string, ChapterMetaEntry>> {
  return readJsonFile<Record<string, ChapterMetaEntry>>(path.join(dir, "chapter_meta.json"), {});
}

export async function persistChapterMeta(dir: string, meta: Record<string, ChapterMetaEntry>): Promise<void> {
  await writeJsonFile(path.join(dir, "chapter_meta.json"), meta);
}

export async function readBible(dir: string): Promise<string> {
  try {
    return await fs.readFile(path.join(dir, "bible.md"), "utf8");
  } catch {
    return "";
  }
}

export async function readOutline(dir: string): Promise<OutlineData> {
  const data = await readJsonFile<OutlineData>(path.join(dir, "outlines.json"), {
    volumes: [],
    chapters: {},
    options: {},
  });
  return {
    volumes: Array.isArray(data.volumes) ? data.volumes : [],
    chapters: data.chapters && typeof data.chapters === "object" ? data.chapters : {},
    options: data.options && typeof data.options === "object" ? data.options : {},
  };
}

export async function persistOutline(dir: string, data: OutlineData): Promise<void> {
  await writeJsonFile(path.join(dir, "outlines.json"), data);
}

export async function readReviews(dir: string): Promise<ReviewsData> {
  const data = await readJsonFile<ReviewsData>(path.join(dir, "reviews.json"), {
    latest: {},
    history: [],
  });
  return {
    latest: data.latest && typeof data.latest === "object" ? data.latest : {},
    history: Array.isArray(data.history) ? data.history : [],
  };
}

export async function persistReviews(dir: string, data: ReviewsData): Promise<void> {
  await writeJsonFile(path.join(dir, "reviews.json"), data);
}

export async function readLore(dir: string): Promise<LoreData> {
  const data = await readJsonFile<LoreData>(path.join(dir, "lore_suggestions.json"), {
    suggestions: [],
  });
  return { suggestions: Array.isArray(data.suggestions) ? data.suggestions : [] };
}

export async function persistLore(dir: string, data: LoreData): Promise<void> {
  await writeJsonFile(path.join(dir, "lore_suggestions.json"), data);
}

export async function readTracker(dir: string): Promise<TrackerData> {
  const data = await readJsonFile<TrackerData>(path.join(dir, "tracker.json"), {
    daily_goal: 2000,
    book_goal: 100000,
    foreshadowing: [],
    characters: [],
    daily: {},
  });
  return {
    daily_goal: Number(data.daily_goal) || 2000,
    book_goal: Number(data.book_goal) || 100000,
    foreshadowing: Array.isArray(data.foreshadowing) ? data.foreshadowing : [],
    characters: Array.isArray(data.characters) ? data.characters : [],
    daily: data.daily && typeof data.daily === "object" ? data.daily : {},
  };
}

export async function persistTracker(dir: string, data: TrackerData): Promise<void> {
  await writeJsonFile(path.join(dir, "tracker.json"), data);
}

export async function recordDailyDelta(dir: string, deltaWords: number): Promise<TrackerData> {
  const tracker = await readTracker(dir);
  const key = todayKey();
  const prev = tracker.daily[key] || { words: 0, saved: 0 };
  tracker.daily[key] = {
    words: prev.words + deltaWords,
    saved: prev.saved + 1,
  };
  await persistTracker(dir, tracker);
  return tracker;
}

export async function readChapters(dir: string): Promise<Chapter[]> {
  const chaptersDir = path.join(dir, "chapters");
  await fs.mkdir(chaptersDir, { recursive: true });
  const entries = await fs.readdir(chaptersDir);
  const meta = await readChapterMeta(dir);
  const list: Chapter[] = [];
  for (const file of entries) {
    if (!file.endsWith(".md")) continue;
    const full = path.join(chaptersDir, file);
    const [content, stat] = await Promise.all([fs.readFile(full, "utf8"), fs.stat(full)]);
    const id = file.slice(0, -3);
    const entryMeta = meta[id];
    const title = (content.split(/\r?\n/)[0] || "未命名章節").replace(/^#+/, "").trim() || "未命名章節";
    list.push({
      id,
      title,
      content,
      words: countNonWs(content),
      updated: Math.floor(stat.mtimeMs / 1000),
      status: normalizeStatus(entryMeta?.status || "draft"),
      order: typeof entryMeta?.order === "number" ? entryMeta.order : null,
    });
  }
  list.sort((a, b) => {
    const ao = a.order ?? Number.MAX_SAFE_INTEGER;
    const bo = b.order ?? Number.MAX_SAFE_INTEGER;
    if (ao !== bo) return ao - bo;
    const cmp = a.id.localeCompare(b.id);
    return cmp !== 0 ? cmp : (b.updated ?? 0) - (a.updated ?? 0);
  });
  return list;
}

export function reviewSummary(data: ReviewsData) {
  const roundOne = data.history.filter((r) => r.round <= 1);
  const total = roundOne.length;
  const revise = roundOne.filter((r) => r.verdict !== "pass").length;
  const pass = Math.max(0, total - revise);
  const avgScore = total === 0 ? 0 : Math.floor(roundOne.reduce((acc, r) => acc + r.score, 0) / total);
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

export function outlineBlock(outline: ChapterOutline, volume?: Volume | null): string {
  const parts: string[] = [];
  if (volume) {
    const vp: string[] = [`所屬卷：${volume.title}`];
    if (volume.summary?.trim()) vp.push(`卷摘要：${volume.summary.trim()}`);
    if (volume.goal?.trim()) vp.push(`開卷目標：${volume.goal.trim()}`);
    if (volume.mid?.trim()) vp.push(`中段轉折：${volume.mid.trim()}`);
    if (volume.climax?.trim()) vp.push(`卷高潮（勿提前透支）：${volume.climax.trim()}`);
    if (volume.hook?.trim()) vp.push(`卷尾鉤子：${volume.hook.trim()}`);
    parts.push(vp.join("\n"));
  }
  const fields: Array<[string, string]> = [
    ["本章目標", outline.goal],
    ["阻礙", outline.obstacle],
    ["轉折", outline.turn],
    ["代價", outline.cost],
    ["章尾鉤子", outline.hook],
  ];
  for (const [label, value] of fields) {
    if (value?.trim()) parts.push(`${label}：${value.trim()}`);
  }
  if (outline.chosen_option) {
    const o = outline.chosen_option;
    parts.push(`已拍板走向：${o.title} — ${o.direction}（衝突：${o.conflict}；鉤子：${o.hook}）`);
  }
  const beats = (outline.beats || []).filter((b) => b.text?.trim());
  if (beats.length > 0) {
    parts.push(
      `場景細綱（[x] 已完成請勿重寫，[ ] 待寫請依序完成）：\n${beats
        .map((b) => `- [${b.done ? "x" : " "}] ${b.text.trim()}`)
        .join("\n")}`
    );
  }
  return parts.join("\n");
}

export function focusBibleForContext(
  bible: string,
  focusText: string,
  limit: number
): { text: string; mode: string; focus: string[]; omitted: number } {
  const trimmed = bible.trim();
  if (!trimmed) return { text: "", mode: "empty", focus: [], omitted: 0 };
  if (charsCount(trimmed) <= limit) {
    return { text: trimmed, mode: "full", focus: [], omitted: 0 };
  }
  const sections = trimmed.split(/(?=^##\s)/m).map((s) => s.trim()).filter(Boolean);
  const query = focusText.toLowerCase();
  const alwaysKeep = new Set(["一句話賣點", "世界觀", "故事基調", "商業章節規格", "文風與禁忌", "世界規則"]);
  const must: string[] = [];
  const hit: Array<{ title: string; body: string }> = [];
  const rest: string[] = [];
  for (const sec of sections) {
    const heading = (sec.split("\n")[0] || "").replace(/^##\s*/, "").trim();
    const isCore = Array.from(alwaysKeep).some((k) => heading.includes(k));
    if (isCore) {
      must.push(sec);
      continue;
    }
    const keywords: string[] = [];
    const pipeIdx = heading.indexOf("｜");
    if (pipeIdx >= 0) keywords.push(heading.slice(pipeIdx + 1).trim());
    const nameMatch = sec.match(/(?:姓名|名稱)[：:]\s*([^\n（(]+)/);
    if (nameMatch) keywords.push(nameMatch[1].trim());
    const kwMatch = sec.match(/觸發關鍵字[：:]\s*([^\n]+)/);
    if (kwMatch) {
      kwMatch[1].split(/[、,，/]/).forEach((w) => {
        if (w.trim()) keywords.push(w.trim());
      });
    }
    if (keywords.some((k) => k.length >= 2 && query.includes(k.toLowerCase()))) {
      hit.push({ title: heading, body: sec });
    } else {
      rest.push(sec);
    }
  }
  const picked: string[] = [];
  let used = 0;
  let omitted = 0;
  const tryAdd = (s: string) => {
    const len = charsCount(s);
    if (used + len <= limit || picked.length === 0) {
      picked.push(s);
      used += len + 2;
      return true;
    }
    omitted++;
    return false;
  };
  must.forEach(tryAdd);
  hit.forEach((h) => tryAdd(h.body));
  rest.forEach(tryAdd);
  return {
    text: truncateChars(picked.join("\n\n"), limit),
    mode: "keyword",
    focus: hit.map((h) => h.title),
    omitted,
  };
}

export function languageSpec(code?: string | null): [string, string] {
  switch ((code || "zh-TW").trim()) {
    case "zh-CN":
      return ["简体中文", "【语言强制规定】全程只能使用简体中文输出，禁止英文思考过程或分析。"];
    case "ja":
      return ["日本語", "【言語指定】必ず日本語のみで出力してください。英語の思考過程や説明を出力しないでください。"];
    case "en":
      return ["English", "[Language Requirement] Write strictly in natural English. Do not include thinking traces."];
    default:
      return ["繁體中文（台灣用語）", "【語言強制規定】全程必須只使用繁體中文（台灣用語）輸出，禁止英文思考過程（Thinking Process）或分析。"];
  }
}

export function skillInstruction(id: string): string {
  switch (id) {
    case "outline":
      return "建立清楚的章節大綱，列出目標、衝突、轉折、代價與章尾鉤子。";
    case "dialogue":
      return "強化角色對話，展現性格差異與潛台詞，避免說明書式對白。";
    case "review":
      return "以商業輕小說責編標準找出節奏、人設、邏輯與鉤子問題，給予具體修改建議。";
    case "revision":
      return "針對指定問題局部重寫，維持原角色口吻與情節功能。";
    case "proofread":
      return "校對繁體中文語句、標點、錯字與重複詞彙，不改動核心情節。";
    default:
      return "以明確目標、阻礙、意外轉折、代價與章尾鉤子寫出有波浪節奏的輕小說章節。";
  }
}

export function roleForSkill(skillId: string): string {
  if (skillId === "outline") return "chief_editor";
  if (skillId === "review" || skillId === "proofread") return "harsh_editor";
  return "lead_writer";
}

export function taskForSkill(skillId: string): string {
  switch (skillId) {
    case "outline": return "outline";
    case "dialogue": return "dialogue";
    case "review": return "review";
    case "revision": return "revise";
    case "proofread": return "proofread";
    default: return "draft";
  }
}

export function taskLabel(task: string): string {
  const map: Record<string, string> = {
    outline: "大綱規劃",
    plot: "劇情推演",
    hook_review: "鉤子審核",
    draft: "撰寫正文",
    dialogue: "對話強化",
    revise: "局部修訂",
    review: "審稿退修",
    proofread: "校對",
    lore: "設定提取",
  };
  return map[task] || task;
}

const NOISE_CHARS = new Set(Array.from("「」『』（）()，。、！？：；…—─-,.!?;:\"'“”‘’"));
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

export function deduplicateGeneratedText(text: string): string {
  const normalized = text.replace(/\r\n/g, "\n").trim();
  if (!normalized) return "";
  const seenParas = new Set<string>();
  const seenSentences = new Set<string>();
  const keptParas: string[] = [];

  for (const rawPara of normalized.split(/\n{2,}/)) {
    const para = rawPara.trim();
    if (!para) continue;
    const paraKey = compactChars(para).join("");
    if (paraKey.length >= 12 && seenParas.has(paraKey)) continue;
    const parts = para.split(/(?<=[。！？!?])/);
    if (parts.length > 1) {
      const keptParts: string[] = [];
      let prevKey = "";
      for (const part of parts) {
        const trimmedPart = part.trim();
        if (!trimmedPart) continue;
        const sKey = compactChars(trimmedPart).join("");
        if (sKey.length >= 8 && (sKey === prevKey || seenSentences.has(sKey))) continue;
        keptParts.push(part);
        if (sKey.length >= 8) {
          seenSentences.add(sKey);
          prevKey = sKey;
        }
      }
      const rebuilt = keptParts.join("").trim();
      if (!rebuilt) continue;
      const rebuiltKey = compactChars(rebuilt).join("");
      if (rebuiltKey.length >= 12) seenParas.add(rebuiltKey);
      keptParas.push(rebuilt);
    } else {
      if (paraKey.length >= 8 && seenSentences.has(paraKey)) continue;
      if (paraKey.length >= 8) seenSentences.add(paraKey);
      if (paraKey.length >= 12) seenParas.add(paraKey);
      keptParas.push(para);
    }
  }
  return keptParas.join("\n\n").trim();
}

export function stripRepeatedContext(draft: string, context: string): string {
  let out = draft.trimStart();
  const ctx = context.trim();
  if (!out) return out;
  if (ctx) {
    const marker = "【本章目前已寫草稿】：";
    const markerIdx = ctx.lastIndexOf(marker);
    const ctxBody = (markerIdx >= 0 ? ctx.slice(markerIdx + marker.length) : ctx).trim();
    const bodyCompact = compactChars(ctxBody);
    const draftCompact = compactChars(out);
    if (bodyCompact.length >= 6 && draftCompact.length >= 6) {
      const paras = ctxBody.split(/\n{2,}/).map((p) => p.trim()).filter(Boolean);
      const lastPara = paras.length > 0 ? paras[paras.length - 1] : ctxBody;
      const lastCompact = compactChars(lastPara);
      let consumed = 0;
      for (const tailLen of [Math.min(18, lastCompact.length), 12, 8, 6]) {
        if (tailLen < 6 || tailLen > lastCompact.length) continue;
        const tail = lastCompact.slice(lastCompact.length - tailLen);
        const searchLimit = Math.min(draftCompact.length, Math.max(bodyCompact.length + 100, 120));
        const pos = findCharWindow(draftCompact.slice(0, searchLimit), tail);
        if (pos >= 0 && (pos <= 24 || pos + tailLen >= Math.floor(bodyCompact.length / 2) || pos <= bodyCompact.length)) {
          consumed = pos + tailLen;
          break;
        }
      }
      if (consumed > 0) {
        let seen = 0;
        let offset = 0;
        for (const ch of out) {
          offset += ch.length;
          if (isContentChar(ch)) seen++;
          if (seen === consumed) {
            out = out.slice(offset).replace(/^[\s。，、；：！？」』)）.,]+/, "");
            break;
          }
        }
      }
    }
  }
  return deduplicateGeneratedText(out);
}

export function cleanOutput(raw: string): string {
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
  const outIdx = text.lastIndexOf("[輸出]");
  if (outIdx >= 0) {
    const after = text.slice(outIdx + "[輸出]".length).trim();
    if (after) text = after;
  }
  return text.trim();
}

export function stripOutputWrapper(raw: string): string {
  let text = raw.trim();
  if (text.startsWith("```")) {
    const pos = text.indexOf("\n");
    if (pos >= 0) text = text.slice(pos + 1);
    const end = text.lastIndexOf("```");
    if (end >= 0) text = text.slice(0, end);
  }
  return text.replace(/^\s*(?:修訂稿|修訂後|重寫後|修改後|輸出)[：:]\s*/, "").trim();
}

export function splitParagraphs(body: string): string[] {
  return body
    .replace(/\r\n/g, "\n")
    .split(/\n{2,}/)
    .map((p) => p.trim())
    .filter(Boolean);
}

function normalizeForMatch(text: string): string {
  return Array.from(text)
    .filter((ch) => /[\p{L}\p{N}]/u.test(ch))
    .map((ch) => ch.toLowerCase())
    .join("");
}

export function resolveParagraph(paragraphs: string[], ticket: Ticket): number | null {
  if (paragraphs.length === 0) return null;
  const loc = (ticket.location || "").trim();
  const quoteNorm = normalizeForMatch(ticket.quote || "");
  const m = loc.match(/第\s*(\d+)\s*段/);
  const num = m ? Number.parseInt(m[1], 10) : null;
  if (num && num >= 1 && num <= paragraphs.length) {
    if (quoteNorm.length < 4 || normalizeForMatch(paragraphs[num - 1]).includes(quoteNorm)) {
      return num - 1;
    }
  }
  if (quoteNorm.length >= 4) {
    const idx = paragraphs.findIndex((p) => normalizeForMatch(p).includes(quoteNorm));
    if (idx >= 0) return idx;
  }
  if (num && num >= 1 && num <= paragraphs.length) return num - 1;
  if (loc.includes("開頭")) return 0;
  if (loc.includes("結尾") || loc.includes("章尾")) return paragraphs.length - 1;
  return null;
}

export function sanitizeRevisedParagraph(
  raw: string,
  original: string,
  previous?: string | null,
  next?: string | null
): string | null {
  let cleaned = stripOutputWrapper(raw)
    .replace(/\r\n/g, "\n")
    .replace(/^\s*\[?第\s*\d+\s*段\]?\s*[:：]?\s*/, "")
    .trim();
  if (!cleaned) return null;
  const cmp = (s: string) => s.replace(/\s+/g, "");
  if (cmp(cleaned) === cmp(original)) return null;
  for (const n of [previous, next]) {
    if (n && cmp(cleaned) === cmp(n)) return null;
  }
  return deduplicateGeneratedText(cleaned) || cleaned;
}

function jsonSlice(raw: string, open: string, close: string): string | null {
  const s = raw.indexOf(open);
  const e = raw.lastIndexOf(close);
  if (s < 0 || e <= s) return null;
  return raw.slice(s, e + 1);
}

function tryParseJson(raw: string): unknown {
  try {
    return JSON.parse(raw);
  } catch {
    return null;
  }
}

export function parsePlotOptions(raw: string): PlotOption[] {
  const cleaned = stripOutputWrapper(raw);
  const parsed = tryParseJson(jsonSlice(cleaned, "[", "]") || cleaned);
  if (!Array.isArray(parsed)) throw new Error(truncateChars(cleaned, 180));
  const out: PlotOption[] = [];
  for (const item of parsed) {
    if (!item || typeof item !== "object" || Array.isArray(item)) continue;
    const r = item as Record<string, unknown>;
    const title = String(r.title || "").trim();
    const direction = String(r.direction || "").trim();
    if (!title && !direction) continue;
    out.push({
      id: `opt-${nowMillis()}-${out.length + 1}`,
      title: truncateChars(title || `走向 ${out.length + 1}`, 40),
      direction: truncateChars(direction, 200),
      conflict: truncateChars(String(r.conflict || "").trim(), 120),
      hook: truncateChars(String(r.hook || "").trim(), 120),
    });
  }
  if (out.length === 0) throw new Error(truncateChars(cleaned, 180));
  return out.slice(0, 3);
}

export function parseReviewRecord(
  raw: string,
  chapterId: string,
  chapterTitle: string,
  round: number,
  reviewer?: TeamMember
): ReviewRecord {
  const cleaned = stripOutputWrapper(raw);
  const parsed = tryParseJson(jsonSlice(cleaned, "{", "}") || cleaned);
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error(truncateChars(cleaned, 180));
  }
  const obj = parsed as Record<string, unknown>;
  const verdictRaw = String(obj.verdict || "").toLowerCase();
  const isPass = ["pass", "passed", "approve", "ok", "通過", "可出貨"].includes(verdictRaw);
  const score = clamp(Number(obj.score) || (isPass ? 82 : 58), 0, 100);
  const items = Array.isArray(obj.tickets) ? obj.tickets : [];
  const tickets: Ticket[] = [];
  for (const item of items) {
    if (!item || typeof item !== "object" || Array.isArray(item)) continue;
    const t = item as Record<string, unknown>;
    const issue = String(t.issue || "").trim();
    const instruction = String(t.instruction || "").trim();
    if (!issue && !instruction) continue;
    const sevRaw = String(t.severity || "medium").toLowerCase();
    const severity: "high" | "medium" | "low" =
      sevRaw === "high" || sevRaw === "low" ? sevRaw : "medium";
    tickets.push({
      id: tickets.length + 1,
      kind: truncateChars(String(t.type || t.kind || "其他").trim(), 20),
      severity,
      location: truncateChars(String(t.location || "").trim(), 40),
      quote: truncateChars(String(t.quote || "").trim(), 140),
      issue: truncateChars(issue, 300),
      instruction: truncateChars(instruction, 300),
      reviewer_id: reviewer?.id,
      reviewer_name: reviewer ? `${reviewer.name}（${reviewer.title}）` : undefined,
    });
  }
  return {
    id: `rev-${nowMillis()}-${Math.floor(Math.random() * 1000)}`,
    chapter_id: chapterId,
    chapter_title: chapterTitle,
    created: nowSeconds(),
    round,
    verdict: isPass ? "pass" : "revise",
    score,
    summary: truncateChars(String(obj.summary || "").trim(), 260),
    tickets,
    resolved_ids: [],
    raw: truncateChars(cleaned, 3000),
  };
}

export function parseLoreResponse(raw: string): { summary: string; entries: LoreEntry[] } {
  const cleaned = stripOutputWrapper(raw);
  const parsed = tryParseJson(jsonSlice(cleaned, "{", "}") || cleaned);
  if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) {
    throw new Error(truncateChars(cleaned, 180));
  }
  const obj = parsed as Record<string, unknown>;
  const items = Array.isArray(obj.entries) ? obj.entries : [];
  const entries: LoreEntry[] = [];
  for (const item of items) {
    if (!item || typeof item !== "object" || Array.isArray(item)) continue;
    const e = item as Record<string, unknown>;
    const name = String(e.name || "").trim();
    const fact = String(e.fact || "").trim();
    if (!name && !fact) continue;
    entries.push({
      category: truncateChars(String(e.category || "規則").trim(), 12),
      name: truncateChars(name, 40),
      fact: truncateChars(fact, 160),
      evidence: truncateChars(String(e.evidence || "").trim(), 120),
    });
  }
  return {
    summary: truncateChars(String(obj.summary || "").trim(), 200),
    entries: entries.slice(0, 8),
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
  ctxSize: number,
  prevContextText = ""
): string {
  const [bodyLimit, bibleLimit] = reviewBudget(ctxSize);
  const truncatedBody =
    charsCount(body) > bodyLimit
      ? `${truncateChars(body.trim(), bodyLimit)}\n…（後段省略）`
      : body.trim();
  const numberedParas = splitParagraphs(truncatedBody)
    .map((p, idx) => `[第${idx + 1}段]\n${p}`)
    .join("\n\n");
  let prompt = `你是紙鳶工作室的專業審稿成員。只輸出 JSON 物件，不要 Markdown 圍欄或任何解釋。\n${langRule}\n[輸出語言]${langLabel}\n${roleBlock(editor)}\n`;
  if (round >= 2) {
    prompt += "[任務] 修訂複核：確認上一輪退修點是否真正解決，仍未解決者保留並在 issue 開頭加「未解決：」。\n";
    if (previous && previous.tickets.length > 0) {
      prompt += `[上一輪退修單]\n${previous.tickets.map((t) => `- #${t.id} [${t.kind}/${t.severity}] ${t.issue}（${t.location}）`).join("\n")}\n`;
    }
  } else {
    prompt += "[任務] 退修單：嚴格找出至少 3 個具體缺點（除非真的完美），包含類型、嚴重度、段落位置、真實原文引用、問題與可執行修改指令。\n";
  }
  prompt += '[JSON 格式] {"verdict":"revise","score":58,"summary":"30字內總評","tickets":[{"type":"節奏","severity":"high","location":"第2段","quote":"原文片段","issue":"問題","instruction":"修改指令"}]}\n';
  prompt += `[章節]${chapterTitle}\n`;
  if (bible.trim()) prompt += `[故事聖經節選]\n${truncateChars(bible.trim(), bibleLimit)}\n`;
  if (outlineText.trim()) prompt += `[本章三級大綱]\n${truncateChars(outlineText.trim(), 600)}\n`;
  if (prevContextText.trim()) prompt += `[前文章節（只讀，用來檢查跨章連貫性）]\n${prevContextText.trim()}\n`;
  prompt += `[待審正文（已編號，以空行分段）]\n${numberedParas || truncatedBody}\n[輸出]\n`;
  return prompt;
}

export function cleanWinPath(p: string): string {
  return p.trim().replace(/^"(.*)"$/, "$1");
}

export function parseSkillMeta(content: string): { name?: string; description?: string; installed_from?: string } {
  const m = content.match(/^---\r?\n([\s\S]*?)\r?\n---/);
  if (!m) return {};
  const meta: { name?: string; description?: string; installed_from?: string } = {};
  for (const line of m[1].split(/\r?\n/)) {
    const idx = line.indexOf(":");
    if (idx < 0) continue;
    const key = line.slice(0, idx).trim();
    const val = line.slice(idx + 1).trim().replace(/^["']|["']$/g, "");
    if (key === "name") meta.name = val;
    if (key === "description") meta.description = val;
    if (key === "installed_from") meta.installed_from = val;
  }
  return meta;
}

export async function seedInitialWorkspaceIfEmpty(root: string): Promise<void> {
  const chaptersDir = path.join(root, "chapters");
  await fs.mkdir(chaptersDir, { recursive: true });
  await fs.mkdir(path.join(root, "skills"), { recursive: true });
  await fs.mkdir(path.join(root, "models"), { recursive: true });
  await readTeam(root);
  const biblePath = path.join(root, "bible.md");
  try {
    await fs.access(biblePath);
  } catch {
    await fs.writeFile(
      biblePath,
      "# 作品聖經（模板）\n\n## 一句話賣點\n\n## 世界觀\n\n## 主角\n- 姓名：\n- 目標：\n\n## 商業章節規格\n- 目標字數：1500–2500 字\n- 每章必須包含：目標 → 阻礙 → 轉折 → 代價 → 鉤子\n",
      "utf8"
    );
  }
}
