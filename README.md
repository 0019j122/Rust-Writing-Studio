# Rust Writing Studio

Rust 製作的輕量小說寫作工作室，用終端建立章節、整理大綱與查看進度。

## 快速開始

啟動瀏覽器介面：

```bash
cargo run
# 或指定網址
cargo run -- web 127.0.0.1:3000
```

然後開啟 `http://127.0.0.1:3000`。

網頁版可從左側建立及切換專案資料夾、瀏覽各章節；選取章節即可查看與修改，生成時會將目前正文帶入上下文，生成結果也能加入章節。角色名單和流程階段都能新增、編輯指派或移除。快速生成會要求選擇流程階段與該階段負責人，結果追加至 `manuscript/workflow-drafts.md`。主工作室支援直接輸入 GGUF 模型路徑，也可在「GGUF 模型」頁上傳模型至目前專案。

## 傳統指令

```bash
cargo run -- init
cargo run -- chapter "序章：相遇"
cargo run -- status
```

預設寫作資料放在 `manuscript/`：

- `outline.md`：故事大綱與章節規劃
- `chapters/`：章節 Markdown 檔案
- `notes/`：角色、設定與靈感筆記

## 指令

- `init [資料夾]`：建立新的寫作工作室
- `chapter "章節標題" [資料夾]`：建立章節並加入章節清單
- `status [資料夾]`：統計章節與字數
- `model load "模型.gguf" [--gpu-layers 0]`：載入並驗證 GGUF 模型
- `model generate "模型.gguf" "角色" "提示詞" [--gpu-layers 0] [--ctx 4096] [--tokens 512]`：載入模型並生成稿件片段
- `agents [資料夾]`：建立並列出工作室角色設定
- `workflow [資料夾]`：建立標準六階段寫作流程
