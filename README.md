<img src="apps/desktop/src/assets/recallos-mark.svg" width="80" height="80" alt="RecallOS">

# RecallOS

RecallOS keeps a private knowledge graph for school, projects and personal work. Browse connections in a 3D web, follow a source back to its document, or ask Chat to propose an edit. A Raspberry Pi hosts the database. The desktop app runs on macOS and Windows.

[Desktop downloads](https://github.com/etphli/RecallOS/releases) · [Interactive demo](https://etphli.github.io/RecallOS/demo/) · [Trailers](https://etphli.github.io/RecallOS/#trailers) · [Integration guide for AI agents](docs/agent-integration.md)

Follow a physics assignment back to its teacher’s email and raw data in [Follow the thread (MP4)](https://etphli.github.io/RecallOS/assets/trailer-explore.mp4). See what an AI app can read and how to review and undo an edit in [Nothing changes without you (MP4)](https://etphli.github.io/RecallOS/assets/trailer-chat.mp4).

## Install RecallOS

Download the DMG for an Apple Silicon Mac, or the x64 MSI or setup EXE for Windows. Open the DMG and drag RecallOS into Applications, or run one of the Windows installers. The macOS build uses ad-hoc signing and the Windows installers are unsigned. Every release includes SHA-256 checksums.

On first launch, the sample workspace lets you explore fictional data. To use your own graph, open the connection menu and pair the app with your hub. Close the main window to keep it running in the tray. The connection menu also has a start-at-login setting.

## Find a connector

Open **Connectors** and search by provider, category or format. The catalog includes 61 sources. Click **Connect** to paste a credential for an API source such as GitHub or Google Drive. Click **Import** to bring in a file such as Obsidian notes, Jira issues, calendar events or browser bookmarks. Choose a destination domain when connecting or importing. [Connector setup](docs/connectors.md)

## Choose where Chat runs

For a paired workspace, choose **This Mac** or **Paired hub** in Chat, then select a model and speed. **Fast** is available for models whose Codex catalog offers priority service. With **This Mac**, interactive Chat uses the desktop's Codex sign-in and your Pi can stay signed out. [Chat setup](docs/pi.md#use-the-macs-codex-account-for-chat)

## Find files and T3 Code conversations

Open **Settings → AI settings** to choose the Codex model and speed. In **Connectors → Files on this device → Watch folders**, click **Sync Downloads and Desktop**. RecallOS finds both system folders and asks once before syncing existing files and future changes. For a different folder, select **Sort School and Personal with AI** and use **Choose folder…**. RecallOS sends the filename and up to 4,000 characters of supported documents to OpenAI. It files uncertain documents in Personal and asks you to review them.

Press **⌘K** on Mac or **Ctrl+K** on Windows and choose **Search T3 Code** to look up local conversation titles and message excerpts. This search reads the T3 Code database on your computer. [Desktop setup and supported files](docs/desktop-native.md)

## Build the desktop locally

Install Rust, Node.js 24, and the [Tauri build prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform. From this checkout:

```sh
cd apps/desktop
npm ci
npm run tauri -- dev
```

## Host a hub

Use the [Pi setup guide](docs/pi.md) for an always-on service. To run a disposable hub locally:

```sh
cargo run -p recallos-hub -- --database ./demo.sqlite client create --name desktop --admin
cargo run -p recallos-hub -- --database ./demo.sqlite serve --bind 127.0.0.1:8765
```

The first command prints a private pairing token. Enter the token and `http://127.0.0.1:8765` in the native desktop connection dialog.

## Development

- [Hub endpoints and permissions](docs/api.md)
- [Streaming chat protocol](docs/streaming.md)
- [Native desktop commands and cache](docs/desktop-native.md)
- [Codex and MCP integration](docs/ai.md)
- [Connector setup](docs/connectors.md)
- [School Microsoft browser and export setup](docs/pi-interactive.md)
- [Breezer profile sharing](docs/breezer.md)

```sh
cargo test --locked --workspace
cargo build --locked --workspace
python3 tests/hub_smoke.py target/debug/recallos-hub
cd apps/desktop
npm ci
npm test
npm run build
npm run smoke
node scripts/live-hub.mjs
cargo test --locked --manifest-path src-tauri/Cargo.toml
npm run tauri -- build
```

RecallOS is available under the [MIT license](LICENSE).
