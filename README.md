# 紙鳶 Studio — Rust Writing Studio

以 Rust、Axum 打造的本機輕小說工作室網頁。定位是「小團隊 + 爛機器也能穩定出貨」的單機寫作產線：章節管理、故事聖經、8GB VRAM 友善的本機 GGUF 生成、檢討修訂流程、Obsidian 互通、可自訂 Skills。

## 啟動

需要 Rust stable 與 Cargo：

```bash
cargo run -- web 127.0.0.1:3000
```

瀏覽 `http://127.0.0.1:3000`。Windows 可執行 `run-server.bat`。預設工作室資料儲存在 `studio-data/`，可用 `STUDIO_DATA_DIR` 環境變數指定其他目錄。

## 8GB / 28GB 單機建議（老闆現實版）

- **模型**：優先 4B（Q4_K_M / Q6_K）。8GB VRAM 不要硬上 7B+ 長上下文。
- **推論**：`ctx-size 8192` 起步、`-ngl 999` 盡量全 GPU；爆 VRAM/逾時就降到 `ctx 4096`。
- **生成策略**：每次 600–1200 字分段續寫，不要一次要 4000 字。品質靠「故事聖經 + 前文尾段 + 人工修稿」。
- **出貨節奏**：單機務實 1 章/日（1500–2500 字定稿），先穩定再加速。
- **後端保護**：生成使用 prompt 檔案模式（避免長提示命令列炸掉）、300 秒逾時、可調 temp/repeat/top_p/ctx。

## 工作室功能

- **章節寫作**：Markdown 章節存於 `studio-data/chapters/`，支援草稿/待檢討/定稿狀態。
- **故事聖經**：`studio-data/bible.md`，生成時自動注入（節選），鎖定角色/世界觀/禁忌/章節規格。
- **製作看板/SOP**：網頁內建 8GB 單機生產流程與硬體守則。
- **GGUF 生成**：本機 `llama-cli`（CUDA/Metal/Vulkan），不呼叫雲端 API。可設定模型路徑、llama-cli 路徑、GPU 層數、ctx、溫度、repeat penalty、top_p。
- **檢討與修訂**：`檢討 → 修訂 → 複核` 三階段；修訂稿只進草稿，不覆寫原稿。
- **Obsidian**：匯入 Vault Markdown，或匯出到 Vault 的 `Rust Writing Studio/`。
- **Skills**：內建章節/大綱/對話/審稿/修訂/校對，可新增 Markdown Skill（`studio-data/skills/`）。

任何浪漫或親密情節的角色必須明確成年且彼此合意；不支援未成年人性化內容、強迫或剝削。生成提示使用通用輕小說技巧，不仿寫特定在世作家的獨特文風。

## 資料與注意事項

- 設定存於 `studio-data/settings.json`；章節狀態存於 `studio-data/chapter_meta.json`；故事聖經存於 `studio-data/bible.md`。
- 模型上傳上限 20 GB；建議直接填本機路徑避免複製大檔。
- 預設只監聽 `127.0.0.1`。不要在未加入身分驗證與傳輸保護時公開到不受信任網路。

## API

- `GET /api/health`：服務狀態
- `GET /api/workspace`：章節、成員、設定、故事聖經
- `POST /api/chapter`、`PUT /api/chapter/{id}`、`DELETE /api/chapter/{id}`：章節 CRUD
- `POST /api/chapter/{id}/status`：更新章節狀態（draft/review/final）
- `GET/PUT /api/bible`：讀寫故事聖經
- `POST /api/model/select`、`POST /api/model/upload`：設定或上傳 GGUF
- `POST /api/settings/runtime`：設定 llama-cli / GPU 層數 / ctx / temp / repeat / top_p
- `POST /api/generate`：本機模型生成（含 300 秒逾時）
- `POST /api/vault`、`GET /api/vault/notes`、`POST /api/vault/import`、`POST /api/vault/export`：Obsidian 互通
- `GET /api/skills`、`POST /api/skills`：列出與新增 Skills
