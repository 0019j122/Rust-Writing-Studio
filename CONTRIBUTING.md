# 貢獻指南

感謝你願意改進紙鳶 Studio。這個專案以 Rust 為主線，前端是內嵌在 `web/index.html` 的無建置流程 SPA。

## 開發環境

- Rust stable（支援 edition 2024，建議 1.85 以上）與 Cargo。
- 不需要 Node.js／npm；舊有 TypeScript 後端已移除。

```bash
cargo test
cargo build
STUDIO_NO_BROWSER=1 cargo run -- demo 127.0.0.1:3000
```

- 平日開發請用 `STUDIO_DATA_DIR` 指向獨立資料夾，或使用 `demo` 模式（`.demo-studio/`），不要直接拿自己的 `studio-data/` 做破壞性測試。
- `studio-data/`、`.demo-studio/`、`settings.json`、模型檔與日誌都已 gitignore；請勿強制加入版本庫。
- 若需要模擬外部 API，請在測試裡用 `tokio::net::TcpListener` 起本機 mock，不要呼叫真實供應商。

## 送出 PR 前

1. `cargo test` 全部通過。
2. 有新增行為時補上對應測試；純前端改動請描述你手動驗證過的流程與瀏覽器。
3. 不要提交任何 API Key、真實創作文稿或 `studio-data/` 內容。
4. 保持變更聚焦：一個 PR 解決一件事，並在說明中寫清楚「為什麼」與「怎麼驗證」。
5. 不要仿寫特定在世作家文風，也不要加入未成年人性化、強迫或剝削內容。

## 回報問題

請使用 GitHub Issue 樣板，附上：

- 重現步驟與預期／實際結果。
- 作業系統、Rust 版本、使用的引擎（本機或外部 API；**不要貼出 API Key**）。
- 相關日誌或畫面截圖（請先遮罩個資與金鑰）。

安全性問題請不要開公開 issue，改依 [SECURITY.md](SECURITY.md) 回報。

## 提交訊息

建議使用簡短前綴，例如：

- `feat(api): ...`
- `fix(review): ...`
- `docs: ...`
- `refactor(ui): ...`

提交前請確認 `git status` 沒有不小心加入 `studio-data/`、`settings.json` 或 `.env`。
