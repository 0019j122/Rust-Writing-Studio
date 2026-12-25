# 紙鳶 Studio — Rust Writing Studio

以 Rust、Axum 打造的本機輕小說工作室網頁。提供章節編輯、閱讀與編輯流程、GGUF 本機生成、Obsidian Markdown 互通，以及可自訂的 Markdown Skills。

## 啟動

需要 Rust stable 與 Cargo：

```bash
cargo run -- web 127.0.0.1:3000
```

瀏覽 `http://127.0.0.1:3000`。Windows 可執行 `run-server.bat`。預設工作室資料儲存在 `studio-data/`，可用 `STUDIO_DATA_DIR` 環境變數指定其他目錄。

## 工作室功能

- **章節寫作**：建立、修改及保存 Markdown 章節；稿件存於 `studio-data/chapters/`。
- **工作室編制**：閱讀檢討組、編輯部及總撰寫分工。
- **閱讀與檢討**：第一輪閱讀檢查、第二輪意見彙整、定稿檢查；需載入 GGUF 模型。
- **GGUF 生成**：指定既有 `.gguf` 檔案路徑，或上傳至 `studio-data/models/`。需另外安裝含 CUDA、Metal 或 Vulkan GPU 後端的 `llama.cpp`，並確保啟動工作室時 `llama-cli` 可從 `PATH` 執行；也可在「模型與知識庫」填執行檔完整路徑。預設 `-ngl 999` 會要求盡量將模型層卸載至 GPU。VRAM 不足時調低 GPU 層數可讓剩餘層使用主記憶體/CPU；要避免 CPU 回退，模型與 KV 快取需能完整放入 VRAM。生成使用本機 `llama-cli`，不呼叫雲端模型 API。
- **檢討與修訂**：閱讀與檢討頁可執行「檢討 → 修訂 → 複核」三階段流程；修訂稿只會放入寫作台草稿，不會自動覆寫原稿，確認後再手動儲存。
- **Obsidian**：設定 Vault 資料夾後，可瀏覽並匯入 Markdown 筆記，或將稿件匯出至 Vault 的 `Rust Writing Studio/` 資料夾。
- **Skills**：使用內建章節生成、長篇大綱、對話、審稿和校對流程；也可新增 Markdown Skill，內容存於 `studio-data/skills/`。

任何浪漫或親密情節的角色必須明確成年且彼此合意；不支援未成年人性化內容、強迫或剝削。生成提示使用通用輕小說技巧，不仿寫特定在世作家的獨特文風。

## 資料與注意事項

- 模型路徑、Obsidian Vault 路徑設定存於 `studio-data/settings.json`。
- 模型上傳上限為 20 GB；本機指定模型路徑可避免複製大型檔案。
- 預設只監聽 `127.0.0.1`。不要在未加入身分驗證與傳輸保護時，將服務公開到不受信任的網路。
- 傳統命令列小說專案指令尚未在目前版本重建；目前提供的是網頁工作室。

## API

- `GET /api/health`：服務狀態
- `GET /api/workspace`：工作室章節、成員與設定
- `POST /api/chapter`、`PUT /api/chapter/{id}`：建立與保存章節
- `POST /api/model/select`、`POST /api/model/upload`：設定或上傳 GGUF
- `POST /api/generate`：本機模型生成
- `POST /api/vault`、`GET /api/vault/notes`、`POST /api/vault/import`、`POST /api/vault/export`：Obsidian 互通
- `GET /api/skills`、`POST /api/skills`：列出與新增 Skills
