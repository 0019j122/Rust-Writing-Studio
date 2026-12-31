# 紙鳶 Studio · Rust Writing Studio

**把一個人的靈感，變成一間能穩定出貨的寫作工作室。**

紙鳶 Studio 是一套本地優先（local-first）的繁體中文長篇／輕小說寫作工作室：以 **Rust + Axum** 打造，前端直接內嵌在執行檔中。它把「故事聖經 → 三級大綱 → 章節寫作 → 陪審團檢討 → 局部重寫 → 定稿 → 營運追蹤」串成一條可重複的產線，而不是又一個只會續寫的聊天框。

[![CI](https://github.com/0019j122/Rust-Writing-Studio/actions/workflows/ci.yml/badge.svg)](https://github.com/0019j122/Rust-Writing-Studio/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-stable-000000?logo=rust&logoColor=white)](Cargo.toml)
[![Axum](https://img.shields.io/badge/Axum-0.8-5c7a6b)](Cargo.toml)
[![PRs Welcome](https://img.shields.io/badge/PRs-welcome-brightgreen.svg)](CONTRIBUTING.md)

[English](README.en.md) · [完整功能總覽](docs/FEATURES.zh-TW.md) · [貢獻指南](CONTRIBUTING.md) · [安全性政策](SECURITY.md)

![紙鳶 Studio 工作室總覽](docs/screenshots/home.png)

## 為什麼是紙鳶 Studio

- **角色分工，不是單一模型換皮**：總編（企劃）、主筆（創作）、設定師（資料）、毒舌責編（品管）＋讀者陪審團，各有職務權限；後端硬性擋下越權生成。
- **檢討會真的改稿**：退修單要求位置、原文引用與修改指令；主筆只重寫被勾選的段落，其餘一字不動，修訂稿先進草稿，老闆按儲存前原稿不被覆蓋。
- **故事聖經會自己省預算**：長篇超過上下文時，通用規則永遠保留，角色／道具／地點等具名條目依本章關鍵字、大綱與前文尾段聚焦注入。
- **8GB VRAM 也能跑**：內建本機 `llama-cli`（GGUF）設定與單佇列排程；不想跑本機模型時，可切到 OpenAI 相容外部 API（OpenAI、OpenRouter、DeepSeek、Gemini、Groq、Ollama、LM Studio）。
- **作品資料就是你自己的 Markdown**：章節、故事聖經、大綱、檢討與追蹤全存在本機資料夾；可與 Obsidian 互通，沒有雲端帳號與供應商鎖定。
- **有公司制度的工作室**：工作室健檢、黃金三章門檻、口頭禪外洩攔截、跨章節連貫性檢查、伏筆與角色追蹤。

## 30 秒看示範（免模型、免 API Key）

想先看看長什麼樣子，直接啟動內建示範作品《紙燈與星圖》：

```bash
cargo run -- demo
```

Windows 也可雙擊 `run-demo.bat`。第一次需要編譯 Rust 專案；完成後瀏覽器會自動開啟 `http://127.0.0.1:3000`。

示範資料會複製到 `.demo-studio/`（已加入 `.gitignore`），**不會動到你的 `studio-data/`**。你可以在裡面看到三章原創示範稿件、故事聖經、三級大綱、陪審團紀錄、伏筆與角色追蹤；要實際生成內容時，再到「模型與 API」設定本機模型或外部 API 即可。

## 快速開始

需求：Rust stable（支援 edition 2024，建議 1.85 以上）與 Cargo。

```bash
# 1. 下載後在專案目錄啟動一般工作台
cargo run -- web 127.0.0.1:3000

# Windows 可直接雙擊 run-server.bat
# 第一次啟動會編譯；之後開啟 http://127.0.0.1:3000
```

接著到左側 **模型與 API** 選一種引擎：

1. **外部 API（最快）**：選擇預設端點或填入 OpenAI 相容的 Base URL、模型名稱與 API Key，可先「取得模型清單」與「測試連線」。API Key 只存在本機 `studio-data/settings.json`，所有 API 回應只會看到遮罩提示。
2. **本機 GGUF（離線）**：填入 `llama-cli` 路徑、GGUF 模型路徑與 GPU 層數／ctx；所有本機推論共用同一條佇列，一次只跑一個推論程序。

常用指令：

```bash
cargo run -- --help      # 指令說明
cargo run -- demo        # 載入原創示範作品（.demo-studio/）
cargo run -- web         # 一般工作台（studio-data/）
cargo test               # 執行全部測試
```

環境變數：`STUDIO_DATA_DIR` 可指定資料目錄；`STUDIO_NO_BROWSER=1` 可停用自動開啟瀏覽器。

## 畫面

| 章節寫作 | 閱讀檢討 |
| --- | --- |
| ![章節寫作](docs/screenshots/write.png) | ![閱讀檢討](docs/screenshots/review.png) |

| 工作室總覽與健檢 | 本機／外部 API 引擎 |
| --- | --- |
| ![工作室總覽](docs/screenshots/home.png) | ![模型與 API](docs/screenshots/integrations.png) |

## 核心功能

- **章節寫作**：Markdown 章節、草稿／待檢討／定稿狀態、排序、草稿還原、字數統計、版本快照、專注寫作、字級調整與快捷鍵。
- **多作品工作區**：一本書一個獨立資料夾，各自擁有章節、故事聖經、大綱、檢討、設定提案與追蹤資料；可新增、改名、切換與刪除新作品。
- **故事聖經**：生成時自動注入；支援關鍵字聚焦、空白欄位清理、誤存聖經排除、設定師提案待審，以及純前端的快速設定範本。
- **三級大綱**：總綱 → 卷綱 → 章綱（目標／阻礙／轉折／代價／鉤子）＋場景細綱；卡關時推演三個走向由老闆拍板，生成與審稿都會帶入。
- **讀稿室與退修單**：檢討 → 局部重寫 → 複核，最多 3 輪；4–5 組專業視角陪審團、黃金三章門檻、跨章節前文對照。
- **工作室健檢**：以固定規則檢查準備度、內容品質、檢討流程、公司治理與資料一致性，給出健康分與可點擊待辦。
- **職員聊天室**：把 1–4 位工作室職員拉進房間角色扮演對談，模型會依各人職務人格、作品故事聖經與近期對話輪流回覆；口頭禪先遮蔽再注入、回覆自動清理前綴與程式碼圍欄，失敗時整輪不寫入，每人各書各自保存於 `chat_rooms.json`。
- **營運追蹤看板**：全書目標、每日產出、退修率、伏筆回收、角色狀態與 Kanban；支援截止日與寫作節奏計算（連續達標、近 7 日平均、每日所需字數、預估完成天數）。
- **出版級編譯匯出**：整本書一鍵匯出精裝 HTML、Markdown、TXT，以及出版級 **EPUB 3 電子書**與 **Word DOCX 投稿稿**（可選首行縮排與故事聖經附錄，由後端純 Rust 產出）。
- **AI 引擎**：本機 `llama-cli`／GGUF 與外部 OpenAI 相容 API 可隨時切換；外部 API 支援模型清單查詢、測試連線與 429／5xx 自動重試；API Key 遮罩、不寫日誌、不跨端點主機沿用。
- **Obsidian RAG 檢索**：可將 Obsidian Vault 的 Markdown 筆記在本機建立索引（支援 frontmatter 標題、H1、Markdown 標題切段、中文雙字切詞與 BM25），在「RAG 與記憶庫」檢索、把片段一鍵存成記憶或匯入章節；生成、檢討、局部重寫與職員聊天時會自動注入最相關片段（可開關、每類 1–8 筆），生成資訊也會回報實際引用的來源。Vault Markdown 仍可匯入章節或匯出備份。
- **AI 記憶庫**：每本書獨立保存一份 `memory.json`（上限 500 筆），可記錄世界觀、角色、情節、伏筆、文風與設定；支援類型、重要度 1–5、標籤、來源與新增／編輯／刪除，重要度越高檢索排序越前，並與 Obsidian RAG 一起注入提示詞。
- **Obsidian 與 Skills**：Vault Markdown 匯入／匯出；可自訂 Markdown Skills 並一鍵安裝 `skills/**/SKILL.md` 技能包。

更完整的規則、資料結構與全部 API 端點請見 [docs/FEATURES.zh-TW.md](docs/FEATURES.zh-TW.md)。

## 專案結構

```text
src/
  main.rs        Axum 路由、章節／多作品／設定、生成入口（run_llama）
  studio.rs      大綱、劇情推演、退修單、陪審團、局部重寫、設定提案、職員聊天室、追蹤
  rag.rs         Obsidian RAG 索引、AI 記憶庫與提示詞檢索（純 Rust）
  audit.rs       工作室健檢規則與健康分
  export.rs      EPUB 3／DOCX 出版編譯與純 Rust ZIP 寫入器
  engine.rs      本機引擎狀態、效能測試與 benchmark
  provider.rs    外部 OpenAI 相容 API、模型清單、重試與金鑰遮罩
web/index.html   內嵌 SPA（無前端建置流程）
samples/         原創示範作品資料（demo 模式使用）
docs/            完整功能文件、截圖與品質海報
studio-data/     預設本機資料目錄（已 gitignore，不會上傳）
```

## 品質與安全

- `cargo test` 覆蓋多作品、故事聖經聚焦、退修流程、設定、外部 API 金鑰遮罩／跨主機防護／重試／模型清單、職員聊天室、截止日驗證、EPUB／DOCX 匯出，以及 Obsidian RAG 索引／中文檢索、AI 記憶庫 CRUD 與提示詞注入等 87 項測試；GitHub Actions 每次推送都會跑測試與建置。
- 預設只監聽 `127.0.0.1`，沒有內建帳號系統；**請勿在未加上驗證與 TLS 的情況下公開到不受信任網路**。
- `.env`、`studio-data/`、`settings.json`、模型檔與執行日誌都已列入 `.gitignore`；提交前請勿把 API Key 或私人創作資料帶進版本庫。
- 內容政策：任何浪漫或親密情節的角色必須明確成年、清醒、合意且可隨時停止；不支援未成年人性化、強迫或剝削內容，也不仿寫特定在世作家的獨特文風。

## 參與貢獻

歡迎 issue、bug 回報、文件翻譯、測試與 PR。開始前請讀 [CONTRIBUTING.md](CONTRIBUTING.md)；安全性問題請依 [SECURITY.md](SECURITY.md) 私下回報。

如果這個專案對你的寫作流程有幫助，歡迎按 Star、分享給正在寫長篇的朋友，或開 issue 告訴我們你最想先看到哪個功能。

## 授權

[Apache License 2.0](LICENSE)
