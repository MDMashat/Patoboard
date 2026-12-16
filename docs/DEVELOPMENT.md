# Patoboard: development notes

How Patoboard was built, phase by phase: what each part does, what testing found and
why things are the way they are. For what Patoboard is and how to run it, see the
[README](../README.md).

**Status: all 8 phases done.** Phase 8 adds voice input (Whisper, offline, Arabic and
English), image understanding with vision models, and presentation mode; Patoboard's own
branding everywhere and the editor's controls restyled to match. Before that: Arabic and
English with right-to-left (7), templates and links (6), the AI reading your
files (5) and editing the board live (4), local AI chat (3), files and history (2), projects
and sessions (1).

**Design: Calm Canvas.** The board fills the whole
window; the projects panel, the chat and small "islands" of tools float over it as glass
panels. Amber is the AI's colour. The editor's own menus, toolbar, shape library and page tabs
are hidden; Patoboard's islands drive it:

- **Top:** board tabs and the ⌘K search (centre); Present, History and "show chat" (right).
- **Bottom left:** undo, redo and the saved state. **Bottom centre:** Select, Rectangle,
  Ellipse, Arrow, Text, Sticky note, Pen, the Style panel (the editor's Format panel, floating,
  for the selection) and the amber **+ Insert** menu (files, notes, shapes, the editor's shape
  library, new board). **Bottom right:** zoom (click the % to fit / go back to 100%).
- **Composer:** the model picker (green dot = loaded) and the "Board" context chip.
- The window's title bar is see-through: the traffic lights sit in the projects panel,
  and empty parts of the panels' top rows drag the window.

## Run it

```bash
cd src-tauri
cargo run                        # reopens the last project, or shows "Start with a folder"
cargo run -- ~/Desktop/projectA  # opens (and adds) that folder as a project
```

- **Projects:** "Open a folder…" (or "+" next to Projects, or drop a folder on the window).
  A folder that already has `.pboard/` is opened as it is. "⋯" on a project: Rename,
  Locate folder… (when it was moved), Remove from Patoboard (the folder stays on disk).
- **Sessions:** "New session", click to open, double-click or "⋯" to rename, "⋯" to delete.
  The first message names a new session.
- **Boards:** tabs at the top; "+" adds a board. Each board saves to its own package.
- **Panels:** the icon at the top of each panel, or ⌘1 (projects) and ⌘2 (chat). Hiding a
  panel slides it away without moving the board; a small button brings it back.
- **Settings** (bottom of the projects panel, or ⌘,): **AI model**, **Appearance** (theme:
  Follow Mac, Light, Dark; the editor follows) and **Project** (instructions for the AI).
- **First run:** a two-step setup: choose the AI (a model already on the Mac, the
  recommended Qwen download, or later), then the first project.
- **AI chat:** the answer streams in, as Markdown. The AI reads the open board (a short
  text summary of its shapes, files and arrows, plus what you selected), the project's
  instructions and the conversation (the oldest messages are left out when it gets long).
  It answers in the language you write in. While it writes, the send button is **Stop**
  (or Esc); what was written is kept and marked "Stopped". Hover a message for **Copy**,
  **Edit and send again** (your questions) and **Write a new answer** (the last answer).
  With "Think before answering" on, Qwen3's reasoning shows in a folding "Thinking" box.
- **Sessions:** "⋯" also has **Pin to top**.
- **AI edits the board:** ask "add a Resend link step below Verify email and connect it".
  The model calls tools (`add_shape`, `connect`, `update_label`, `set_color`, `move_shape`,
  `delete`); Rust checks every call first (the shapes must exist, by id or label; values from
  fixed lists) and sends bad ones back to the model to retry. Good ones are animated on the
  board, and their results (the new shape's id) go back to the model, which continues until
  it answers. The chat shows a **Board edits** card (done · in progress · next); the board
  shows "*model* is editing this board" with **Stop**. All edits of one answer are **one
  undo** (⌘Z, "Undo AI changes" in the card, or "Undo AI edit" on the board) and one
  version in history ("AI"). If you are typing in a shape the AI wants to change, it leaves
  it alone. Settings → AI model → **Board edits**: Normal, Fast or Instant.
- **@-mentions:** type `@` in the message box for a list of the project's files (files on
  the board first; ↑/↓, Enter or Tab to pick, Esc to close). Mentions show as file chips in
  messages and answers; click one to preview the file. Mentioned files are read and given to
  the AI (code, Markdown, text, and PDF text), sharing up to ~40% of its memory; a longer file
  is cut, and the AI can read the rest with `read_file`. Images: the AI is told it can't see them.
- **"Board" / "Board + all files"** (the chip in the message box): with all files on, Patoboard
  first searches the project's files for your question and gives the AI the best passages,
  and the AI can search again (`search_files`) and read any file (`read_file`). The search
  index lives in `.pboard/index/index.json`, is built in the background when a project opens,
  and only re-reads files that changed. It is keyword search (BM25) that matches Arabic with
  or without diacritics and any form of alef; meaning-based search is a later step.
- **Sources:** under an answer, "Used" lists the files it was based on, as chips.
- **Diagrams from files:** "Turn @spec.pdf into a flowchart" draws the steps with one
  `add_flowchart` call (connected in order, under a shape you name, or in free space), and
  links the chart to the file's icon (added if it isn't on the board) with a dashed line.
- **Questions vs changes:** the board tools are offered only when your message asks for a
  change ("add", "draw", "connect", "turn into"…, or اضف/ارسم/اربط/احذف…). Small models
  otherwise edit the board when you only asked a question.
- **Session summaries:** 45 s after an answer, if the engine is running, the AI writes a
  one-line summary (hover a session to see it) and, if the session still has its automatic
  title, a better title. A name you gave it is kept.
- **Closing the window hides it**: Patoboard keeps running in the menu bar (Dock icon or
  "Open Patoboard" brings it back; quit from the menu-bar icon or ⌘Q). The Inbox and quick
  capture (⌥Space) were removed; an Inbox board a project already has stays as an ordinary
  board, with its notes.
- **New board (＋ next to the tabs, or + → New board…):** Blank, Mind map, SWOT, Lean
  canvas, Kanban, User flow, and your own: any `.patoboard` board file (⌘K → Export board as a
  Patoboard file…) in
  `~/Library/Application Support/Patoboard/templates/`. Or **describe it** ("a SWOT for a
  coffee delivery app"): the board is made and the AI draws it.
- **Links between boards:** select a shape, then **+ → Open as a new board** (the board is
  named after the shape) or **+ → To “Board”**. Linked shapes get an amber ↗ badge; click it
  to open the board, and **← Back** returns. Links are the board's id inside the shape, so
  renaming a board keeps them. The AI can do the same (`expand_into_board`: "expand this
  idea into its own board") and then keeps drawing on the new board.
- **Web links:** paste a URL on the board (not while typing in a shape). Patoboard fetches
  the page once and saves its text as `web/<title>.md` in the project (so search, @-mentions
  and the AI can read it, offline too), and puts a card on the board with the title, the
  site and a short description. Clicking the card shows the saved copy, with **Open page ↗**.
- **Language** (Settings → Appearance, the first step of setup, or ⌘K → "Switch to Arabic"):
  English or العربية. Arabic mirrors the whole window (projects on the right, chat on the
  left, islands and menus mirrored), shows the editor's own menus and panels in Arabic, and
  makes Arabic the AI's default answer language. Your boards are never mirrored. Switching
  reloads the window. Texts live in `ui/js/i18n.js` (English is the key, so a missing
  translation shows English, never a gap).
- **⌘K command menu:** one search box for every action (with its shortcut), board,
  session, project and file; it matches in Arabic or English.
- **Export** (⌘K → Export…): the board as PNG (2×) or SVG drawn by the editor, as PDF (made
  from the PNG with macOS's `sips`), or as a `.patoboard` board file; the session as Markdown
  (with the AI's edits and the files it used); the whole project as a zip (with `.pboard/`;
  its history only if you ask; the search index never).
- **Shortcuts:** ⌘K menu · ⌘N new session · ⇧⌘N new board · ⌘L the chat · ⌘1 / ⌘2 panels ·
  ⌘, settings · Esc stop the answer / close · ⌘Z / ⇧⌘Z. Listed in
  Settings → Appearance.
- **Boards:** double-click a tab to rename it, right-click it to rename or delete it (a
  deleted board stays in the project's history).
- **Voice input:** the microphone button in the message box. Speak,
  press it again, and the words appear where the cursor is. Whisper (whisper.cpp, built into
  Patoboard, on the GPU) runs offline and recognizes Arabic and English by itself. Speech
  models are in Settings → AI model → **Voice input**: Whisper large-v3 turbo (574 MB, most
  accurate), small (488 MB) or base (148 MB). macOS asks once for the microphone.
- **Image understanding:** vision models (Qwen2.5-VL 3B or 7B in Settings → AI model,
  marked "Sees images") download with their image encoder. With one in use, the AI sees the
  part of the board you **select** (as a picture) and image files you **@mention**; other
  models say they can't see images instead of guessing.
- **Presentation mode** (▶ on the board, ⌥⌘P, or ⌘K): full screen, one shape at a time, the
  rest dimmed. → / Space / ↓ next, ← / ↑ back, Esc leaves; it follows the board's arrows from
  where they start, or presents only the shapes you selected. **Speaker notes** asks the AI
  for a sentence or two per step (N shows or hides them).
- **Branding:** Patoboard's name and duck everywhere; the editor's menus, Style panel, dialogs,
  buttons, tooltips, selection handles and hover arrows use Patoboard's look and amber.
  The open-source parts are credited in Settings → **About** (their licenses ask for it).
- **Code** in previews and in answers is syntax-highlighted (Rust, JS/TS, Python, Go, Swift,
  C family, Java/Kotlin, JSON, HTML/XML, CSS, shell, YAML/TOML, SQL), offline.
- The AI is shown by its model's name ("Qwen2.5 7B") in the chat, on its cursor and on the
  board's status island.
- **AI models** (Settings → AI model):
  - **Engine:** llama.cpp's `llama-server`, found in Patoboard's folder, another local AI app's
    install or Homebrew; or downloaded (about 18 MB) from llama.cpp's GitHub releases.
    It starts with your first question, runs on the Mac's GPU, and stops when the app quits.
  - **Found on your Mac:** models Ollama, LM Studio, other local AI apps or the Hugging Face cache
    already downloaded, used where they are (no copy).
  - **Download from Hugging Face:** Qwen3 4B / 8B / 14B, with the one that fits your Mac's
    memory marked. Pause, resume (also after quitting), and a SHA-256 check before use.
  - **Other:** paste any Hugging Face `.gguf` link, or choose a `.gguf` file.
  - One model is "in use"; Remove deletes the file only if Patoboard downloaded it.
- **Files on the board:** drop files on the board, or **+ → Files…**. A file inside the project
  folder is linked where it is; a file from elsewhere is copied into the folder (never moved).
  It shows as an icon; click it to preview: PDF, images, code and text (line numbers),
  Markdown, audio, video. "Open" opens it in its Mac app, the folder icon shows it in Finder.
  A file that was deleted or moved gets a red mark on its icon.
- **Notes:** **+ → Note…** creates `notes/<title>.md`, puts it on the board and opens the editor.
  Click "Edit" on any `.md`/`.txt` preview to change it; notes save when you leave them (or ⌘S).
- **Changed outside the app:** if the board file changes on disk (git, Dropbox, another
  editor), a banner offers **Reload** or **Keep mine**. The outside version is kept in history.
- **History** (clock icon): versions of the board, who made each (you, AI, outside, restore),
  what restoring would bring back or remove, **Restore this version** and **Copy as a new board**.
  A version is saved after 30 s without edits, after an AI edit, on outside changes, when
  switching boards or projects, and when the window loses focus.

App data lives in `~/Library/Application Support/Patoboard/` (on Linux `~/.local/share/Patoboard/`,
on Windows `%APPDATA%\Patoboard\`): `recent.json`, `settings.json`,
`models.json` (your models), `models/` (downloaded models), `engine/` (a downloaded
llama.cpp) and `logs/engine.log` (the engine's output, for when a model won't load).
Each project keeps its data in `<folder>/.pboard/`:

```
.pboard/
├── project.json
├── boards/<id>.patoboard/{diagram.drawio, meta.json}
├── sessions/conversation.json   the project's one conversation (merged/ keeps older sessions)
├── instructions.md     the project's instructions for the AI (if any)
├── index/index.json    search index of the project's files (rebuilt if deleted)
└── history.git/        hidden bare git repo (never touches a .git of your own)
```

History tracks boards, sessions, `project.json` and `notes/` (Markdown and text). To look
at it with git: `git --git-dir=<project>/.pboard/history.git log`.

When the AI edits the board, an "AI" cursor draws, types and connects shapes. **Stop**
interrupts it, **Undo AI edit** (or one ⌘Z) reverts the whole AI change.

## Tests

```bash
cd src-tauri && cargo test --lib
cargo test --lib -- --ignored --nocapture   # also the slow tests: the real engine and the edit loop with a model
```

## Layout

| Path | What |
|---|---|
| `src-tauri/src/lib.rs` | Tauri commands (projects, boards, sessions, settings) |
| `src-tauri/src/project.rs` | A project folder and its `.pboard/`: boards, the conversation |
| `src-tauri/src/store.rs` | App data: list of projects, settings |
| `src-tauri/src/board.rs` | Board XML: starter/empty boards, atomic save |
| `src-tauri/src/util.rs` | Atomic writes, JSON files, ids, dates, slugs |
| `src-tauri/src/files.rs` | Project files: safe paths, bring in (link/copy), read, notes |
| `src-tauri/src/history.rs` | Versions in `.pboard/history.git` (git2): save, list, read back |
| `src-tauri/src/watch.rs` | Folder watcher: outside board changes, files added/removed |
| `src-tauri/src/ai.rs` | AI commands: model manager, downloads, engine, answers, Stop |
| `src-tauri/src/models.rs` | Tested Qwen list, your models, finding models other apps have |
| `src-tauri/src/download.rs` | Resumable downloads with SHA-256 check; Hugging Face file info |
| `src-tauri/src/engine.rs` | Finding, downloading, starting and stopping `llama-server` |
| `src-tauri/src/chat.rs` | The prompt, fitting the conversation, streaming the answer |
| `src-tauri/src/summary.rs` | Board XML → short text the AI reads |
| `src-tauri/src/tools.rs` | The AI's board tools, and the checks on every call |
| `src-tauri/src/agent.rs` | The loop: answer or tool calls → board → results → model; file tools |
| `src-tauri/src/index.rs` | Project files: list, text (incl. PDF), search index, @-mentions |
| `src-tauri/src/templates.rs` | Board templates (built in, and your own `.patoboard` files) |
| `src-tauri/src/voice.rs` | Speech models and Whisper transcription |
| `src-tauri/src/export.rs` | Export: images to files, PNG → PDF, session Markdown, project zip |
| `src-tauri/src/web.rs` | Pasted links: fetch once, save the page text, title and site |
| `src-tauri/src/websearch.rs` | Looking facts up on Wikipedia (off unless turned on) |
| `src-tauri/src/wikidata.rs` | Family trees from Wikidata, when looking facts up is on |
| `src-tauri/src/mcp.rs` | The optional local MCP server for Claude Code and other agents |
| `src-tauri/src/main.rs` | Starts the app (`patoboard_lib::run`) |
| `ui/js/app.js` | The shell: projects, the conversation, tabs, panels, theme, history saving |
| `ui/js/chat.js` | Chat panel: streaming answers, thinking, Stop, Edit, Regenerate, Copy |
| `ui/js/settings.js` | Settings window and first-run setup |
| `ui/js/dom.js` | Small DOM helpers, icons, model display names |
| `ui/js/highlight.js` | Offline syntax highlighter (escapes everything) |
| `ui/js/mention.js` | The @ popup, file chips in messages |
| `ui/js/i18n.js` | English and Arabic texts, right-to-left switch |
| `ui/js/palette.js` | The ⌘K command menu |
| `ui/js/voice.js` | Recording, 16 kHz conversion, the microphone button |
| `ui/js/present.js` | Presentation mode |
| `ui/js/board.js` | The editor bridge (load/save/reload), file icons, missing marks, AI cursor |
| `ui/js/preview.js` | File preview panel and note editor |
| `ui/js/history.js` | Board history window |
| `ui/js/format.js` | The Format tab: colours, text and lines of the selection |
| `ui/js/assets.js` | The Project assets tab: files placed on the project's boards |
| `ui/js/md.js` | Small Markdown renderer for notes (escapes all HTML) |
| `ui/js/api.js` | Calls to Rust, native dialogs, events, file URLs, drops |
| `ui/editor/` | The board editor's runtime files (Apache-2.0), copied by `scripts/vendor-editor.sh` |

## What phase 0 found

- **Embed mode works in Tauri.** The editor asks for the board (`init`), we send it (`load`),
  and it sends every change back (`autosave`). With `configure=1` we turn off its XML
  compression, so saved boards are readable and git-friendly.
- **Reaching the editor:** the iframe has the same origin as our page, so after loading we
  call the editor's official plugin hook `Draw.loadPlugin(ui => …)` and get its editor object.
  The AI cursor uses it to turn diagram coordinates into screen positions and to change shapes.
- **One undo per AI edit:** the AI makes many small changes (typing, dragging frame by frame).
  Afterwards they are merged into one undo step with `model.createUndoableEdit()`, so the
  board repaints and autosaves on undo/redo.

## What phase 2 found

- **File links live in the shape.** A file icon is an editor shape whose value carries a
  `patoboard-file="spec.pdf"` attribute (relative to the project). It survives copy/paste and
  export, so `meta.json` doesn't need a separate link list yet.
- **Previews use Tauri's asset protocol**, allowed only for the open project's folder. Rust
  checks every path from the UI so it stays inside the project and out of `.pboard/`.
- **Outside changes:** Rust remembers what it last read or wrote for each board, so the watcher
  ignores Patoboard's own saves and only reports real outside changes.
- **History:** each version is a snapshot built from the tracked files, so deleted notes drop out
  and unchanged snapshots are skipped. Restoring first saves the current board, so it can be undone.

## What phase 3 found

- **No download was needed on this Mac.** Another local AI app ships `llama-server` inside its app,
  and Ollama's model blobs are plain GGUF files, so both are used where they are.
  With Qwen2.5 3B the model loads in about 2 s and a short answer streams in about 1 s.
- **Hugging Face gives the checksum for free.** Its download link answers with the file's
  size and SHA-256 (`x-linked-size`, `x-linked-etag`) before redirecting, so tested models
  and pasted links are both verified after download.
- **llama.cpp's releases** are now `.tar.gz` files per build (`llama-b13304-bin-macos-arm64`),
  and the "latest" release is not the newest build, so Patoboard lists recent releases and
  takes the first with a Mac build.
- **Qwen3 thinking** is turned on or off per answer (`chat_template_kwargs.enable_thinking`);
  reasoning that arrives as `<think>…</think>` text is split out too.

## What phase 4 found

- **Small models name shapes by their label**, not their id ("near": "Verify email"), so
  calls accept either: an exact id, else a unique label match.
- **Qwen2.5 7B makes one tool call per turn.** The loop applies it, returns the new id, and
  the model continues ("connect Verify email → ai1"). Add-and-connect took about 10 s.
- **llama.cpp streams tool calls** as `delta.tool_calls` pieces (name first, then the
  arguments a few characters at a time); they are put back together by index.
- **The board stays the source of truth.** Rust never edits the XML: it sends checked calls
  to the window, the editor applies them (so undo, autosave and history work as for your own
  edits), and the window answers with what happened.
- **An editor start-up race:** the editor asks for its settings as soon as it loads; if the page's
  script wasn't listening yet, the board stayed blank. The editor is now loaded by the script.

## What phase 5 found

- **Small models rarely decide to search.** Asked "How much does the Pro plan cost?" with a
  search tool, Qwen2.5 7B didn't search and invented "$9.99". Searching first and putting the
  best passages in the prompt fixed it ("12 dollars a month. Students pay 6.", 5 s).
- **…and they like to edit.** With board tools offered, a plain question led to an unasked
  "add a note" call. Offering board tools only for change requests fixed it.
- **PDF text** comes from `pdf-extract` (pure Rust). Scanned PDFs have no text; the AI is told so.
- A flowchart of five steps from a mentioned file took one `add_flowchart` call, about 16 s.

## What phase 6 found

- **A save could land on the wrong board.** The editor reports a change a moment after it
  happens; a change made right before switching boards (linking a shape, then opening the
  linked board) was reported after the switch and saved into the new board. Now the board
  on screen is read directly before every switch, and reports that arrive while the next
  board loads are ignored.

## Making the AI finish the job (small models)

Tested with Qwen3 4B and Qwen2.5 7B on "draw a family tree", then "add a spouse for John and
two children each for Alice and Mike":

- **It described work instead of doing it.** When you asked for a change and the AI stops,
  Patoboard shows it the board as it is now and asks whether everything is there; if nothing
  was changed yet, the next turn *must* call a tool (`tool_choice: required`). A reply that
  only promises work ("Let me add…") is nudged too.
- **It copied a note instead of acting.** Earlier answers were sent back with
  "[board edits made: …]"; the model then wrote that line itself. Those notes are gone.
- **One call for a whole diagram:** `add_diagram` (shapes + arrows, laid out as a tree or a
  flow). A shape whose label is already on the board is reused, not drawn again, and new
  shapes hang under the shape they connect from. Duplicate arrows are refused.
- **Thinking is skipped while drawing** (it made a 4B model take 220 s instead of 15 s).
- A tool call cut off by the length limit goes back to the model as an error to retry in
  smaller pieces, instead of failing the answer.
- Still true: a small model can claim one more change than it made. The "Board edits" card
  shows what was really done.

## What phase 7 found (and the full test pass)

A test agent went through every feature in the browser harness and found 24 issues; all
high and medium ones are fixed, and most low ones:

- **Switching projects could lose the last change** (or save a note into the new project):
  everything of the open project is now saved before another one is opened.
- **"Undo AI changes" didn't undo large AI edits** (the editor keeps 100 undo steps and every
  typed letter is one) **and could remove your own later edits**: the undo history is
  unlimited while the AI works, and undoing the AI now reverts only its changes.
- Stop during a multi-shape drawing keeps and reports what was drawn;
  the Style panel and shape library have a background; Esc works while the board has focus;
  narrow windows (down to 1000 px) keep every tool reachable; tabs scroll to the active one;
  Settings keeps errors and unsaved project instructions; model names are tidy everywhere.
- **macOS asks once for Desktop access** when Patoboard runs as an app (a project folder on
  the Desktop). A development build asks again after each rebuild, since its signature changes.

## What phase 8 found

- **Whisper builds into the app.** `whisper-rs` compiles whisper.cpp with Metal in about 40 s,
  so there is no separate speech program to install; only the speech model is downloaded.
- **Vision needs two files.** llama.cpp runs a vision model with its image encoder
  (`--mmproj`); the model list downloads both and the progress bar covers both.
- **The editor's handles are images made at start-up**, so they are made again in amber
  (and again when the theme changes), and handed to the editor's handlers.
- **Whisper large-v3 turbo, for real:** downloaded through Settings (574 MB, checksum
  checked). macOS's own voices read test sentences: English came back word for word, Arabic
  ("أضف خطوة باسم إعادة إرسال الرابط…") right apart from two hamzas; about 3 s each once loaded.
  In the app, the microphone → 16 kHz → Whisper → message box chain works.
- **Whisper "hears" words in silence** ("Hello", "Thank you"). A recording that is nearly
  silent is now not transcribed ("Nothing was heard"). Echo cancellation is on, so sound
  from the Mac's own speakers (music, calls) is not typed either.
- **Qwen2.5-VL 3B, for real:** downloaded through Settings (image encoder first, then the
  model, 2.8 GB). Given a picture of a flowchart it listed "Sign up → Choose plan → Pay"
  exactly (model loads in 1.5 s, answers in 3.8 s). In the app, asking about a selection of
  the board (John, Jane, Bob) named all three shapes, but misread one arrow: the 3B model
  reads text in pictures well, connections less so. The 7B model should do better.
- **The AI invented facts** (asked to draw the Al Saud family tree, it wrote real-looking but
  wrong names). Now the AI first asks itself whether a request needs real-world facts; if so
  it draws the structure with placeholders ("Name?") and asks you for the details. Rules
  against inventing names, dates and numbers are also in the instructions, and a reply that
  ends in a question to you is accepted as a good answer instead of being pushed to edit.

## One conversation per project

Each project has a single conversation with the AI instead of a list of sessions.
- **New topic** (⌘N, the button at the top of the chat) puts a divider in the conversation:
  the AI starts fresh after it, but the earlier messages stay readable above.
- Only the current topic is sent to the model. When it outgrows the model's memory, the
  oldest messages are left out and the topic's running summary (written when the chat goes
  quiet) stands in for them.
- Older projects: their sessions are merged in date order, each starting a topic named after
  it. The old files are moved to `.pboard/sessions/merged/`, not deleted.
- The left panel shows the open project's boards instead of its sessions.

## Pictures: the image model looks, the main model thinks

A main model that can't see (Qwen3) gets pictures described by an image model (Qwen2.5-VL):
the selection on the board and @mentioned images go to the image model first, which writes
a precise description (shapes, text, arrows and their direction); the main model gets that
text and does the reasoning and the board edits. Settings → AI model → **Model for images**
(Automatic, a model, or Off). It costs a few seconds while the two models swap; questions
without pictures are unchanged. A main model that can see still gets the pictures directly.

Found while testing it: "Which arrows **connect** them?" was taken as a change request (the
AI renamed "John" to "John"). Open questions (what / which / how…, ما / كيف…) no longer get
the board tools, and a rename to the same text is refused.

## The AI panel's tabs: Chat · Format · History · Project assets

- **Format:** colours (the AI's palette), lines, text and arrangement of the selection, with
  Patoboard's own controls; "More options…" opens the full style panel; "Ask AI about this".
- **History:** the board's versions, moved from a separate window into the panel.
- **Project assets:** every file placed on any of the project's boards, grouped by format
  (PDF, PNG, MD…), with the boards it is on; click to preview, ◎ to find it on the board.

## Quick wins from the design review

- **Amber means the AI, and only the AI:** its cursor, status, edits and models. What you
  select or press (board rows, tools, Insert, templates, radios, selection handles) is ink.
- **"Search or ask… ⌘K"** in the top bar. The ⌘K menu has icons, a Recent group, boards and
  files first, and an **Ask Pato: "…"** row that sends what you typed to the AI.
- The "Demo: AI edit" button is gone; Present, History and Chat have labelled tooltips.
- **The AI's Stop is on its cursor** while it edits; the bottom island only offers Undo after.
- **Edit steps are clickable:** a step selects and flashes the shapes it names. A bare
  "Done." becomes one line saying what changed ("Added 5 shapes, connected 4 arrows.").
- **"Board | + Files"** is a visible switch, with the number of @mentioned files; the model
  pill says "ready", "loading…" or "looking…".
- **Small windows (< 1200 px):** the projects panel floats over the board and closes when
  you click the board; zoom − / + always stay.
- **Left panel:** the open project's boards and files (● = on this board).
- **Arabic:** step labels are translated ("أضف «…»", "اربط … بـ …"); names are isolated.
- **The duck:** "What should we work on?" in an empty chat, and it bobs while the AI thinks.
  New board starts with "Describe it, and the AI draws it".

## Web look-up, links, memory

- **Wikipedia (Settings → AI model → Look facts up on Wikipedia; off by default).** When a
  question needs real-world facts (the model is asked first) or asks to search, Patoboard
  writes a short query (English, plus Arabic for Arabic questions), takes Wikipedia's top 8
  titles, lets the model pick the pages that fit (Wikipedia's ranking is rough), reads them,
  and the AI answers from them with [1] citations; the pages show under the answer as chips.
  Only the search words leave the Mac. General web search engines need an API key or forbid
  automated use, so they are not used.
- Tested: "Who founded Saudi Arabia and when?" → Ibn Saud, Riyadh 1902, cited, in 7 s with
  Qwen3 4B. An Arabic family tree got the right root and real kings, but Qwen3 4B still
  added names the pages don't contain: use Qwen3 8B for this kind of work.
- **Links pasted in the chat are read** (the page's text is given to the AI, and cited).
- **"Remember that…" / "تذكر أن…"** saves the fact in `.pboard/memory.md` (shown as a
  "Remembered" chip; editable in Settings → Project); every later answer knows it.
- Shape names the AI gets slightly wrong ("verify email address" for "Verify e-mail
  address", Arabic letter forms) now still find the shape.

## Safety fixes from the workflow review

- "Edit and send again" only on messages of the current topic (it used to delete every later
  topic of the project's conversation).
- While the AI is editing a board you can't switch boards or projects (its edits went to
  the board you switched to).
- Quitting (⌘Q or the menu bar icon) saves the board's last change, an open note and the
  history version first.
- A save that fails is retried instead of dropped; while "changed outside the app" waits
  for your choice, your edits wait in memory instead of overwriting the other version.
- Each project reopens on the board you had open; **Duplicate board** (⇧⌘D, tab menu);
  ⌘[ / ⌘] previous / next board.

## Family trees from Wikidata, and a fact check

- **Family trees and genealogies** (with "Look facts up" on) are no longer written by the
  model: Wikidata stores who is whose child (P40), with Arabic and English names and birth
  and death years. Patoboard finds the person (a family or dynasty stands for its founder,
  then the male line is followed), adds whole generations while the tree stays under 60
  people, and draws it itself. Tested: "draw the genealogy of the house of saud" → Muhammad
  bin Saud (1679–1765) → … → Abdul Rahman bin Faisal → Abdulaziz (Ibn Saud, 1876–1953) and
  his brothers: 33 people, 5 generations, every link as recorded. The next generation (49)
  is left out to stay readable; ask for one person's tree to see their children.
- If Wikidata has nothing, the AI says so instead of drawing a guessed tree.
- **Fact check:** after an answer that used web pages, every name the AI wrote on the board
  that the pages don't contain is listed under the answer ("Check these: …").
- Wikimedia limits bursts of requests; Patoboard paces them and waits once when told to.

## Projects: details, remove or delete

- **Project details** (project menu, or Settings → Project): folder (Show in Finder),
  created, last change, size and file count, Patoboard's data and history size, boards with
  their shapes and arrows, your files by kind, the conversation, memory and instructions.
- **Remove or delete…**: take it off the list (files stay), move Patoboard's data (`.pboard`)
  to the Trash (your files stay), or move the whole folder to the Trash. Both go to the
  macOS Trash, so they can be put back. Your home folder or a disk is never deleted.

## Claude Code (MCP server)

Patoboard has an MCP server so Claude Code (or any MCP client) can read and edit boards
while you watch. Settings → AI model → **Claude Code** → "Let Claude Code use Patoboard",
then run the command shown there once, for example:

```bash
claude mcp add --transport http patoboard http://127.0.0.1:39417/mcp --header "Authorization: Bearer <token>"
```

- Off by default. Listens on 127.0.0.1 only; every request needs the token (401 without it);
  requests from web pages (another Origin) are refused. "New token" makes the old one stop
  working. The setting and token live in `~/Library/Application Support/Patoboard/mcp.json`.
- Transport: MCP Streamable HTTP with JSON answers (protocol 2025-06-18, 2025-03-26,
  2024-11-05). Patoboard must be running.
- Tools: `get_state`, `open_project`, `open_board`, `create_board`, `read_board` (shapes
  with ids, arrows, optional board XML), `view_board` (a PNG), `list_files`, `read_file`,
  and the board tools Patoboard's AI uses, with the same checks: `add_diagram`,
  `add_flowchart`, `add_shape`, `connect`, `update_label`, `set_color`, `move_shape`, `delete`.
- Edits go to the board on screen, animated with a cursor named "Claude Code"; each one is
  one undo step ("Undo AI edit") and a History version ("Claude Code: …"). While
  Patoboard's own AI is editing, an agent's edit is refused with a clear message.
- Tested with raw MCP requests: initialize, tools/list, create a board, draw a 3-step
  diagram, colour a shape, read it back with ids, export the picture, and a clear error for
  a shape that doesn't exist.

## `.pboard`

Patoboard's folder inside a project is now `.pboard/` (it was `.board/`). Older projects are
renamed the first time Patoboard sees them, only when the folder is really Patoboard's
(it has Patoboard's `project.json`).

## Making the AI draw well (small models)

Tested with Qwen3 4B on real requests (a café's ordering flow, an org chart, an Arabic mind map,
edits to an existing flow) and a set of scenarios: `cargo test --lib real_scenarios -- --ignored
--nocapture` with `PATOBOARD_MODEL_PATH` set (`PATOBOARD_ONLY=n` runs one; `PATOBOARD_DEBUG=1`
prints the plan, the fact-check decision and refused tool calls). What testing found and what
fixed it:

- **Vague, sentence-long or out-of-order steps.** A new diagram is now **planned first** (with
  thinking, in English, which the model handles best) as `key: label (kind)` lines and arrows,
  then drawn from the plan in one `add_diagram` call, with labels translated for Arabic.
  Planning runs for "draw/design … flowchart/diagram/mind map" and for any drawing on an empty
  board; not for small edits ("same size as the other steps").
- **Shapes by meaning**, decided in code (`tools::kind_for`), not by the model: start and end
  words → ovals; databases → cylinders; documents → document shapes; the internet → clouds;
  a label ending in "?" → a decision. In a process drawn on an empty board the first and last
  steps are ovals. Person figures appear only next to systems (a user beside a browser and a
  server); a diagram of roles (an org chart) is all boxes and has no start/end ovals.
- **Labels and arrows:** labels start with a capital letter; repeated labels, "yes"/"no"
  drawn as shapes and arrow labels that only repeat a shape's name are refused or dropped; a
  choice's branches carry its options ("card" / "cash"), a yes-or-no question's "yes" / "no".
- **Inserting into a flow:** `insert_step` puts a step after another, moves the later shapes
  along and reconnects the arrows. "Add X after Y" answered with `add_shape` next to a step that
  already leads on is turned into an insertion in code, since small models rarely pick it.
- **Guards on the model's calls:** a made-up `near` or `source` ("none") means free space or no
  source, not an error (errors made the model narrate retries); colour and shape changes need
  the request to ask for them; a shape already on the board isn't drawn again; Arabic labels
  are cleaned of stray Latin or Chinese letters.
- **Answers:** text written alongside tool calls ("Let me try again…") stays out of the saved
  answer; a reply that only repeats the question is sent back once; internal ids like "(s3)"
  are removed; the hidden reminder appended to questions is never mentioned.
- **The board summary** gives each shape's kind (sticky note, decision diamond, freehand
  drawing…), colour and size, and connections with both ends named and their style (dashed,
  two-way). `set_kind` changes a shape's kind; a shape without text can be named by its kind
  ("the drawing").
- **Wikipedia** is skipped for "how X works", recipes and step lists (general knowledge) and
  for edits that name shapes already on the board.
- **The view** zooms out after the AI draws when the drawing doesn't fit.
- **Leftover engines:** a force-quit Patoboard left `llama-server` running (four at once used
  ~14 GB and caused "Compute error"). The engine's process id is kept next to its log, and an
  engine an earlier run left behind is stopped before a new one starts.

Still weak with a 4B model: results vary from run to run, Arabic content can contain an odd
step, and planning adds 20–60 seconds before a new diagram appears.

## Building on Linux and Windows

Patoboard builds on macOS, Linux and Windows (`.github/workflows/build.yml` checks all three).
The system-specific parts: whisper.cpp uses Metal only on macOS; the AI engine download picks
llama.cpp's build for the system and processor (`llama-server.exe` on Windows, started without
a console window) and is unpacked with the `zip` crate; leftover engines are stopped with
`ps`/`kill` or `tasklist`/`taskkill`; memory size comes from `sysctl`, `/proc/meminfo` or
PowerShell; Paste in Patoboard's own menu reads `pbpaste`, `wl-paste`/`xclip`/`xsel` or
PowerShell; PDF export and project zips are made in Rust (`png`, `flate2`, `zip`), so they no
longer need macOS's `sips` and `zip`. On Linux and Windows the window has a normal title bar,
so the room kept for macOS's traffic lights is removed there.
