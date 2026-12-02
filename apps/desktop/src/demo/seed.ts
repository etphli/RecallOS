import type { AccessEvent, Client, ConnectorStatus, Domain, Edge, GraphNode, Proposal, Source } from "../api/types";

/**
 * Sample workspace shown on first launch and in the public preview.
 * Every person, grade and message here is fictional; the app labels it as a demo.
 */

export type Seed = {
  domains: Domain[];
  nodes: GraphNode[];
  edges: Edge[];
  sources: Source[];
  nodeSources: [string, string][];
  connectors: ConnectorStatus[];
  clients: Client[];
  proposals: Proposal[];
  events: AccessEvent[];
};

const DAY = 86_400_000;

function isoAt(now: number, offsetDays: number, hour = 9) {
  const d = new Date(now + offsetDays * DAY);
  d.setUTCHours(hour - 11 < 0 ? hour + 13 : hour - 11, 0, 0, 0); // roughly Sydney local → UTC
  return d.toISOString();
}

export function buildSeed(now = Date.now()): Seed {
  // Same defaults the hub seeds in crates/recallos-core/src/schema.sql, so sample and live graphs read alike.
  const domains: Domain[] = [
    { id: "school", display_name: "School", color: "#67a3ff", default_ai_readable: true },
    { id: "personal", display_name: "Personal", color: "#f4aa70", default_ai_readable: false },
    { id: "projects", display_name: "Projects", color: "#5bd9a6", default_ai_readable: true },
  ];

  const nodes: GraphNode[] = [];
  const edges: Edge[] = [];
  const sources: Source[] = [];
  const nodeSources: [string, string][] = [];
  let edgeSeq = 0;
  let srcSeq = 0;

  const N = (
    id: string,
    domain_id: string,
    kind: string,
    title: string,
    summary: string,
    properties: Record<string, unknown> = {},
    extra: Partial<GraphNode> = {},
  ) => {
    const ageDays = (id.length * 7) % 40;
    nodes.push({
      id,
      domain_id,
      kind,
      title,
      summary,
      properties,
      confidence: extra.confidence ?? 0.92,
      user_locked: extra.user_locked ?? false,
      archived: false,
      created_at: isoAt(now, -ageDays - 20),
      updated_at: new Date(now - (ageDays / 4) * DAY).toISOString(),
    });
  };

  const E = (from: string, relation: string, to: string, weight = 1) => {
    edges.push({
      id: `e-${++edgeSeq}`,
      from_node_id: from,
      to_node_id: to,
      relation,
      weight,
      user_locked: false,
      source_id: null,
      created_at: isoAt(now, -10),
    });
  };

  const S = (
    nodeIds: string[],
    connector: string,
    domain_hint: string,
    raw_text: string,
    opts: { device?: string | null; uri?: string | null; meta?: Record<string, unknown>; ago?: number } = {},
  ) => {
    const id = `src-${++srcSeq}`;
    sources.push({
      id,
      connector,
      external_id: `${connector}:${1000 + srcSeq}`,
      device_id: opts.device ?? "pi",
      domain_hint,
      content_hash: `sha256:${(srcSeq * 2654435761).toString(16).padStart(12, "0")}`,
      raw_uri: opts.uri ?? null,
      raw_text,
      metadata: opts.meta ?? {},
      synced_at: new Date(now - (opts.ago ?? srcSeq * 0.37) * 3_600_000).toISOString(),
    });
    for (const n of nodeIds) nodeSources.push([n, id]);
    return id;
  };

  // ── School ────────────────────────────────────────────────────────────────
  const subjects: [string, string, string, string, string][] = [
    ["phys", "Physics", "Okafor", "Ms R. Okafor", "Year 12 Physics. Current module: Advanced Mechanics."],
    ["chem", "Chemistry", "Lindqvist", "Mr D. Lindqvist", "Year 12 Chemistry. Current module: Equilibrium and acid reactions."],
    ["math", "Mathematics Extension 1", "Haddad", "Ms A. Haddad", "Proof, vectors and calculus applications."],
    ["engl", "English Advanced", "Brennan", "Mr T. Brennan", "Module C: The Craft of Writing."],
    ["swe", "Software Engineering", "Tran", "Ms P. Tran", "Secure software architecture and the major project."],
    ["hist", "Modern History", "Kowalski", "Dr M. Kowalski", "The Cold War, 1945–1991."],
  ];
  N("you", "personal", "person", "You", "The person this workspace belongs to. Edges from here are your enrolments, preferences and projects.", {}, { confidence: 1, user_locked: true });
  for (const [key, title, , teacher, summary] of subjects) {
    N(`sub-${key}`, "school", "subject", title, summary, { year: 12, room: key === "swe" ? "B204" : key === "phys" ? "S3" : undefined });
    N(`t-${key}`, "school", "teacher", teacher, `Teaches ${title}.`, { email: `${teacher.split(" ").pop()!.toLowerCase()}@school.example.edu.au` });
    E(`t-${key}`, "TEACHES", `sub-${key}`);
    E("you", "ENROLLED_IN", `sub-${key}`);
    S([`sub-${key}`, `t-${key}`], "canvas", "school", `Course: ${title}\nTeacher: ${teacher}\nTerm 4 enrolment active.`, {
      uri: `https://canvas.example.edu.au/courses/${4100 + key.length}`,
      meta: { course_code: `12${key.toUpperCase()}` },
    });
  }

  const assignments: [string, string, string, number, string, string][] = [
    ["a-phys", "phys", "Depth study: projectile motion", 9, "Investigate launch angle vs range with a phone-camera tracker. 2,000-word report plus data appendix.", "in_progress"],
    ["a-chem", "chem", "Module 6 practical report", 4, "Titration curves for a weak acid/strong base. Rubric weights discussion at 40%.", "in_progress"],
    ["a-math", "math", "Assessment task 2: proof by induction", 16, "In-class task, 50 minutes. Divisibility, inequalities and series.", "not_started"],
    ["a-engl", "engl", "Module C reflection statement", 2, "500-word reflection on stylistic choices in your discursive piece.", "drafting"],
    ["a-swe", "swe", "Major project: secure web app", 23, "Build and document a web app with auth, input validation and a threat model.", "in_progress"],
    ["a-hist", "hist", "Cold War source analysis", 11, "Analyse four sources on the Berlin Airlift for perspective and reliability.", "not_started"],
  ];
  for (const [id, sub, title, due, summary, status] of assignments) {
    N(id, "school", "assignment", title, summary, {
      due_at: isoAt(now, due, 23),
      dueDateLocal: new Date(now + due * DAY).toISOString().slice(0, 10),
      workingStatus: status,
      weighting: sub === "swe" ? "35%" : sub === "math" ? "25%" : "30%",
    });
    E(id, "BELONGS_TO", `sub-${sub}`);
    S([id], "organato", "school", `${title}\nDue: ${new Date(now + due * DAY).toDateString()}\nStatus: ${status}\n\n${summary}`, {
      uri: `organato://items/${id}`,
      meta: { version: 3 + due },
    });
  }
  // A second, older source for the chemistry prac — same task seen in Canvas too.
  S(["a-chem"], "canvas", "school", "Assignment: Mod 6 Prac Report\nPoints: 40\nSubmission type: online upload (.docx or .pdf)", {
    uri: "https://canvas.example.edu.au/courses/4104/assignments/88213",
  });

  const grades: [string, string, string, string, number, string][] = [
    ["g-phys", "phys", "Practice exam: Advanced Mechanics", "84%", 84, "Lost marks on circular motion free-body diagrams."],
    ["g-chem", "chem", "Module 5 test", "78%", 78, "Equilibrium constant questions strong; buffer calculations need work."],
    ["g-math", "math", "Assessment task 1: vectors", "91%", 91, "Top 5 in cohort."],
    ["g-engl", "engl", "Module A essay", "17/20", 85, "Feedback: tighten the thesis in the opening paragraph."],
    ["g-hist", "hist", "Source analysis practice", "14/20", 70, "Needs more on provenance and purpose."],
  ];
  for (const [id, sub, title, score, pct, fb] of grades) {
    N(id, "school", "grade", `${title} — ${score}`, fb, { score, percentage: pct, released_at: isoAt(now, -6 - pct / 20) });
    E(id, "SCORED_ON", `sub-${sub}`);
    E("you", "SCORED_ON", id, 0.5);
    S([id], "canvas", "school", `Grade released: ${title}\nScore: ${score}\nTeacher comment: ${fb}`, {
      uri: `https://canvas.example.edu.au/courses/41${pct}/grades`,
    });
  }

  const notes: [string, string, string, string][] = [
    ["n-kin", "phys", "Kinematics and projectile notes", "Range equation derivation, air resistance assumptions, uncertainty in measured angles."],
    ["n-equi", "chem", "Equilibrium and Le Chatelier", "Worked examples for Kc and Ksp, plus the colour-change prac observations."],
    ["n-ind", "math", "Induction worked examples", "Eight divisibility proofs, three inequality proofs. Flagged #5 as tricky."],
    ["n-modc", "engl", "Module C drafting log", "Three drafts of the discursive piece with teacher comments pasted in."],
    ["n-airlift", "hist", "Berlin Airlift source pack", "Scanned printouts: Truman speech extract, Soviet cartoon, two photographs."],
  ];
  for (const [id, sub, title, summary] of notes) {
    N(id, "school", "note", title, summary, { notebook: "Year 12", section: subjects.find((s) => s[0] === sub)![1] });
    E(id, "BELONGS_TO", `sub-${sub}`);
    S([id], "onenote", "school", `${title}\n\n${summary}`, { uri: `onenote:https://onenote.example/pages/${id}` });
  }
  E("n-kin", "RELATED_TO", "a-phys");
  E("n-equi", "RELATED_TO", "a-chem");
  E("n-ind", "RELATED_TO", "a-math");
  E("n-modc", "RELATED_TO", "a-engl");
  E("n-airlift", "RELATED_TO", "a-hist");

  N("m-okafor", "school", "email", "Depth study groups confirmed", "Ms Okafor confirmed groups of three and the data checkpoint next Thursday.", { from: "Ms R. Okafor", received_at: isoAt(now, -2) });
  N("m-rubric", "school", "email", "Prac report rubric attached", "Mr Lindqvist attached the marking rubric and an exemplar discussion section.", { from: "Mr D. Lindqvist", received_at: isoAt(now, -3), attachments: 2 });
  N("m-trials", "school", "email", "Trial exam timetable", "Year 12 coordinator sent the trial timetable. Physics and Chemistry fall on the same day.", { from: "Mrs S. Patel", received_at: isoAt(now, -5) });
  N("p-patel", "school", "person", "Mrs S. Patel", "Year 12 coordinator.", { role: "Year coordinator" });
  N("ev-trials", "school", "event", "Trial exams begin", "Two weeks of trial HSC exams in the hall.", { start_at: isoAt(now, 30, 9) });
  N("f-prac", "school", "file", "Prac report draft v3.docx", "Latest draft of the chemistry practical report.", { device_path: "~/Documents/School/Chemistry/Prac report draft v3.docx", size_kb: 412 });
  N("f-data", "school", "file", "Depth study data.csv", "Launch angle and range measurements, 42 trials.", { device_path: "~/Documents/School/Physics/Depth study data.csv", rows: 42 });
  E("m-okafor", "MENTIONS", "a-phys");
  E("m-okafor", "MENTIONS", "t-phys");
  E("m-rubric", "ATTACHED_TO", "a-chem");
  E("m-rubric", "MENTIONS", "t-chem");
  E("m-trials", "MENTIONS", "ev-trials");
  E("p-patel", "MENTIONS", "m-trials");
  E("f-prac", "ATTACHED_TO", "a-chem");
  E("f-data", "ATTACHED_TO", "a-phys");
  E("ev-trials", "RELATED_TO", "sub-phys");
  E("ev-trials", "RELATED_TO", "sub-chem");
  S(["m-okafor"], "outlook", "school", "From: Ms R. Okafor\nSubject: Depth study groups confirmed\n\nHi all, groups are final (see attached). Data checkpoint is next Thursday in S3. Bring your raw CSV.", { uri: "https://outlook.office.com/mail/id/AAMk-demo-1" });
  S(["m-rubric"], "outlook", "school", "From: Mr D. Lindqvist\nSubject: Prac report rubric attached\n\nRubric and exemplar attached. Discussion is worth 40%, so don't skimp on error analysis.", { uri: "https://outlook.office.com/mail/id/AAMk-demo-2" });
  S(["m-trials", "ev-trials", "p-patel"], "outlook", "school", "From: Mrs S. Patel\nSubject: Trial exam timetable\n\nTrials start in the hall. Bring clear pencil cases. Timetable attached.", { uri: "https://outlook.office.com/mail/id/AAMk-demo-3" });
  S(["f-prac"], "local_fs", "school", "Prac report draft v3\n\nAim: determine the concentration of acetic acid in vinegar by titration…", { device: "mac", uri: "device://mac/Users/you/Documents/School/Chemistry/Prac report draft v3.docx" });
  S(["f-data"], "local_fs", "school", "angle_deg,range_m,trial\n15,3.12,1\n30,5.41,2\n45,6.02,3\n…", { device: "mac", uri: "device://mac/Users/you/Documents/School/Physics/Depth study data.csv" });

  // ── Projects ──────────────────────────────────────────────────────────────
  N("pr-recall", "projects", "project", "RecallOS", "Personal context engine: Pi hub, 3D knowledge web, MCP access for AI tools.", { repo: "github.com/you/recallos", language: "Rust + TypeScript", stars: 0 });
  N("pr-breezer", "projects", "project", "Breezer", "Chromium-based browser with a native AI side panel.", { repo: "github.com/you/breezer", language: "C++ + TypeScript" });
  N("pr-organato", "projects", "project", "Organato", "School planner that syncs assignments and briefs.", { repo: "github.com/you/organato", language: "TypeScript" });
  N("pr-hub", "projects", "note", "recallos-hub API design", "Axum routes, bearer auth, domain filter enforced in SQL.", {});
  N("pr-audit", "projects", "note", "Audit log and undo semantics", "Batches group edits from one chat turn; revert refuses if rows changed since.", {});
  N("iss-focus", "projects", "note", "Issue #41: side panel loses focus after Cmd+K", "Repro on macOS 15 when the omnibox is open.", { state: "open", number: 41 });
  N("iss-iso", "projects", "note", "Issue #12: domain isolation tests", "Penetration tests so a school-only token can never read personal nodes.", { state: "open", number: 12 });
  N("rel-breezer", "projects", "event", "Breezer 0.9 release", "Ships the native side panel and tool-registry probe.", { date: isoAt(now, -12) });
  N("cl-audit", "projects", "note", "Claude session: designing the audit log", "Summary of a design chat about before/after snapshots and revert conflicts.", {});
  N("doc-sidebar", "projects", "file", "breezer/docs/ai-sidebar.md", "Native messaging host, Codex app-server and Claude CLI wiring.", { device_path: "~/code/breezer/docs/ai-sidebar.md" });
  N("p-priya", "projects", "person", "Priya Nair", "Organato co-maintainer. Reviews connector PRs.", { github: "priya-n" });
  N("ev-hack", "projects", "event", "Student hackathon", "48-hour hackathon; planning to demo RecallOS.", { start_at: isoAt(now, 19, 18) });
  E("you", "RELATED_TO", "pr-recall", 1.5);
  E("you", "RELATED_TO", "pr-breezer", 1.5);
  E("you", "RELATED_TO", "pr-organato", 1.5);
  E("pr-hub", "BELONGS_TO", "pr-recall");
  E("pr-audit", "BELONGS_TO", "pr-recall");
  E("iss-iso", "BELONGS_TO", "pr-recall");
  E("iss-focus", "BELONGS_TO", "pr-breezer");
  E("rel-breezer", "BELONGS_TO", "pr-breezer");
  E("doc-sidebar", "BELONGS_TO", "pr-breezer");
  E("cl-audit", "MENTIONS", "pr-audit");
  E("p-priya", "RELATED_TO", "pr-organato");
  E("ev-hack", "MENTIONS", "pr-recall");
  E("pr-organato", "RELATED_TO", "pr-recall");
  E("pr-breezer", "RELATED_TO", "pr-recall");
  E("a-swe", "RELATED_TO", "pr-recall", 0.6); // the school project borrows from RecallOS
  S(["pr-recall", "pr-hub", "iss-iso"], "github", "projects", "README.md\n\n# RecallOS\nA personal-first context engine. Pi hub + desktop + MCP.", { uri: "https://github.com/you/recallos" });
  S(["pr-breezer", "iss-focus", "rel-breezer"], "github", "projects", "Release 0.9\n- Native AI side panel (Cmd+K)\n- Tool-registry isolation probe", { uri: "https://github.com/you/breezer/releases/tag/v0.9.0" });
  S(["pr-organato", "p-priya"], "github", "projects", "Organato: planner for school work. Maintainers: you, priya-n.", { uri: "https://github.com/you/organato" });
  S(["cl-audit", "pr-audit"], "claude", "projects", "Conversation summary: store before/after JSON per change; revert creates a new batch and refuses on drift.", { device: "mac" });
  S(["doc-sidebar"], "local_fs", "projects", "# AI sidebar\nThe side panel talks to a native host over stdio…", { device: "mac", uri: "device://mac/Users/you/code/breezer/docs/ai-sidebar.md" });
  S(["ev-hack"], "gmail", "projects", "Subject: You're registered for the student hackathon\nDoors open 6 pm Friday.", { uri: "https://mail.google.com/mail/u/0/#inbox/demo-hack" });

  // ── Personal ──────────────────────────────────────────────────────────────
  N("pref-dark", "personal", "preference", "Prefers dark interfaces and compact layouts", "Applies to every app and generated UI.", {}, { user_locked: true });
  N("pref-study", "personal", "preference", "Studies best between 7 and 9 pm", "Schedule deep work and reminders around this window.", {});
  N("pref-digest", "personal", "preference", "Weekly digest on Sunday evening", "Summarise the coming week across school and projects.", {});
  N("g-drg", "personal", "game_item", "Deep Rock Galactic: Driller build", "Current loadout and perk notes for the weekly deep dive.", { platform: "Windows PC" });
  N("g-factorio", "personal", "game_item", "Factorio megabase blueprint book", "Blueprint strings for the 2,700 SPM base.", { platform: "Windows PC", device_path: "C:\\Users\\you\\AppData\\Roaming\\Factorio\\blueprint-storage.dat" });
  N("g-mc", "personal", "game_item", "Minecraft server backups", "Nightly world backups from the friends' server.", { platform: "Windows PC" });
  N("p-leo", "personal", "person", "Leo", "Friend from the gaming group. Hosts the Minecraft server.", {});
  N("p-mia", "personal", "person", "Mia", "Sister. Shares the family calendar.", {});
  N("ev-dentist", "personal", "event", "Dentist appointment", "Check-up and clean.", { start_at: isoAt(now, 6, 15) });
  N("ev-dinner", "personal", "event", "Family birthday dinner", "Booked for six at the usual place.", { start_at: isoAt(now, 13, 19) });
  N("ev-driving", "personal", "event", "Driving lesson", "One hour, highway practice.", { start_at: isoAt(now, 3, 10) });
  N("m-steam", "personal", "email", "Wishlist sale: 3 games discounted", "Steam wishlist notification.", { from: "Steam", received_at: isoAt(now, -1) });
  E("you", "PREFERS", "pref-dark");
  E("you", "PREFERS", "pref-study");
  E("you", "PREFERS", "pref-digest");
  E("you", "RELATED_TO", "p-leo");
  E("you", "RELATED_TO", "p-mia");
  E("p-leo", "RELATED_TO", "g-mc");
  E("you", "RELATED_TO", "g-drg");
  E("you", "RELATED_TO", "g-factorio");
  E("p-leo", "RELATED_TO", "g-drg");
  E("p-mia", "MENTIONS", "ev-dinner");
  E("you", "RELATED_TO", "ev-dentist");
  E("you", "RELATED_TO", "ev-driving");
  E("m-steam", "MENTIONS", "g-drg", 0.4);
  E("pref-study", "RELATED_TO", "a-engl", 0.4);
  S(["ev-dentist", "ev-dinner", "p-mia"], "gcal", "personal", "Family calendar\n- Dentist appointment\n- Family birthday dinner (6 people)", { uri: "https://calendar.google.com/calendar/r/eventedit/demo" });
  S(["ev-driving"], "gcal", "personal", "Driving lesson, 1 hr. Pickup from home.", {});
  S(["m-steam"], "gmail", "personal", "Three games on your wishlist are on sale.", { uri: "https://mail.google.com/mail/u/0/#inbox/demo-steam" });
  S(["g-factorio"], "local_fs", "personal", "blueprint-storage.dat (binary, 3.1 MB). Indexed names only: Main bus v4, Rail block 2x, Blue circuit 45/s…", { device: "windows-pc", uri: "device://windows-pc/C:/Users/you/AppData/Roaming/Factorio/blueprint-storage.dat" });
  S(["g-mc", "p-leo"], "local_fs", "personal", "backups/world-2026-11-30.zip\nbackups/world-2026-12-01.zip", { device: "windows-pc" });
  S(["g-drg"], "gdrive", "personal", "DRG notes\nDriller: Subata 120, Experimental Plasma Charger, Vampire perk.", { uri: "https://docs.google.com/document/d/demo-drg" });
  S(["pref-dark", "pref-study", "pref-digest"], "manual", "personal", "Entered in RecallOS chat.", { device: "mac" });

  // ── Profile digests ──────────────────────────────────────────────────────
  N("dg-school", "school", "profile_digest", "School digest", "6 subjects. Next due: Module C reflection (2 days), Module 6 prac report (4 days). Average of released grades: 82%.", {}, { confidence: 1 });
  N("dg-projects", "projects", "profile_digest", "Projects digest", "Active: RecallOS (hub + desktop), Breezer 0.9 shipped, Organato maintenance with Priya.", {}, { confidence: 1 });
  N("dg-personal", "personal", "profile_digest", "Personal digest", "Driving lesson in 3 days, dentist in 6. Prefers compact dark UIs and evening study.", {}, { confidence: 1 });
  E("dg-school", "MENTIONS", "a-engl");
  E("dg-school", "MENTIONS", "a-chem");
  E("dg-projects", "MENTIONS", "pr-recall");
  E("dg-personal", "MENTIONS", "ev-driving");

  N("n-prototype-review", "school", "note", "Prototype review notes", "Notes on the next prototype review.", {}, { confidence: 0.55 });
  S(["n-prototype-review"], "onenote", "school", "Bring the prototype and show what changed since the last review.");

  // A likely duplicate the ingestion worker hasn't merged yet — good to try "merge" in chat.
  N("a-chem-dup", "school", "assignment", "Mod 6 Prac Report", "Canvas copy of the chemistry practical report.", { points: 40 }, { confidence: 0.71 });
  E("a-chem-dup", "BELONGS_TO", "sub-chem");
  nodeSources.push(["a-chem-dup", sources.find((s) => s.raw_text.startsWith("Assignment: Mod 6"))!.id]);

  const ago = (h: number) => new Date(now - h * 3_600_000).toISOString();
  const connectors: ConnectorStatus[] = [
    { connector: "organato", domain_id: "school", status: "connected", updated_at: ago(0.2), message: "6 items synced" },
    { connector: "canvas", domain_id: "school", status: "connected", updated_at: ago(0.4), message: "6 courses, 5 grades" },
    { connector: "outlook", domain_id: "school", status: "needs_reauth", updated_at: ago(7), message: "Microsoft asked for MFA again. Cached mail is still available." },
    { connector: "onenote", domain_id: "school", status: "connected", updated_at: ago(1.1), message: "1 notebook, 5 pages" },
    { connector: "gdrive", domain_id: "personal", status: "connected", updated_at: ago(0.9), message: null },
    { connector: "gmail", domain_id: "personal", status: "connected", updated_at: ago(0.3), message: null },
    { connector: "gcal", domain_id: "personal", status: "connected", updated_at: ago(0.3), message: null },
    { connector: "github", domain_id: "projects", status: "connected", updated_at: ago(2), message: "3 repositories" },
    { connector: "claude", domain_id: "projects", status: "error", updated_at: ago(26), message: "Export folder not found: ~/Downloads/claude-export" },
    { connector: "local_fs", domain_id: "projects", status: "connected", updated_at: ago(0.05), message: "Mac and Windows PC watchers running" },
  ];

  const clients: Client[] = [
    { id: "cl-desktop", name: "mac-desktop", allowed_domains: ["school", "personal", "projects"], write_policy: "auto_with_undo", is_admin: true, last_seen_at: ago(0) },
    { id: "cl-claude", name: "claude", allowed_domains: ["school", "projects"], write_policy: "propose_only", is_admin: false, last_seen_at: ago(0.3) },
    { id: "cl-breezer", name: "breezer", allowed_domains: ["school", "projects"], write_policy: "none", is_admin: false, last_seen_at: ago(1.5) },
    { id: "cl-t3", name: "t3-code", allowed_domains: ["projects"], write_policy: "auto_with_undo", is_admin: false, last_seen_at: ago(0.1) },
    { id: "cl-study", name: "study-buddy", allowed_domains: ["school"], write_policy: "none", is_admin: false, last_seen_at: ago(50) },
    { id: "cl-windows", name: "windows-desktop", allowed_domains: ["school", "personal", "projects"], write_policy: "auto_with_undo", is_admin: false, last_seen_at: ago(14) },
  ];

  const proposals: Proposal[] = [
    {
      id: "prop-1",
      client_id: "cl-claude",
      created_at: ago(0.6),
      operations: [{ op: "update_node", id: "a-hist", properties: { workingStatus: "researching" } }],
      changes: [],
    },
  ];

  const ev = (h: number, client_id: string, tool: string, summary: string, d: string[], ids: string[], status = 200): AccessEvent => ({
    id: `ev-${h}-${client_id}`,
    client_id,
    tool_or_endpoint: tool,
    query_summary: summary,
    domains_accessed: d,
    returned_node_ids: ids,
    timestamp: ago(h),
    status,
  });
  const events: AccessEvent[] = [
    ev(0.02, "cl-t3", "mcp:recall_entity", "node pr-recall, depth 2", ["projects"], ["pr-recall", "pr-hub", "pr-audit", "iss-iso"]),
    ev(0.1, "cl-claude", "mcp:recall_search", "6 results", ["school"], ["a-chem", "n-equi", "m-rubric", "f-prac", "g-chem", "sub-chem"]),
    ev(0.3, "cl-claude", "mcp:recall_write_fact", "stored as proposal", ["school"], ["a-hist"], 202),
    ev(0.9, "cl-breezer", "mcp:recall_profile", "school digest", ["school"], ["dg-school"]),
    ev(1.4, "cl-study", "GET /v1/graph", "domains=personal", ["personal"], [], 403),
    ev(2.2, "cl-t3", "mcp:recall_timeline", "next 14 days", ["projects"], ["ev-hack"]),
  ];

  return { domains, nodes, edges, sources, nodeSources, connectors, clients, proposals, events };
}

/** Adds a deterministic synthetic graph for performance checks (?nodes=5000). Clearly titled as synthetic. */
export function addSynthetic(seed: Seed, count: number) {
  let s = 1234567;
  const rand = () => ((s = (s * 1103515245 + 12345) & 0x7fffffff) / 0x7fffffff);
  const kinds = ["note", "email", "file", "event", "assignment", "person"];
  const doms = seed.domains.map((d) => d.id);
  const ids: string[] = [];
  const created = new Date().toISOString();
  for (let i = 0; i < count; i++) {
    const domain = doms[i % doms.length];
    const id = `syn-${i}`;
    ids.push(id);
    seed.nodes.push({
      id,
      domain_id: domain,
      kind: kinds[Math.floor(rand() * kinds.length)],
      title: `Synthetic ${domain} item ${i + 1}`,
      summary: "Generated for the performance check. Not real data.",
      properties: { synthetic: true },
      confidence: 0.5,
      user_locked: false,
      archived: false,
      created_at: created,
      updated_at: created,
    });
    const hubs = seed.nodes.filter((n) => n.domain_id === domain && !n.id.startsWith("syn-")).slice(0, 12);
    const target = i > 3 && rand() < 0.75 ? ids[Math.max(0, i - 1 - Math.floor(rand() * Math.min(i, 60)) * 3)] : hubs[Math.floor(rand() * hubs.length)].id;
    seed.edges.push({ id: `syn-e-${i}`, from_node_id: id, to_node_id: target, relation: "RELATED_TO", weight: 0.5, user_locked: false, source_id: null, created_at: created });
    if (rand() < 0.4) {
      const t2 = hubs[Math.floor(rand() * hubs.length)].id;
      seed.edges.push({ id: `syn-f-${i}`, from_node_id: id, to_node_id: t2, relation: "MENTIONS", weight: 0.3, user_locked: false, source_id: null, created_at: created });
    }
  }
}
