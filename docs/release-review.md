# RecallOS release review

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

## Round 2

The panel reviewed `de1305d`. It found an offline search regression, a Windows watch failure on coarse timestamps, and an incorrect variable in MCP setup. Opus also identified notifications stacking over the inspector and inconsistent domain colours. Publication was pending during this review.

| Feature | GPT-6.1 Sol | GPT-6.2 Sol | Gemini 4 Hydrogen | Claude Opus 5.5 |
| --- | ---: | ---: | ---: | ---: |
| First launch, pairing and sample workspace | 8.5 | 8.5 | 9 | 8 |
| 3D Web, filtering and large graphs | 8.5 | 9 | 9 | 9 |
| Tree, backlinks, sources and editing | 8.5 | 8.5 | 9.5 | 8 |
| Search and keyboard navigation | 8.5 | 7.5 | 9 | 8 |
| Chat streaming, reasoning summaries and cancellation | 8 | 8 | 9.2 | 8 |
| Graph previews, conflicts and undo | 8.5 | 8.5 | 9.5 | 8.5 |
| Selected-file edits and undo | 8.5 | 8.5 | 8.8 | 8 |
| Startup questions | 8.5 | 8.5 | 9 | 7 |
| Folder watching and background operation | 8 | 7 | 8.5 | 7 |
| Offline cache, reconnect and revocation | 8.5 | 7.5 | 9 | 7 |
| Organato and Canvas | 7.5 | 7 | 8 | 7.5 |
| Microsoft sources and Pi session | 7.5 | 7 | 7.5 | 7 |
| Google Drive, Gmail and Calendar | 7.5 | 7 | 7.5 | 7 |
| GitHub, Claude and Breezer | 8 | 7.5 | 8.5 | 7.5 |
| Sync controls and domain rules | 8.5 | 8.5 | 8.5 | 8 |
| Client grants, audit, MCP and profile sharing | 7.5 | 8.5 | 9 | 8 |
| Codex ingestion, profiles and hybrid search | 8 | 7.5 | 8.5 | 7.5 |
| Accessibility and visual identity | 8 | 8.5 | 9 | 8 |
| Installers, CI, Pi deployment and docs | 8 | 6.5 | 8.2 | 8 |
| Website, demo and trailers | 9 | 7.5 | 8.5 | 8.5 |
| **UX** | 7.8 | 8 | 8.8 | 7.8 |
| **Functionality** | 8.2 | 7.8 | 8.7 | 7.6 |
| **Visual quality** | 8.5 | 8.6 | 9.2 | 8.4 |
| **Overall** | 8.1 | 8 | 8.9 | 7.8 |

## Round 3

The panel reviewed `434a4b0` and the first live Pages deployment. The deployed demo still used an older bundle. The reviewers also identified an occasionally future-dated example, a custom Pi viewer port that required manually copying the URL, and the missing indication when an AI turn supplies no reasoning summary. Administrative recovery via the Pi CLI remains available.

| Feature | GPT-6.1 Sol | GPT-6.2 Sol | Gemini 4 Hydrogen |
| --- | ---: | ---: | ---: |
| First launch, pairing and sample workspace | 8.5 | 8.5 | 9.2 |
| 3D Web, filtering and large graphs | 8.5 | 9 | 9.2 |
| Tree, backlinks, sources and editing | 8.5 | 8.5 | 9.5 |
| Search and keyboard navigation | 9 | 8.5 | 9.5 |
| Chat streaming, reasoning summaries and cancellation | 8.5 | 8 | 9.4 |
| Graph previews, conflicts and undo | 9 | 8.5 | 9.5 |
| Selected-file edits and undo | 8.5 | 8.5 | 9 |
| Startup questions | 8.5 | 8.5 | 9.2 |
| Folder watching and background operation | 8.5 | 8 | 9 |
| Offline cache, reconnect and revocation | 9 | 8.5 | 9.4 |
| Organato and Canvas | 8 | 7 | 8.2 |
| Microsoft sources and Pi session | 7.5 | 7 | 7.8 |
| Google Drive, Gmail and Calendar | 7.5 | 7 | 7.8 |
| GitHub, Claude and Breezer | 8.5 | 8.5 | 8.8 |
| Sync controls and domain rules | 8.5 | 8.5 | 8.8 |
| Client grants, audit, MCP and profile sharing | 9 | 9 | 9.2 |
| Codex ingestion, profiles and hybrid search | 8.5 | 8 | 9 |
| Accessibility and visual identity | 8.5 | 9 | 9.2 |
| Installers, CI, Pi deployment and docs | 8.5 | 8 | 8.5 |
| Website, demo and trailers | 8.5 | 8 | 9 |
| **UX** | 8.5 | 8.5 | 9 |
| **Functionality** | 8.6 | 8.3 | 9 |
| **Visual quality** | 8.7 | 8.8 | 9.3 |
| **Overall** | 8.6 | 8.4 | 9.1 |

## Round 4

Reviewers tested `147b5ac` and visited the public preview. One reviewer reproduced missing text from a raster image beside a selectable PDF header. The panel found repeated property-save notices, missing signing information at download, and public preview binaries that predated OCR and the Breezer bridge. The mean overall score was 8.68/10.

| Feature | GPT-6.1 Sol | GPT-6.2 Sol | Gemini 4 Hydrogen | Claude Opus 5.5 |
| --- | ---: | ---: | ---: | ---: |
| First launch, pairing and sample workspace | 8.5 | 8.5 | 9.2 | 8 |
| 3D Web, filtering and large graphs | 8.5 | 9 | 9.2 | 9 |
| Tree, backlinks, sources and editing | 8.5 | 8.5 | 9.5 | 8 |
| Search and keyboard navigation | 9 | 8.5 | 9.5 | 8.5 |
| Chat streaming, reasoning summaries and cancellation | 8.5 | 8.5 | 9.5 | 8 |
| Graph previews, conflicts and undo | 9 | 9 | 9.5 | 8.5 |
| Selected-file edits and undo | 8.5 | 8.5 | 9 | 8 |
| Startup questions | 8.5 | 8.5 | 9.2 | 8 |
| Folder watching and background operation | 8.5 | 8.5 | 9 | 7.5 |
| Offline cache, reconnect and revocation | 9 | 8.5 | 9.4 | 8 |
| Organato and Canvas | 8 | 7.5 | 8.2 | 7.5 |
| Microsoft sources and Pi session | 8 | 8 | 8 | 7.5 |
| Google Drive, Gmail and Calendar | 7.5 | 7.5 | 8 | 7 |
| GitHub, Claude and Breezer | 9 | 8.5 | 9.2 | 7.5 |
| Sync controls and domain rules | 8.5 | 8.5 | 8.8 | 8 |
| Client grants, audit, MCP and profile sharing | 9 | 8.5 | 9.3 | 8.5 |
| Codex ingestion, profiles and hybrid search | 8.5 | 8 | 9 | 7.5 |
| Accessibility and visual identity | 8.7 | 9 | 9.2 | 8.5 |
| Installers, CI, Pi deployment and docs | 9 | 8 | 9.3 | 7.5 |
| Website, demo and trailers | 9.2 | 9 | 9.2 | 8.5 |
| **UX** | 8.6 | 8.6 | 9.1 | 8.2 |
| **Functionality** | 8.7 | 8.4 | 9.2 | 8 |
| **Visual quality** | 8.8 | 8.9 | 9.3 | 8.6 |
| **Overall** | 8.7 | 8.6 | 9.2 | 8.2 |

## Round 5

The panel reviewed `3f3880f`, the second public preview and hardware OCR evidence. Five sequential Undo actions restored the original properties in the browser. Reviewers reproduced two further cases: a second in-flight save can replace the Undo action, and importing the same mixed PDF without working OCR can discard earlier recognized text. The mean overall score was 8.87/10.

| Feature | GPT-6.1 Sol | GPT-6.2 Sol | Gemini 4 Hydrogen |
| --- | ---: | ---: | ---: |
| First launch, pairing and sample workspace | 8.5 | 8.5 | 9.2 |
| 3D Web, filtering and large graphs | 8.5 | 9 | 9.2 |
| Tree, backlinks, sources and editing | 9 | 8.5 | 9.5 |
| Search and keyboard navigation | 9 | 8.5 | 9.5 |
| Chat streaming, reasoning summaries and cancellation | 8.5 | 8.5 | 9.5 |
| Graph previews, conflicts and undo | 9 | 9 | 9.5 |
| Selected-file edits and undo | 8.5 | 8.5 | 9.1 |
| Startup questions | 8.5 | 8.5 | 9.2 |
| Folder watching and background operation | 8.5 | 8.5 | 9 |
| Offline cache, reconnect and revocation | 9 | 8.5 | 9.4 |
| Organato and Canvas | 8 | 7.5 | 8.2 |
| Microsoft sources and Pi session | 8.5 | 8 | 8 |
| Google Drive, Gmail and Calendar | 7.5 | 7.5 | 8 |
| GitHub, Claude and Breezer | 9 | 8.5 | 9.2 |
| Sync controls and domain rules | 8.5 | 8.5 | 8.8 |
| Client grants, audit, MCP and profile sharing | 9 | 9 | 9.3 |
| Codex ingestion, profiles and hybrid search | 8.5 | 8 | 9 |
| Accessibility and visual identity | 8.7 | 9 | 9.2 |
| Installers, CI, Pi deployment and docs | 9 | 8.5 | 9.4 |
| Website, demo and trailers | 9.2 | 9 | 9.2 |
| **UX** | 8.7 | 8.6 | 9.2 |
| **Functionality** | 8.8 | 8.5 | 9.3 |
| **Visual quality** | 8.8 | 8.9 | 9.3 |
| **Overall** | 8.8 | 8.6 | 9.2 |

## Round 6

On `7e3831b` the reviewers verified sequential Undo and the same-file OCR retry guard. They found that an older source without a file fingerprint can still lose previously recognized text, and the public sample's connection menu clips at 390 px. The preview installers predated these fixes. Gemini reached its provider quota before returning a score. The mean of the three completed reviews was 8.60/10.

| Feature | GPT-6.1 Sol | GPT-6.2 Sol | Claude Opus 5.5 |
| --- | ---: | ---: | ---: |
| First launch, pairing and sample workspace | 8.5 | 8.5 | 8 |
| 3D Web, filtering and large graphs | 8.5 | 9 | 9 |
| Tree, backlinks, sources and editing | 9 | 9 | 8.5 |
| Search and keyboard navigation | 9 | 8.5 | 8.5 |
| Chat streaming, reasoning summaries and cancellation | 8.5 | 8.5 | 8 |
| Graph previews, conflicts and undo | 9 | 9 | 8.5 |
| Selected-file edits and undo | 8.5 | 8.5 | 8 |
| Startup questions | 8.5 | 8.5 | 8 |
| Folder watching and background operation | 8.5 | 8.5 | 7.5 |
| Offline cache, reconnect and revocation | 9 | 8.5 | 8 |
| Organato and Canvas | 8 | 7.5 | 7.5 |
| Microsoft sources and Pi session | 8.5 | 8 | 7.5 |
| Google Drive, Gmail and Calendar | 7.5 | 7.5 | 7 |
| GitHub, Claude and Breezer | 9.2 | 9 | 8 |
| Sync controls and domain rules | 8.8 | 9 | 8 |
| Client grants, audit, MCP and profile sharing | 9 | 9 | 8.5 |
| Codex ingestion, profiles and hybrid search | 8.5 | 8 | 7.5 |
| Accessibility and visual identity | 8.7 | 8.5 | 8.5 |
| Installers, CI, Pi deployment and docs | 9 | 8.5 | 7.5 |
| Website, demo and trailers | 9.2 | 9 | 8.5 |
| **UX** | 8.7 | 8.7 | 8.3 |
| **Functionality** | 8.8 | 8.6 | 8.1 |
| **Visual quality** | 8.8 | 8.9 | 8.6 |
| **Overall** | 8.8 | 8.7 | 8.3 |

## Round 7

Both reviewers independently verified retention of legacy OCR evidence and successful phone-width navigation on `ce2b27c`. Keyboard focus moved behind the opened Browse or Details sheet, and choosing an already-selected item left Browse open. The two available reviewers scored the build 8.85/10 on average.

| Feature | GPT-6.1 Sol | GPT-6.2 Sol |
| --- | ---: | ---: |
| First launch, pairing and sample workspace | 8.7 | 8.5 |
| 3D Web, filtering and large graphs | 8.5 | 9 |
| Tree, backlinks, sources and editing | 9 | 9 |
| Search and keyboard navigation | 9 | 8.5 |
| Chat streaming, reasoning summaries and cancellation | 8.5 | 8.5 |
| Graph previews, conflicts and undo | 9 | 9 |
| Selected-file edits and undo | 8.5 | 8.5 |
| Startup questions | 8.5 | 8.5 |
| Folder watching and background operation | 9 | 9 |
| Offline cache, reconnect and revocation | 9 | 8.5 |
| Organato and Canvas | 8 | 7.5 |
| Microsoft sources and Pi session | 8.7 | 8.5 |
| Google Drive, Gmail and Calendar | 7.5 | 7.5 |
| GitHub, Claude and Breezer | 9.2 | 9 |
| Sync controls and domain rules | 8.8 | 9 |
| Client grants, audit, MCP and profile sharing | 9 | 9 |
| Codex ingestion, profiles and hybrid search | 8.5 | 8 |
| Accessibility and visual identity | 9 | 8.5 |
| Installers, CI, Pi deployment and docs | 9 | 8.5 |
| Website, demo and trailers | 9.2 | 9 |
| **UX** | 8.9 | 8.8 |
| **Functionality** | 8.9 | 8.7 |
| **Visual quality** | 8.9 | 8.9 |
| **Overall** | 8.9 | 8.8 |

## Round 8

All three reviewers recommended releasing `eff1e96` once the tagged installers pass their launch checks and the downloads are verified. All 30 site checks passed, including keyboard navigation at 390 px. The panel noted that Tab is required to move through Explorer rows and that the narrow sheets leave the header accessible. The release workflow waits for published artifacts and checksum verification before deploying Pages. Mean overall score: 8.67/10.

| Feature | GPT-6.1 Sol | GPT-6.2 Sol | Claude Opus 5.5 |
| --- | ---: | ---: | ---: |
| First launch, pairing and sample workspace | 8.7 | 8.5 | 8 |
| 3D Web, filtering and large graphs | 8.5 | 9 | 9 |
| Tree, backlinks, sources and editing | 9.1 | 9 | 8.5 |
| Search and keyboard navigation | 9.2 | 9 | 8.5 |
| Chat streaming, reasoning summaries and cancellation | 8.5 | 8.5 | 8 |
| Graph previews, conflicts and undo | 9 | 9 | 8.5 |
| Selected-file edits and undo | 8.5 | 8.5 | 8 |
| Startup questions | 8.5 | 8.5 | 8 |
| Folder watching and background operation | 9 | 9 | 7.5 |
| Offline cache, reconnect and revocation | 9 | 8.5 | 8 |
| Organato and Canvas | 8 | 7.5 | 7.5 |
| Microsoft sources and Pi session | 8.7 | 8.5 | 7.5 |
| Google Drive, Gmail and Calendar | 7.5 | 7.5 | 7 |
| GitHub, Claude and Breezer | 9.2 | 9 | 8 |
| Sync controls and domain rules | 8.8 | 9 | 8 |
| Client grants, audit, MCP and profile sharing | 9 | 9 | 8.5 |
| Codex ingestion, profiles and hybrid search | 8.5 | 8 | 7.5 |
| Accessibility and visual identity | 9.2 | 9 | 8.5 |
| Installers, CI, Pi deployment and docs | 9 | 8.5 | 8 |
| Website, demo and trailers | 9.2 | 9 | 8.5 |
| **UX** | 9 | 8.9 | 8.4 |
| **Functionality** | 8.9 | 8.7 | 8.2 |
| **Visual quality** | 8.9 | 8.9 | 8.6 |
| **Overall** | 8.9 | 8.8 | 8.3 |

## Round 9

Reviewers used the merged 0.1.0 tag. A fresh native build with Keychain and a disposable hub passed nine first-use and authorization checks. The worker imported five public GitHub records. Scoped REST and MCP searches, immediate token rotation, stable node IDs and restart persistence passed. The rotation dialog incorrectly directed connector operators to an MCP config. Overall mean: 8.90/10.

| Feature | GPT-6.1 Sol | GPT-6.2 Sol |
| --- | ---: | ---: |
| First launch, pairing and sample workspace | 9 | 8.5 |
| 3D Web, filtering and large graphs | 8.5 | 9 |
| Tree, backlinks, sources and editing | 9.1 | 9 |
| Search and keyboard navigation | 9.2 | 9 |
| Chat streaming, reasoning summaries and cancellation | 8.5 | 8.5 |
| Graph previews, conflicts and undo | 9 | 9 |
| Selected-file edits and undo | 8.5 | 8.5 |
| Startup questions | 8.5 | 8.5 |
| Folder watching and background operation | 9 | 9 |
| Offline cache, reconnect and revocation | 9 | 8.5 |
| Organato and Canvas | 8 | 7.5 |
| Microsoft sources and Pi session | 8.7 | 8.5 |
| Google Drive, Gmail and Calendar | 7.5 | 7.5 |
| GitHub, Claude and Breezer | 9.2 | 9 |
| Sync controls and domain rules | 8.8 | 9 |
| Client grants, audit, MCP and profile sharing | 9.2 | 9 |
| Codex ingestion, profiles and hybrid search | 8.5 | 8 |
| Accessibility and visual identity | 9.2 | 9 |
| Installers, CI, Pi deployment and docs | 9.2 | 8.5 |
| Website, demo and trailers | 9.2 | 9 |
| **UX** | 9 | 8.9 |
| **Functionality** | 9 | 8.8 |
| **Visual quality** | 8.9 | 8.9 |
| **Overall** | 9 | 8.8 |

## Round 10

All three reviewers recommended shipping 0.1.1 after its platform checks. Desktop and phone Explorer navigation passed. Two reviewers independently rotated an encrypted worker credential and verified recovery. The reviewers noted that Explorer rows remain individual Tab stops. Mean overall score: 8.77/10.

| Feature | GPT-6.1 Sol | GPT-6.2 Sol | Claude Opus 5.5 |
| --- | ---: | ---: | ---: |
| First launch, pairing and sample workspace | 9 | 8.5 | 8 |
| 3D Web, filtering and large graphs | 8.5 | 9 | 9 |
| Tree, backlinks, sources and editing | 9.1 | 9 | 8.5 |
| Search and keyboard navigation | 9.4 | 9 | 8.5 |
| Chat streaming, reasoning summaries and cancellation | 8.5 | 8.5 | 8 |
| Graph previews, conflicts and undo | 9 | 9 | 8.5 |
| Selected-file edits and undo | 8.5 | 8.5 | 8 |
| Startup questions | 8.5 | 8.5 | 8 |
| Folder watching and background operation | 9 | 9 | 7.5 |
| Offline cache, reconnect and revocation | 9.2 | 9 | 8.5 |
| Organato and Canvas | 8 | 7.5 | 7.5 |
| Microsoft sources and Pi session | 8.7 | 8.5 | 7.5 |
| Google Drive, Gmail and Calendar | 7.5 | 7.5 | 7 |
| GitHub, Claude and Breezer | 9.2 | 9 | 8 |
| Sync controls and domain rules | 9 | 9 | 8 |
| Client grants, audit, MCP and profile sharing | 9.3 | 9 | 8.5 |
| Codex ingestion, profiles and hybrid search | 8.5 | 8 | 7.5 |
| Accessibility and visual identity | 9.3 | 9 | 8.5 |
| Installers, CI, Pi deployment and docs | 9.2 | 8.5 | 8 |
| Website, demo and trailers | 9.2 | 9 | 8.5 |
| **UX** | 9.1 | 9 | 8.5 |
| **Functionality** | 9 | 8.9 | 8.3 |
| **Visual quality** | 8.9 | 8.9 | 8.6 |
| **Overall** | 9 | 8.9 | 8.4 |

## Round 11

The available panel reached the requested 9.00/10 mean overall on patch candidate `be99a8d` after independent downloads of all seven stable 0.1.0 payloads, checksum verification, and review of the tested 0.1.1 changes. The two overall scores were 9.1 and 8.9. Mean UX was 9.05, functionality 8.95 and visual quality 8.90. Private account sign-in, school MFA and commercial signing were outside the available verification. These scores concern readiness of the patch and do not certify private provider behavior.

| Feature | GPT-6.1 Sol | GPT-6.2 Sol |
| --- | ---: | ---: |
| First launch, pairing and sample workspace | 9 | 9 |
| 3D Web, filtering and large graphs | 8.5 | 9 |
| Tree, backlinks, sources and editing | 9.1 | 9 |
| Search and keyboard navigation | 9.4 | 9 |
| Chat streaming, reasoning summaries and cancellation | 8.8 | 8.5 |
| Graph previews, conflicts and undo | 9 | 9 |
| Selected-file edits and undo | 8.7 | 8.5 |
| Startup questions | 8.5 | 8.5 |
| Folder watching and background operation | 9 | 9 |
| Offline cache, reconnect and revocation | 9.2 | 9 |
| Organato and Canvas | 8 | 7.5 |
| Microsoft sources and Pi session | 8.7 | 8.5 |
| Google Drive, Gmail and Calendar | 7.5 | 7.5 |
| GitHub, Claude and Breezer | 9.2 | 9 |
| Sync controls and domain rules | 9 | 9 |
| Client grants, audit, MCP and profile sharing | 9.3 | 9 |
| Codex ingestion, profiles and hybrid search | 8.5 | 8 |
| Accessibility and visual identity | 9.3 | 9 |
| Installers, CI, Pi deployment and docs | 9.4 | 9 |
| Website, demo and trailers | 9.4 | 9 |
| **UX** | 9.1 | 9 |
| **Functionality** | 9 | 8.9 |
| **Visual quality** | 8.9 | 8.9 |
| **Overall** | 9.1 | 8.9 |
