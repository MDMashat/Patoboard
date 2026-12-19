<p align="center">
  <img src="design/logo-mdi/app-icon.png" width="128" alt="Patoboard logo: a duck">
</p>

<h1 align="center">Patoboard</h1>

A whiteboard for your ideas, with an AI that runs entirely on your computer.

Open any folder as a project, think on an infinite board, and ask Pato, the AI, to draw
flowcharts, mind maps and processes, explain what's on the board, or change it for you.
Your boards and conversations stay on your computer: the AI model runs locally. (Only if you turn
it on, looking facts up sends search words to Wikipedia, Wikidata, PubMed or OpenAlex; links you paste are
fetched.)

![Patoboard: the AI drew a food delivery app’s architecture from a description](docs/screenshot.jpg)

**Status:** early (version 0.3.0). Used day to day on macOS; Linux and Windows builds are new,
so expect rough edges there.

## Download

Get the installer for your computer from [Releases](https://github.com/MDMashat/Patoboard/releases):
a `.dmg` for macOS (Apple silicon), an `.msi` or `-setup.exe` for Windows, and an `.AppImage`,
`.deb` or `.rpm` for Linux. The macOS app is not signed yet: the first time, open it, then
allow it in **System Settings → Privacy & Security → Open Anyway**. Settings → About tells you when a
newer version is out.

## What it does

- **A board per idea.** Projects are ordinary folders; each can hold several boards. Files in the
  folder (PDFs, notes, images, code) can be put on the board and previewed.
- **An AI that draws.** "Design a flowchart of how a payment works", "add a Cancel step after
  the check", "turn this box into a database". It plans the diagram, picks shapes and arrows by
  meaning, lays it out so arrows go around shapes (ELK), and you watch its cursor draw. One click undoes
  its changes.
- **The right diagram for the question.** Flowcharts with the standard symbols, system architectures,
  database designs with crow's-foot relations, class diagrams, timelines and mind maps.
- **Restyle by asking, or by hand.** "Make it look hand-drawn", "give the database a red dashed
  border"; or use the Format tab: colours, gradients, fonts, arrow ends, text position and effects.

  ![The Format tab: fill, line, text and layout options for the selected shape](docs/screenshot-format.jpg)

- **Code on the board.** Ask for a script or an exact calculation: the AI saves a Python or
  JavaScript file in the project and puts it on the board. It runs only when you click **Run**:
  in the project folder, for at most 30 seconds, and on macOS with no network and no writing
  outside the project. The output comes back to the AI; it can run the same file again later.
- **An AI that reads.** It sees the board (shapes, their kinds, colours and connections), what
  you selected and your project's files.
- **Trusted sources, cited.** If you allow it, the AI looks facts up on Wikipedia (in English and in
  the question's language) and Wikidata, and health or
  research questions also in PubMed and peer-reviewed journals (OpenAlex). It cites them as [1],
  [2], and each board's **References** (under Assets) lists them in IEEE style. Delete one and the
  AI won't use it on that board again.
- **A conversation per board**, so boards don't mix. A meter shows how much of the model's memory
  the conversation uses and what for, and long conversations are **compacted** automatically so
  they can go on (a switch in Settings).
- **English, Arabic, Spanish and French**, with a full right-to-left layout for Arabic.
- **Voice input** (Whisper, offline) and **pictures**: a vision model describes an image or
  a selection for the main model.
- **Updates:** at start, Patoboard asks GitHub whether a newer release is out and shows a
  Download button if so. Settings → Board & app turns this off; Settings → About checks any time.
- **History** of every board, **presentation mode**, **templates**, **export** (PNG, SVG, PDF,
  board files) and a **⌘K** menu for everything.
- **Claude Code / MCP:** an optional local MCP server lets agents such as Claude Code read and
  edit your boards (off by default, protected by a token). See [Use Patoboard from Claude
  Code](#use-patoboard-from-claude-code).

## Use Patoboard from Claude Code

Patoboard has a built-in [MCP](https://modelcontextprotocol.io) server, so
[Claude Code](https://claude.com/claude-code) (or any agent that speaks MCP) can work on your
boards while you watch: read them, look at them, draw diagrams, edit shapes and read the
project's files.

**Turn it on:** Settings → AI model → **Claude Code** → tick *Let Claude Code use Patoboard*.
Patoboard shows a command; run it once in a terminal to connect Claude Code:

```bash
claude mcp add --transport http patoboard http://127.0.0.1:39417/mcp --header "Authorization: Bearer <your token>"
```

Copy the command from Settings rather than typing it: it holds your own secret token. Then ask
Claude Code things like *"Look at my Patoboard board and add the missing steps"* or *"Draw the
architecture of this repo on a new Patoboard board"*.

**What it can do**

| Tool | What it does |
|---|---|
| `get_state` | The open project and board, the project's boards and all projects |
| `open_project`, `open_board`, `create_board` | Switch project or board, or make a new board |
| `read_board` | The board's shapes and arrows (optionally its XML) |
| `view_board` | A picture (PNG) of the board |
| `list_files`, `read_file` | The project's files, and their text (Markdown, code, PDF…) |
| `add_diagram`, `add_flowchart`, `add_shape`, `insert_step`, `connect` | Draw on the board |
| `update_label`, `set_kind`, `set_color`, `move_shape`, `delete` | Change what is there |

**Safe by default**

- Off until you turn it on, and it listens only on your own computer (`127.0.0.1`, port 39417).
- Every request needs the secret token; *New token* in Settings makes a new one, so the old
  command stops working.
- Requests from web pages are refused, so a website can't reach it.
- Claude Code edits only the board you have open, and you watch its cursor draw. Undo, or the
  board's History, takes its changes back like any other edit.

## Requirements

- **macOS** (Apple Silicon recommended: the AI runs on the GPU through Metal), **Linux** or
  **Windows 10/11**. On Linux and Windows the AI and voice input run on the CPU, which is
  slower; a recent processor and the smaller models work best.
- Memory for the model you choose:

  | Model | Download | Memory |
  |---|---|---|
  | Qwen3 4B | 2.5 GB | 8 GB or more |
  | Qwen3 8B (recommended) | 5 GB | 16 GB or more |
  | Qwen3 14B | 9 GB | 32 GB or more |
  | Qwen2.5-VL 3B / 7B (for pictures) | 2–6 GB | 8 / 16 GB |

  Models already downloaded by Ollama, LM Studio or other local AI apps are found and used as
  they are, with no second download.

## Build and run

You need [Rust](https://rustup.rs) and CMake (for the speech-to-text engine), plus:

- **macOS:** Xcode's command line tools (`xcode-select --install`) and `brew install cmake`.
- **Linux** (Debian/Ubuntu names):
  `sudo apt install libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev libssl-dev build-essential cmake pkg-config clang libclang-dev`.
  Paste from Patoboard's own right-click menu uses `wl-paste` (Wayland) or `xclip`/`xsel` (X11).
- **Windows:** Visual Studio Build Tools (C++), CMake and LLVM (for `libclang`). The WebView2
  runtime comes with Windows 10/11.

```bash
git clone <this repository> patoboard
cd patoboard/src-tauri
cargo run                          # opens the last project, or "Start with a folder"
cargo run -- ~/Desktop/my-project  # opens that folder as a project
```

The first run asks which AI model to use and downloads it if needed (the AI engine,
llama.cpp's `llama-server`, is downloaded the same way when your computer doesn't already have one).

To build an installable app (a `.app` and `.dmg` on macOS, `.deb`, `.rpm` and `.AppImage` on
Linux, an `.msi` and `.exe` installer on Windows):

```bash
cargo install tauri-cli --version "^2"
cd src-tauri && cargo tauri build
```

The result is unsigned, so macOS and Windows ask you to confirm before opening it the first time.

## Where things are stored

- A project's boards, conversations (one per board) and history live in a hidden `.pboard/` folder inside the
  project's folder. Your own files are never changed unless you ask.
- Models, settings and the list of projects: `~/Library/Application Support/Patoboard/` (macOS),
  `~/.local/share/Patoboard/` (Linux), `%APPDATA%\Patoboard\` (Windows).

## Tests

```bash
cd src-tauri && cargo test --lib
```

The [Build](.github/workflows/build.yml) workflow builds and tests on every push (macOS, Linux and Windows).

Slower tests that need a real model or the network are skipped by default; for example, a set of
everyday requests (flowcharts, mind maps, questions, edits, Arabic) checked against a model:

```bash
PATOBOARD_MODEL_PATH=/path/to/model.gguf cargo test --lib real_scenarios -- --ignored --nocapture
```

## Project layout

| Path | What it is |
|---|---|
| `src-tauri/src/` | The app's core in Rust: projects, boards, history, the AI agent and its tools, models, MCP |
| `ui/` | The window: plain HTML, CSS and JavaScript (`ui/js/app.js` is the entry point) |
| `ui/editor/` | The board editor's runtime files, copied by `scripts/vendor-editor.sh` |
| `design/logo-mdi/` | Sources of the duck and the app icon |
| `docs/DEVELOPMENT.md` | How it was built, phase by phase, and what testing found |

## Licence and credits

Patoboard is made by Mouhamad D. Mashat, written together with [Claude Code](https://claude.com/claude-code), and
released under the [Apache License 2.0](LICENSE).

It builds on open-source work, listed in [NOTICE](NOTICE) and in Settings → About: the board
editor is [draw.io](https://github.com/jgraph/drawio) (Apache-2.0), the duck comes from
[Material Design Icons](https://pictogrammers.com) (Apache-2.0), the AI runs on
[llama.cpp](https://github.com/ggml-org/llama.cpp) (MIT), speech-to-text is
[whisper.cpp](https://github.com/ggml-org/whisper.cpp) (MIT), and the app framework is
[Tauri](https://tauri.app) (MIT / Apache-2.0). When [Atomic Chat](https://atomic.chat)
(Apache-2.0) is installed, its AI engine and models are reused.
