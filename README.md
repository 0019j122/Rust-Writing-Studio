# Rust Writing Studio

Rust 製作的輕量小說寫作工作室，用終端建立章節、整理大綱與查看進度。

## 快速開始
---
開始使用 Rust，請下載安裝程序

https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe

---
llama-cpp-sys-2 編譯時找不到 libclang.dll，所以程式還沒啟動就停止了；記錄裡同一錯誤重複出現多次。

請在 Windows 命令提示字元執行：

bat
winget install LLVM.LLVM

---
建立 .vsconfig 一個列出要安裝元件的檔案。 欲了解更多資訊，請參閱 建立 .vsconfig 檔案。

開啟管理員指令提示字元。

執行下列指令碼：

Windows 命令提示字元
winget install -e --id Microsoft.VisualStudio.Enterprise.Insiders --override "--passive --

---
此版本使用 CPack 打包，CPack 已包含在發行版中

https://github.com/Kitware/CMake/releases/download/v4.5.2/cmake-4.5.2-windows-x86_64.msi

---

啟動瀏覽器介面：

```bash
cargo run
# 或指定網址
cargo run -- web 127.0.0.1:3000
```

然後開啟 `http://127.0.0.1:3000`。

Windows 使用者可雙擊 `run.bat`。首次啟動會編譯程式，可能需要幾分鐘；啟動器會先檢查 Rust Cargo 與 LLVM `libclang.dll`，等待網站就緒，若失敗則停留並顯示錯誤。若尚未安裝 LLVM，可在命令提示字元執行 `winget install LLVM.LLVM`，再重新啟動。詳細啟動記錄會寫入 `logs/studio-startup.log`。Windows 建置需要 Rust、Visual Studio C++ Build Tools、CMake 與 LLVM/Clang。

網頁版可從左側建立及切換專案資料夾、瀏覽各章節；選取章節即可查看與修改，生成時會將目前正文帶入上下文，生成結果也能加入章節。快速生成支援一般與 R18 目的；R18 僅允許成年工作人員執行，並限制親密情節角色為明確成年人。左側「資料庫存放」列出目前專案實際保存的章節、流程稿、設定和 GGUF 模型檔案及其大小（資料目前以專案檔案保存）。角色名單和流程階段都能新增、編輯指派或移除。快速生成會要求選擇流程階段與該階段負責人，結果追加至 `manuscript/workflow-drafts.md`。主工作室支援直接輸入 GGUF 模型路徑，也可在「GGUF 模型」頁上傳模型至目前專案。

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
