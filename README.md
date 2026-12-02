<img src="apps/desktop/src/assets/recallos-mark.svg" width="80" height="80" alt="RecallOS">

# RecallOS

RecallOS keeps a private knowledge graph for school, projects and personal work. Browse connections in a 3D web, follow a source back to its document, or ask Chat to propose an edit. A Raspberry Pi hosts the database. The desktop app runs on macOS and Windows.

[Desktop downloads](https://github.com/etphli/RecallOS/releases) · [Interactive preview](https://etphli.github.io/RecallOS/)

## Run the desktop

Install Rust, Node.js 24, and the [Tauri build prerequisites](https://v2.tauri.app/start/prerequisites/) for your platform. From this checkout:

```sh
cd apps/desktop
npm ci
npm run tauri -- dev
```

Open the sample workspace to explore with fictional data. Pair the native app with your hub to use your own graph. Each AI client receives its own domain grants and write policy.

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
- [Breezer profile sharing](docs/breezer.md)

```sh
cargo test --locked --workspace
cargo build --locked --workspace
python3 tests/hub_smoke.py target/debug/recallos-hub
cd apps/desktop
npm ci
npm test
npm run build
cargo test --locked --manifest-path src-tauri/Cargo.toml
npm run tauri -- build
```

RecallOS is available under the [MIT license](LICENSE).
