# 紙鳶 Studio — 輕小說寫作工作室 (`v0.2.0`)

以 **Node.js 22 / Express / TypeScript** 驅動、採 **雙引擎 AI 調度架構** 的輕小說寫作工作室公司系統。整合章節寫作、故事聖經、三級大綱、毒舌責編退修單流程、製作看板／SOP、團隊編制、Obsidian Vault 互通與自訂 Skills。

## 核心升級（v0.2.0）

- **部門級 AI 引擎路由（預設 Gemini Interactions API）**：告別全廠共用單一 4B 小模型，依職務分配模型與推理深度：
  - **企劃部・總編**：主力模型 / `thinking_level: medium` — 卷綱、章綱與 3 條劇情走向推演（JSON Schema）
  - **創作部・主筆**：主力模型 / `thinking_level: low` — 低延遲場景撰寫與局部段落重寫
  - **品管部・毒舌責編**：主力模型 / `thinking_level: high` — 深度退修單審稿、連續性查核與複核（JSON Schema）
  - **資料部・設定師**：`gemini-3.5-flash-lite` / `thinking_level: minimal` — 快速提取新設定並附原文依據（JSON Schema）
- **雙引擎相容模式**：保留本機 `llama-cli` / GGUF 設定與參數預設（`ctx-size`、`-ngl`、`temperature`、`repeat_penalty`、`top_p`），可於「模型與硬體 → AI 引擎總控台」隨時切換。
- **即時連線測試與執行透明化**：支援一鍵測試引擎延遲與狀態，並於總控台與通知列顯示最近一次執行的模型、思考深度與耗時。
- **伺服器端金鑰託管**：`GEMINI_API_KEY` 僅透過後端環境變數讀取，前端不包含任何金鑰輸入欄位。

## 啟動方式

需要 Node.js 22+ 與 npm：

```bash
npm install
cp .env.example .env   # 填入 GEMINI_API_KEY（若要使用雲端 Gemini 引擎）
npm run dev            # 開發啟動：http://localhost:3000
```

正式環境建置與啟動：

```bash
npm run build
npm start
```

環境變數（見 `.env.example`）：
- `GEMINI_API_KEY`：伺服器端 Gemini API 金鑰（選填；未設定時仍可使用本機 GGUF 模式）
- `PORT`：服務連接埠（預設 `3000`）
- `STUDIO_DATA_DIR`：工作室資料儲存目錄（預設 `studio-data/`）

## 工作室模組

- **工作室總覽**：全書出貨進度、今日產出字數、故事聖經與目前 AI 引擎就緒狀態。
- **章節寫作**：Markdown 章節管理（草稿／待檢討／定稿）、章綱自動注入、分段生成與「還原生成前」。
- **三級大綱**：總綱（聖經）→ 卷綱 → 章綱，支援總編推演 3 個劇情走向與鉤子審核。
- **故事聖經**：鎖定世界觀、角色規則與禁忌，並支援設定師提取提案審核回寫。
- **閱讀與檢討**：毒舌責編開立退修單 → 勾選局部重寫 → 複核修訂稿（不覆寫原稿）。
- **製作看板 / SOP**：每日生產目標、7 日字數追蹤、伏筆／角色狀態表與六道出貨品質閘門。
- **工作室編制**：四部門核心成員與擴編人員管理、職務權限矩陣。
- **模型與硬體**：AI 引擎總控台、部門路由檢視、連線測試、本機 GGUF 管理與 Obsidian Vault 備份互通。
- **Skills 工具箱**：內建章節／大綱／對話／審稿／修訂／校對，並支援自訂 Markdown Skill。

任何浪漫或親密情節的角色必須明確成年且彼此合意；不支援未成年人性化內容、強迫或剝削。

## 主要 API

- `GET /api/health`：服務狀態、版本與目前啟用引擎
- `GET /api/workspace`：章節、成員、設定、故事聖經、大綱、追蹤與 `ai_status`
- `POST /api/ai/test`：測試目前 AI 引擎連線與延遲
- `POST /api/settings/runtime`：更新 `ai_engine`、`gemini_model` 與本機推論參數
- `POST /api/generate`：依角色與 Skill 生成章節內容（回傳 `meta` 執行摘要）
- `POST /api/plot/options`：總編結構化推演劇情走向
- `POST /api/review/tickets`、`POST /api/review/revise`：結構化退修單審稿與局部重寫
- `POST /api/lore/extract`、`POST /api/lore/commit`：設定師提取與審核回寫
- `POST /api/chapter`、`PUT /api/chapter/:id`、`DELETE /api/chapter/:id`、`POST /api/chapter/:id/status`
- `GET/PUT /api/bible`、`POST /api/model/select`、`POST /api/model/upload`
- `POST /api/vault`、`GET /api/vault/notes`、`POST /api/vault/import`、`POST /api/vault/export`
- `GET /api/skills`、`POST /api/skills`、`POST /api/skills/install`
