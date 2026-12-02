# RecallOS 0.1.0 release review

Reviewers scored the working app, its public preview and the evidence available in each round. Scores are individual judgments out of ten. A fixture result indicates that a connector handled the tested data. Live account consent and school MFA require the account holder.

## Round 1

| Feature | GPT-6.1 Sol | GPT-6.2 Sol | Gemini 4 Hydrogen |
| --- | ---: | ---: | ---: |
| First launch, pairing and sample workspace | 8 | 8 | 9 |
| 3D Web, filtering and large graphs | 8.5 | 9 | 9 |
| Tree, backlinks, sources and editing | 6 | 8 | 9.5 |
| Search and keyboard navigation | 6.5 | 7 | 8.5 |
| Chat streaming, reasoning summaries and cancellation | 7 | 8 | 9 |
| Graph previews, conflicts and undo | 8.5 | 7 | 9.5 |
| Selected-file edits and undo | 8.5 | 7 | 8.5 |
| Startup questions | 8 | 6 | 7.5 |
| Folder watching and background operation | 6.5 | 8 | 8.5 |
| Offline cache, reconnect and revocation | 6.5 | 5 | 7.5 |
| Organato and Canvas | 7.5 | 7 | 8 |
| Microsoft sources and Pi session | 6.5 | 7 | 8 |
| Google Drive, Gmail and Calendar | 7 | 7 | 8 |
| GitHub, Claude and Breezer | 7.5 | 7 | 8.5 |
| Sync controls and domain rules | 7.5 | 8 | 8.5 |
| Client grants, audit, MCP and profile sharing | 8.5 | 7 | 8.5 |
| Codex ingestion, profiles and hybrid search | 7.5 | 6 | 8 |
| Accessibility and visual identity | 7.5 | 8 | 9 |
| Installers, CI, Pi deployment and docs | 8 | 8 | 8.5 |
| Website, demo and trailers | 8.5 | 9 | 8.5 |
| **UX** | **7** | **7.5** | **8.4** |
| **Functionality** | **7.1** | **7** | **8.3** |
| **Visual quality** | **8.3** | **8.5** | **9.2** |
| **Overall** | **7.4** | **7.3** | **8.6** |

The two Sol reviewers independently reproduced stale data after access changes. The fixes refresh the authorized graph after sync, on reconnect and while the app is open. Losing a grant clears the previous workspace. Other reproductions covered typed properties changing on blur, links missing after undo, stale imported links, incomplete diffs and a failed file undo consuming its handle. Regression tests now exercise each case.

The subsequent candidate adds bounded chat follow-ups, scoped source-text search, text-only hybrid ranking, in-place token rotation and startup questions triggered by real imports. Startup questions show the source and have their own row above the status bar.
