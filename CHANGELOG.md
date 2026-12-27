# Changelog

## v0.2.0 — 雙引擎 AI 寫作工作室升級版（2026-12-27）

### 新增
- **伺服器端 Gemini 部門級路由引擎**：依企劃部（總編 `medium`）、創作部（主筆 `low`）、品管部（毒舌責編 `high`）、資料部（設定師 `gemini-3.5-flash-lite` / `minimal`）分配模型與思考深度。
- **嚴格 JSON Schema 結構化輸出**：劇情推演（`/api/plot/options`）、退修單審稿（`/api/review/tickets`）、設定提取（`/api/lore/extract`）改用結構化輸出，降低解析失敗與空回傳。
- **AI 引擎總控台與即時連線測試**：於「模型與硬體」頁新增引擎切換、主力模型選擇、四部門路由檢視、最近一次 AI 執行摘要，以及 `POST /api/ai/test` 即時延遲測試。
- **版本與健康狀態端點強化**：`GET /api/health` 回傳 `version` 與目前啟用引擎 `engine`。

### 改進與修正
- **後端遷移至 Node.js 22 / Express / TypeScript**：取代舊版 Rust/Axum 與 `run-server.bat`，保留完整工作室資料結構、初始範本匯入與本機 `llama-cli` / GGUF 相容模式。
- **安全與 Repo 整潔**：補齊 `.gitignore`（排除 `node_modules/`、`.env*`、`dist/`、`*.log`），`GEMINI_API_KEY` 僅由伺服器端環境變數讀取。
- **文案與互動細節修正**：移除雙重忙碌提示、將殘留的舊版「本機模型生成中／忙碌中」統一改為雙引擎提示，並將執行模型與耗時顯示於生成通知與總控台。
- **文件更新**：重寫 `README.md` 以符合現行架構、啟動方式與完整 API 清單。

## v0.1.0 — 初始版本（Rust / Axum 本機版）
- 建立紙鳶 Studio 基礎頁面、章節寫作、故事聖經、三級大綱、退修單審稿流程、團隊編制、Obsidian 互通與 Skills 工具箱。
