# 紙鳶 Studio 功能總覽

> 本文件保留完整功能與 API 說明；README 只放第一次接觸需要的重點。

## 8GB / 28GB 單機建議（老闆現實版）

- **模型**：優先 4B（Q4_K_M / Q6_K）。8GB VRAM 不要硬上 7B+ 長上下文。
- **推論**：`ctx-size 8192` 起步、`-ngl 999` 盡量全 GPU；爆 VRAM／逾時就降到 `ctx 4096`。
- **生成策略**：每次 600–1200 字分段續寫，不要一次要 4000 字。品質靠「故事聖經 + 前文尾段 + 人工修稿」。
- **出貨節奏**：單機務實 1 章/日（1500–2500 字定稿），先穩定再加速。
- **後端保護**：生成使用 prompt 檔案模式（避免長提示命令列炸掉）、300 秒逾時、可調 temp/repeat/top_p/ctx。

## 工作室功能

- **章節寫作**：Markdown 章節存於目前作品的 `chapters/`（預設作品為 `studio-data/chapters/`，新作品為 `studio-data/books/{id}/chapters/`），支援草稿／待檢討／定稿狀態、排序、草稿還原與字數統計。寫作台會記住上次選用的章節節奏、執行 Skill、目標篇幅、內容分級與寫入方式，生成後不會跳回預設；「銜接上一章」可指定前文章節，生成時會自動帶入該章尾段（誤存為故事聖經的章節會被排除，不當成前文）。
- **多作品工作區**：頂欄「作品」下拉選單可切換作品或選「＋ 開新書專案…」；「管理」可替作品改名或刪除新作品，刪除前會再次確認，刪除目前作品會自動切回「既有作品」，既有作品保留原本 `studio-data/` 資料不可刪除。既有 `studio-data/` 不搬動，直接作為預設作品「既有作品」；新書建立於 `studio-data/books/{id}/`，各自擁有獨立的章節、故事聖經、三級大綱、檢討紀錄、設定提案與營運追蹤（`chapters/`、`bible.md`、`chapter_meta.json`、`outlines.json`、`reviews.json`、`lore_suggestions.json`、`tracker.json`）。`settings.json`、`team.json`、`skills/`、`models/`、`tools/` 整間工作室共用；作品清單與最後選取記在 `studio-data/books.json`，切換後自動載入該作品資料，若有未儲存草稿會先跳出確認，本機模型忙碌時不允許切換或刪除。
- **出版級編譯匯出**：寫作台與首頁「下載合稿」可將整本書（含未儲存草稿）編譯為精裝 HTML、Markdown、純文字、**EPUB 3 電子書**或 **Word DOCX 投稿稿**，可勾選首行全形縮排與附帶故事聖經附錄。EPUB 與 DOCX 由後端純 Rust 產出（不依賴外部服務或額外套件）：EPUB 含 `mimetype` 首項、`container.xml`、`content.opf`（EPUB 3 metadata／manifest／spine）、`nav.xhtml` 目錄與逐章 XHTML；DOCX 含 `[Content_Types].xml`、關聯檔、`styles.xml` 與 `document.xml`（A4 版面、章標題分頁、首行縮排），並對所有文字做 XML 跳脫與控制字元過濾。`POST /api/export/compile` 限制 500 章、25 MB 內容，回傳 `application/epub+zip` 或 DOCX MIME 與 UTF-8 檔名附件。
- **故事聖經**：`studio-data/bible.md`，生成時自動注入，鎖定角色、世界觀、禁忌與章節規格。注入前會移除空白角色卡欄位與範本提示字（如「說話習慣 / 口頭禪：」未填值時不會送進模型）；誤存為故事聖經的章節（例如整份聖經被存成〈設定〉）不會被當成前文上下文或拿來生成序篇。**關鍵字聚焦注入**：聖經超過上下文預算時，通則條目（世界觀、故事基調、商業章節規格、文風與禁忌等）永遠保留；具名條目（角色、道具、招式、地點）會優先注入本章標題、故事構想、三級大綱與前文尾段命中者，其次才用剩餘預算補其他條目，省下 4096/8192 ctx 又避免長篇後期忘記早期設定。條目可用 `## 角色卡｜蕾娜塔` 標題、`姓名：…` 列或 `觸發關鍵字：別名、道具名` 行指定關鍵字；生成、退修單、陪審團、局部重寫與設定提取共用同一套聚焦規則，生成回應的 `meta.lore_keyword_mode`／`lore_focus`／`lore_omitted` 會回報本次聚焦結果。設定師可從章節「提取新設定」，先成為待審提案，經老闆套用才寫入聖經（`lore_suggestions.json`）。
- **故事聖經快速設定（點選生成）**：不想從空白開始時，在故事聖經頁依序點選 **世界觀類型**（異世界、修仙世界、校園故事、都市異能、科幻末世、西幻魔法、武俠江湖、現代日常）、**故事基調**（搞笑、戰爭、戀愛、懸疑、熱血、療癒、黑暗、日常）、**主角原型＋人格特質**（最多 3 個，可填主角名字）與 **推進模式庫**（5 類 18 種：成長冒險／關係情感／建設經營／日常治癒／爽感推進；右側列出核心驅動、讀者回報、章節推進單位、階段回報、推進單元、適合衝突、必須信號、避免信號、解決方式、不適合與 AI 使用補充）。下方即時預覽 Markdown 草稿，可「複製草稿／附加到末尾／只套用到編輯器／套用並儲存」；覆蓋非空且不同的內容前會先確認，已套用過的草稿不會重複附加，儲存時保留手動補充，選擇會記在瀏覽器 localStorage。純前端範本，不改後端 API，生成時照樣從 `bible.md` 注入。
- **虛擬編制與職務權限**：核心職務為總編（企劃部）、主筆（創作部）、設定師（資料部）、毒舌責編（品管部），加上讀者陪審團；每位成員有部門、系統提示詞、檢核清單、溫度與可勾選權限。`/api/generate` 由後端強制檢查職務權限，未具權限的生成會被拒絕；可聘僱／解僱讀者並編輯成員履歷卡。**受控角色扮演與防外洩**：模型會以員工的內在工作人格與職務規範思考，但人格欄位裡的引號口頭禪會直接從提示詞移除，不留下會被模型照抄的佔位字；生成、局部修訂與全章複掃都會攔截員工口頭禪、舊版提示佔位字與故事聖經空白欄位外洩，含外洩句的章節也不能設為定稿，避免人設台詞或表單標籤混進正文。
- **三級大綱（與生成串接）**：第一級總綱（故事聖經）→ 第二級卷綱 → 第三級章綱（目標、阻礙、轉折、代價、鉤子）＋場景細綱（`[x]` 已完成／`[ ]` 待寫），卡關時由總編依這三級推演三個走向、老闆拍板（`outlines.json`）。「三級串接檢查」卡用四步（總綱／卷綱／章綱／生成）顯示本章哪一級還沒接上，點擊即可跳去補。生成、審稿、修訂、鉤子審核與劇情推演都由後端把 **所屬卷綱＋章綱＋已拍板走向＋場景細綱** 一起注入提示；主筆規則要求採用拍板走向、依序完成 `[ ]`、不重寫 `[x]`、不提前透支卷尾高潮。故事構想可留空，前端會自動帶入大綱草稿（已拍板走向優先），後端也接受空構想並回傳 `meta.auto_brief`／`meta.outline_injected`；拍板走向只覆寫空白或先前的拍板草稿，保留老闆手寫的構想；鉤子審核與劇情推演前會先自動存下畫面上的章綱。
- **讀稿室與退修單**：`檢討 → 局部重寫 → 複核` 三階段；退修單強制列出至少 3 個具體缺點（位置、原文引用、修改指令），主筆只重寫被勾選退修點所在段落，其餘段落一字不動，修訂稿先進草稿，老闆按下儲存前原稿不覆寫，最多 3 輪。局部重寫結束會再全章掃描一次員工口頭禪外洩並自動清除；另提供 4–5 組專業視角陪審團獨立審稿（受控員工角色扮演、口頭禪先行遮蔽）、黃金三章嚴格門檻與引擎效能面板。審稿（退修單與陪審團）及局部重寫都會自動帶入前文章節尾段（依設定「參考前文章節數」，預設 3 章，受上下文預算限制；以已儲存章節為準），核對人物位置、傷勢、道具、時間線、關係、稱謂與能力代價等跨章節連貫性；前文只讀、不可退修或改寫，檢討紀錄會記下本輪實際參考的章節並顯示在讀稿室。
- **工作室健檢（公司稽核）**：以固定規則檢查產線準備、內容品質、檢討流程、公司治理與資料一致性，產出健康分（A–E）與可點擊處理的待辦清單。檢查範圍包含模型／聖經就緒、誤存為章節的故事聖經、定稿字數與檢討狀態、未解退修單、重複段落、員工口頭禪外洩、章綱覆蓋、孤兒伏筆、核心職務與權限、陪審團人數，以及非核心成員同時握有撰稿與審稿權的「球員兼裁判」風險；首頁會顯示健檢摘要，側欄「工作室健檢」可重新執行。
- **職員聊天室（角色扮演對談）**：側欄「職員聊天室」可開新房間，邀請 1–4 位工作室職員（總編、主筆、設定師、毒舌責編或讀者）與老闆角色扮演討論劇情；同一輪由後端依序讓各職員以遮罩後的人設、目前作品標題、關鍵字聚焦的故事聖經與近期對話歷史輪流回覆，不直接注入原始系統提示詞或引號口頭禪。回覆會自動移除姓名前綴與程式碼圍欄、壓縮空白並截斷過長內容；任何一位職員失敗或回傳空白時整輪訊息都不寫入（事務性），前端會把草稿保留在輸入框。空白標題的新房間會自動命名，送出第一則訊息後改以訊息摘要命名，自訂名稱則維持不變；可改名、調整成員與刪除房間，資料按作品各自存於 `chat_rooms.json`。
- **營運追蹤看板**：全書目標、每日產出（對照 1500–2500 字）、初審退修率、伏筆回收、角色狀態與好感度、章節 Kanban（`tracker.json`）。另有**寫作節奏與截止倒數**：可設定選填截止日（`YYYY-MM-DD`，後端驗證並存於 `tracker.json`），自動計算連續達標天數、近 7 日平均字數、距截止日剩餘天數、每日所需字數，以及依近 7 日平均推估的完成天數；目標設定提供 30／60／90 天截止日快選，首頁累計字數卡同步顯示連續達標與截止倒數。
- **製作看板/SOP**：網頁內建 8GB 單機生產流程與硬體守則。
- **AI 引擎（本機 GGUF／外部 API Key）**：預設使用本機 `llama-cli`（CUDA/Metal/Vulkan），可設定模型路徑、llama-cli 路徑、GPU 層數、ctx、溫度、repeat penalty、top_p。也可在「模型與 API」啟用外部 OpenAI 相容 Chat Completions（OpenAI、OpenRouter、DeepSeek、Gemini OpenAI 相容端點、Groq、Ollama、LM Studio），設定 API Base URL、模型名稱與 API Key 後，生成、檢討、陪審團、局部修訂、設定提取與劇情推演會共用同一個外部端點；可一鍵「測試連線」查看延遲與回覆，也可「取得模型清單」向端點查詢 `/models` 並從下拉選單帶入模型；遇到 429／5xx 暫時性錯誤會自動重試最多 2 次。外部 API 與本機引擎可隨時切換，外部設定不完整時會明確報錯而不會默默切回本機模型。API Key 只寫入本機且被 git 忽略的 `studio-data/settings.json`，所有 API 回應只提供遮罩提示（如 `sk-…abcd`）與是否已設定，不會回傳原始金鑰或寫入日誌；金鑰留空時僅沿用以同端點（scheme＋主機＋port）儲存的 Key，更換端點主機不會把舊金鑰送給新主機，需重新填入；`localhost`／區網自架端點（Ollama、LM Studio）可免金鑰。金鑰儲存後立即生效，不需重啟伺服器。
- **Obsidian RAG 檢索**：全新「RAG 與記憶庫」頁面（側欄「資源」）可連接 Obsidian Vault 並建立本機索引，全程純 Rust、不連外網、不需向量資料庫。索引會遞迴掃描 Vault 的 `.md` 筆記，略過隱藏檔與 `node_modules`／`target`／`dist`／`build`／`vendor` 等雜項資料夾（上限 800 篇、12 MB、單篇 256 KB，超過會標記 `truncated`）；解析 YAML frontmatter 的 `title`、首個 H1 或檔名作為標題，依 Markdown 標題切段，每段約 1200 字並保留 120 字重疊。檢索使用自製中文切詞（拉丁字詞＋CJK 單字與相鄰雙字詞、常見停用詞過濾）與 BM25 排序（每篇最多 2 段，低於門檻的弱相關結果會濾除），索引快取 3 分鐘、Vault 路徑變更即失效，下次檢索自動重建。可手動測試檢索（可選是否包含記憶庫／Vault），將 Obsidian 片段一鍵「存為記憶」或「匯入章節」（匯入時會自動移除 YAML frontmatter，以 frontmatter 的 `title`／首個 H1／檔名作為章節標題並補上 `# 標題`，不會把 `---` 誤存成章節標題），也能切換自動注入開關與每次每類帶入 1–8 筆。
- **AI 記憶庫**：每本書各自保存一份 `memory.json`（最多 500 筆），可記錄世界觀、角色、情節、伏筆、文風、設定或其他類型；每筆含標題（最多 80 字，留空時取內容第一行）、內容（最多 4000 字）、標籤（最多 8 個、每個 24 字）、重要度 1–5 與來源，支援新增／編輯／刪除與關鍵字篩選，切換作品時完全隔離。檢索時標題、標籤與類型會加權，重要度越高排序越前（權重 0.85＋0.07×重要度）；記憶庫與 Obsidian 結果會交錯排序注入，不會讓單一來源壟斷提示詞。
- **提示詞自動注入**：生成初稿、退修單、陪審團、局部重寫與職員聊天室共用同一套檢索（依章節標題、大綱、故事構想與前文尾段／聊天訊息查詢），依上下文大小分配 520–1500 字元預算，注入時明確標示「僅供參考；與故事聖經或本章大綱衝突時一律以故事聖經與本章大綱為準」，並標號 `[M1｜AI 記憶庫｜類型｜標題｜重要度]`／`[O1｜Obsidian｜標題｜段落｜路徑]`。生成回應的 `meta` 會多回傳 `rag_used`、`memory_used`、`rag_sources`、`memory_sources`，寫作台生成後會顯示實際引用的片段標題。Obsidian Vault 仍可匯入章節或匯出備份到 `Rust Writing Studio/`。
- **Skills**：內建章節／大綱／對話／審稿／修訂／校對，可新增 Markdown Skill；「一鍵安裝技能包」（`POST /api/skills/install`）會遞迴掃描 `studio-data/skills/**/SKILL.md`（深度上限 5、跳過點開頭與 `_` 開頭目錄及建置目錄），安裝成頂層 `<slug>.md` 並加上 `installed_from` 來源標記；重複執行為冪等，不覆寫任何既有檔案，自訂技能 ID 可含中文。
- **品質與價值海報**：`docs/studio-quality-poster.html`（1200×1600 原始碼）與 `docs/studio-quality-poster.png`（渲染成品）。

任何浪漫或親密情節的角色必須明確成年且彼此合意；不支援未成年人性化內容、強迫或剝削。生成提示使用通用輕小說技巧，不仿寫特定在世作家的獨特文風。

## 資料與注意事項

- 設定存於 `studio-data/settings.json`（內含外部 API Key，已被 git 忽略；請勿分享或提交此檔）；章節狀態存於目前作品的 `chapter_meta.json`；故事聖經存於目前作品的 `bible.md`。
- 多作品資料：既有 `studio-data/` 仍為預設作品；新作品存於 `studio-data/books/{id}/`，內含各自的章節、故事聖經、大綱、檢討、設定提案與追蹤資料；作品清單與目前選取存於 `studio-data/books.json`。`settings.json`、`team.json`、`skills/`、`models/`、`tools/` 由所有作品共用。
- 工作室制度資料：`team.json`（成員與權限）、`chat_rooms.json`（各作品的職員聊天室與訊息）、`outlines.json`（三級大綱與劇情走向）、`reviews.json`（退修單與複核歷史）、`lore_suggestions.json`（設定提案）、`tracker.json`（KPI、伏筆與角色追蹤）、`memory.json`（該作品的 AI 記憶庫，每本書獨立）；日期 key 以 UTC+8 計算。RAG 索引只快取在記憶體中，重新啟動或 Vault 變更後會自動重建，不會另存向量資料庫。
- 模型上傳上限 20 GB；建議直接填本機路徑避免複製大檔。
- 預設只監聽 `127.0.0.1`。不要在未加入身分驗證與傳輸保護時公開到不受信任網路。

## API

- `GET /api/health`：服務狀態
- `GET /api/books`、`POST /api/books`（`{title}` 建立新書並切換）、`POST /api/books/select`（`{id}` 切換作品）：多作品清單、建立與切換
- `PUT /api/books/{id}`（`{title}` 作品改名）、`DELETE /api/books/{id}`（刪除新作品及其獨立資料夾；既有作品不可刪除，刪除目前作品會自動切回「既有作品」）
- `GET /api/workspace`：目前作品的章節、成員、設定、故事聖經、聊天室（`chat_rooms`）、AI 記憶庫（`memories`）與 RAG 狀態摘要（`rag`），另回傳 `books`、`active_book`、`book_title`
- `POST /api/chapter`、`PUT /api/chapter/{id}`、`DELETE /api/chapter/{id}`：章節 CRUD
- `POST /api/chapter/{id}/status`：更新章節狀態（draft/review/final）；`POST /api/chapter/order`：調整章節順序
- `GET/PUT /api/bible`：讀寫故事聖經
- `POST /api/chat/rooms`（`{title, participants}`，1–4 位在職成員，空白標題自動命名）、`PUT /api/chat/rooms/{id}`（改名或調整成員）、`DELETE /api/chat/rooms/{id}`：職員聊天室 CRUD
- `POST /api/chat/rooms/{id}/messages`（`{content, language}`）：送出老闆訊息並依序取得各職員角色扮演回覆；整輪成功才一併寫入訊息，失敗不留下半輪紀錄
- `POST /api/team`、`PUT/DELETE /api/team/{id}`：新增、更新、解僱虛擬成員（含權限、提示詞、溫度）
- `POST /api/outline/volume`、`DELETE /api/outline/volume/{id}`、`PUT /api/outline/chapter/{id}`：三級大綱
- `POST /api/plot/options`、`POST /api/plot/choose`：推演三個劇情走向與拍板
- `POST /api/review/tickets`、`POST /api/review/panel`、`POST /api/review/revise`：退修單、專業視角陪審團、局部重寫
- `POST /api/lore/extract`、`POST /api/lore/apply`、`POST /api/lore/{id}/dismiss`：設定提案提取、套用、忽略
- `PUT /api/tracker/goals`、`POST /api/tracker/foreshadow`、`DELETE /api/tracker/foreshadow/{id}`、`POST /api/tracker/character`、`DELETE /api/tracker/character/{id}`：KPI／伏筆／角色追蹤（`PUT /api/tracker/goals` 接受 `daily_goal`、`book_goal` 與選填 `deadline`；截止日為空字串或有效 `YYYY-MM-DD`）
- `POST /api/export/compile`：後端編譯匯出 EPUB／DOCX（`{format, book_title, bible, include_bible, indent, chapters:[{title, content}]}`；僅接受 `epub`／`docx`，空章節或超過 500 章／25 MB 會回 400；回傳二進位附件與 `content-disposition`）
- `GET /api/models`、`POST /api/model/select`、`POST /api/model/upload`：列出、設定或上傳 GGUF
- `POST /api/settings/runtime`：設定 llama-cli / GPU 層數 / ctx / temp / repeat / top_p / 參考前文章節數（`context_previous_chapters`，續寫與檢討共用）
- `POST /api/settings/api`：儲存外部 OpenAI 相容 API 設定（`enabled`、`base_url`、`model`、`api_key`、`clear_key`）；`api_key` 留空會沿用以同端點儲存的既有金鑰，更換端點主機時需重新填入，`clear_key: true` 清除金鑰；回應只含遮罩提示與就緒狀態
- `POST /api/settings/api/test`：以目前表單或已儲存設定送出最小 Chat Completions 測試，回傳延遲、模型與回覆預覽（不寫入設定；只會沿用同端點已儲存的金鑰）
- `POST /api/settings/api/models`：以目前表單或已儲存設定查詢 OpenAI 相容端點的 `/models` 模型清單（不寫入設定；只會沿用同端點已儲存的金鑰）
- `GET /api/engine`、`POST /api/engine/benchmark`：引擎狀態、外部 API 狀態與效能測試
- `POST /api/generate`：本機或外部 API 生成（含 300 秒逾時、職務權限檢查；受控員工角色扮演提示，口頭禪先遮蔽再注入；正文與修訂輸出攔截員工口頭禪外洩；省略 `role` 時依技能自動對應；有 `chapter_id` 時自動注入三級大綱，`brief` 可留空但需先有章綱，回傳 `meta.outline_injected`／`meta.auto_brief`；故事聖經超過預算時依本章關鍵字聚焦注入，回傳 `meta.lore_keyword_mode`／`meta.lore_focus`／`meta.lore_omitted`；並依設定自動注入檢索到的 AI 記憶與 Obsidian 片段，回傳 `meta.rag_used`／`meta.memory_used`／`meta.rag_sources`／`meta.memory_sources`）
- `GET /api/audit`：執行工作室健檢，回傳健康分、分級、營運指標、檢查結果與待辦動作；`GET /api/workspace` 也會附帶同一份 `audit` 報告
- `POST /api/vault`、`GET /api/vault/notes`、`POST /api/vault/import`、`POST /api/vault/export`：Obsidian 互通（連接 Vault、瀏覽筆記、匯入章節—自動去除 frontmatter 並整理標題、匯出備份）
- `GET /api/rag/status`：RAG 狀態摘要（Vault 是否連接、索引筆記／片段／字元數、建立時間、是否過期／截斷、自動注入開關、`rag_top_k`、記憶筆數）
- `POST /api/rag/reindex`：立即重建 Obsidian Vault 索引（需先設定 Vault，回傳最新狀態）
- `POST /api/rag/search`：手動檢索（`{query, top_k?, include_memory?, include_obsidian?}`，回傳交錯排序的 `hits`、`obsidian_error` 與狀態；關鍵字上限 1000 字）
- `POST /api/rag/settings`：儲存檢索設定（`rag_enabled`、`memory_enabled`、`rag_top_k` 1–8），回傳公開設定與狀態
- `GET /api/memory`、`POST /api/memory`、`DELETE /api/memory/{id}`：目前作品的 AI 記憶庫列表、新增／更新（帶 `id` 即更新，保留 `created` 與未提供的來源）與刪除（`memory.json`，上限 500 筆）
- `GET /api/skills`、`POST /api/skills`：列出與新增 Skills；`POST /api/skills/install`：一鍵安裝 `skills/**/SKILL.md`

> 測試：`cargo test` 共 87 項，涵蓋 RAG 中文切詞、Vault 解析與搜尋排序、記憶庫 CRUD 與跨作品隔離、檢索預算合併及 `/api/rag/search` 端點。
