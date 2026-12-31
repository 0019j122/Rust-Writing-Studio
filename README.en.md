# Paper Kite Studio · Rust Writing Studio

**Turn a single writer's spark into a small studio that ships.**

Paper Kite Studio is a local-first writing studio for long-form fiction and light novels, built with **Rust + Axum** and a SPA embedded directly in the binary. It connects story bible, three-level outlining, chapter drafting, a multi-reviewer editorial panel, targeted revisions, final drafts, and production tracking into one repeatable workflow — not just another chat box that continues text.

[![CI](https://github.com/0019j122/Rust-Writing-Studio/actions/workflows/ci.yml/badge.svg)](https://github.com/0019j122/Rust-Writing-Studio/actions/workflows/ci.yml)
[![License: Apache-2.0](https://img.shields.io/badge/License-Apache%202.0-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-stable-000000?logo=rust&logoColor=white)](Cargo.toml)
[![Axum](https://img.shields.io/badge/Axum-0.8-5c7a6b)](Cargo.toml)
[![PRs Welcome](https://img.shields.io/badge/PRs-welcome-brightgreen.svg)](CONTRIBUTING.md)

[繁體中文](README.md) · [Full feature & API reference (Traditional Chinese)](docs/FEATURES.zh-TW.md) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md)

![Paper Kite Studio dashboard](docs/screenshots/home.png)

> The UI and sample content are currently Traditional Chinese. The backend is English-friendly for contributors, and English UI localization is on the roadmap.

## Why Paper Kite Studio

- **Roles with real boundaries, not one model wearing four hats.** Chief editor (planning), lead writer (drafting), lore keeper (continuity), harsh editor (QA), plus a reader panel. The backend enforces role permissions and rejects unauthorized generations.
- **Reviews that actually revise.** Review tickets must include location, quoted text, and an actionable instruction. The writer rewrites only the selected paragraphs, leaves everything else untouched, and puts the result in a draft — the original is never overwritten until you save.
- **A story bible that fits the context window.** General rules are always kept; named entries (characters, items, locations) are prioritized by keywords, outline, and recent chapters, so long projects do not forget early setup.
- **Runs on an 8 GB GPU — or none at all.** Configure local `llama-cli` / GGUF inference through a single serialized queue, or switch to any OpenAI-compatible API (OpenAI, OpenRouter, DeepSeek, Gemini-compatible, Groq, Ollama, LM Studio).
- **Your manuscript stays yours.** Chapters are Markdown, data lives in a local folder, and Obsidian import/export is built in. No cloud account or vendor lock-in.
- **Studio management built in.** Health audit with actionable fixes, golden-first-three-chapters gate, catchphrase-leak filtering, cross-chapter continuity checks, foreshadowing and character tracking.

## Try the demo in 30 seconds (no model, no API key)

Launch the bundled original sample project *Paper Lanterns and Star Maps*:

```bash
cargo run -- demo
```

On Windows you can also double-click `run-demo.bat`. The first run compiles the Rust project; once ready, your browser opens `http://127.0.0.1:3000`.

Demo data is copied into `.demo-studio/` (gitignored) and **never touches your `studio-data/`**. You can browse three sample chapters, the story bible, outlines, review history, foreshadowing, and character tracking. Configure an engine in **Models & API** when you want to generate text.

## Quick start

Requirements: Rust stable (edition 2024, 1.85+ recommended) and Cargo.

```bash
# Regular workspace (uses ./studio-data/)
cargo run -- web 127.0.0.1:3000

# CLI help / version / tests
cargo run -- --help
cargo run -- --version
cargo test
```

Open `http://127.0.0.1:3000`, then go to **Models & API** (Chinese UI: 模型與 API) and choose one engine:

1. **External API (fastest):** pick a preset or enter an OpenAI-compatible base URL, model, and API key. Use **Fetch model list** (`/models`) and **Test connection**. The API key is stored only in local, gitignored `studio-data/settings.json`; responses only expose a masked hint.
2. **Local GGUF (offline):** set the `llama-cli` path, GGUF model path, GPU layers, and context size. A single queue serializes all local inference, one process at a time.

Environment variables: `STUDIO_DATA_DIR` overrides the data directory; `STUDIO_NO_BROWSER=1` disables auto-opening the browser.

## Screenshots

| Chapter workspace | Editorial review |
| --- | --- |
| ![Chapter workspace](docs/screenshots/write.png) | ![Editorial review](docs/screenshots/review.png) |

| Studio dashboard & audit | Local / external API engines |
| --- | --- |
| ![Dashboard](docs/screenshots/home.png) | ![Models and API](docs/screenshots/integrations.png) |

## Core features

- **Chapter workspace:** Markdown chapters, draft/review/final statuses, ordering, draft restore, word counts, snapshots, focus mode, font size, keyboard shortcuts.
- **Multi-book workspace:** each book gets its own chapters, bible, outlines, reviews, lore suggestions, and tracker; create, rename, switch, and delete books.
- **Story bible:** auto-injected during generation; keyword-focused injection, blank-field cleanup, accidental-bible-as-chapter exclusion, staged lore suggestions from the lore keeper, and a front-end quick-start template builder.
- **Three-level outlining:** story bible → volume outline → chapter outline (goal / obstacle / turn / cost / hook) + scene beats. Plot options can be generated and chosen; outlines are injected into drafting and review.
- **Editorial review room:** review → targeted revision → recheck, up to 3 rounds; 4–5 independent reviewer lenses, golden-first-three gate, and previous-chapter continuity context.
- **Studio health audit:** deterministic checks across readiness, quality, review hygiene, governance, and data consistency, with a health score and clickable fixes.
- **Staff chatroom:** bring 1–4 studio staff into a roleplay room; each replies in turn using their masked job persona, the book's story bible, and recent chat history. Catchphrase clauses are stripped before prompting, replies are cleaned of name prefixes and code fences, failed turns persist nothing, and rooms are stored per book in `chat_rooms.json`.
- **Production tracker:** book/daily goals, rejection rate, foreshadowing payoff, character status, and chapter Kanban.
- **AI engines:** local `llama-cli` / GGUF or external OpenAI-compatible Chat Completions; model discovery, connection test, automatic retry on 429/5xx; API key masking, no logging, and no cross-origin key reuse.
- **Obsidian RAG retrieval:** index Obsidian Vault Markdown locally in pure Rust (frontmatter titles, H1, heading-aware chunks, CJK bigram tokenization, BM25). Search from the RAG & Memory page, promote a hit to memory or import it as a chapter; generation, review, revision, and staff chat automatically inject the most relevant snippets (toggleable, 1–8 per source) and report used sources in generation metadata.
- **AI memory bank:** one `memory.json` per book (up to 500 entries) for worldbuilding, characters, plot, foreshadowing, style, and settings, with kind, importance 1–5, tags, source, and full CRUD. Higher-importance memories rank higher and are injected together with Obsidian hits.
- **Obsidian & Skills:** Vault Markdown import/export; custom Markdown skills and one-click installation of `skills/**/SKILL.md` packs.

The full Chinese reference covers every rule, data file, and API endpoint: [docs/FEATURES.zh-TW.md](docs/FEATURES.zh-TW.md).

## Project layout

```text
src/
  main.rs        Axum routes, chapters, multi-book workspaces, settings, run_llama
  studio.rs      outlines, plot options, review tickets/panel/revision, lore, chatroom, tracker
  rag.rs         pure-Rust Obsidian RAG index, AI memory bank, and prompt retrieval
  audit.rs       health audit rules and scoring
  engine.rs      local engine status, benchmark, hardware report
  provider.rs    external OpenAI-compatible API, model list, retries, key redaction
web/index.html   embedded SPA (no frontend build step)
samples/         original demo workspace used by `demo` mode
docs/            detailed feature reference, screenshots, quality poster
studio-data/     default local data directory (gitignored, never committed)
```

## Quality and security

- `cargo test` covers multi-book workspaces, lore focusing, review workflows, settings, API-key masking, cross-host protection, retries, model discovery, the staff chatroom, EPUB/DOCX export, Obsidian RAG indexing/search, AI memory CRUD, and prompt retrieval (87 tests). GitHub Actions runs tests and a build on every push.
- Listens on `127.0.0.1` by default and has no built-in authentication. **Do not expose it to untrusted networks without adding auth and TLS.**
- `.env`, `studio-data/`, `settings.json`, model files, and logs are gitignored. Never commit API keys or private manuscript data.
- Content policy: any romantic or intimate content must involve clearly adult, lucid, consenting characters who can stop at any time. Sexualization of minors, coercion, and exploitation are not supported. Prompts use general craft techniques rather than imitating living authors.

## Contributing

Issues, bug reports, documentation and UI localization, tests, and PRs are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md) first; report security issues privately as described in [SECURITY.md](SECURITY.md).

If this project helps your writing workflow, consider starring it, sharing it with a friend writing a long story, or opening an issue to vote on the next feature.

## License

[Apache License 2.0](LICENSE)
