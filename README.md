<p align="center"><img src="assets/brand/sloth-mascot-transparent.png" width="220" alt="SlothSearch's mascot: a smug sloth with aviator goggles holding a magnifying glass"></p>

# SlothSearch

SlothSearch is a free Windows launcher written in Rust. Press **Alt+Space** to open apps,
switch windows, find files with [Everything](https://www.voidtools.com/) or search inside
a project. Try `pdf last week` to find a recent document or `/authentication` to jump to a line of code.

[Website](https://slothsearch.drhalto.com/) · [Install](#install) · [Keyboard shortcuts](#using-it) · [Search examples](#search-shortcuts) · [Workspaces, file shelf, snips and clipboard](#desktop-workflows) · [Settings](#settings)

![SlothSearch with a web address typed and a live preview of the page in the side pane](assets/screenshot.png)

## Install

Use Windows 11 or Windows 10 with WebView2. Install [Everything 1.4](https://www.voidtools.com/)
and leave it running. You’ll also need Git and the [Rust MSVC toolchain](https://rustup.rs/).
For text search inside files, put [ripgrep](https://github.com/BurntSushi/ripgrep#installation)
on your PATH.

Run these commands in PowerShell to build, install and start SlothSearch.

```powershell
git clone https://github.com/drhalto/slothsearch
cd slothsearch
.\scripts\install.ps1
```

The installer adds a Start menu shortcut and starts SlothSearch at login. To update, run
`git pull --ff-only` in the cloned folder and rerun the script. To uninstall, run
`.\scripts\install.ps1 -Uninstall`. Your settings stay in `%APPDATA%\SlothSearch`.

## Using it

| Keys | Does |
| --- | --- |
| Alt+Space | Open / close |
| Alt+` | Open straight into the window switcher (Alt+Tab you can type into) |
| Up/Down, Tab | Move |
| Enter | Open, switch to, run, or copy (calculator) |
| Ctrl+Enter | Show in Explorer |
| Ctrl+K | All actions for the selected row |
| Ctrl+E / Ctrl+T / Ctrl+L | Open in VS Code / Terminal / start Claude Code there |
| Ctrl+O | Open the project note (repos and folders that have one) |
| Ctrl+F | Search inside the selected project or folder |
| Ctrl+Shift+R | Resume the selected workspace |
| Ctrl+Space | Add or remove a file or folder on the shelf |
| Ctrl+B | Show the shelf, starting with the current file if empty |
| Alt+Shift+V | Search the clipboard and paste into the previous window |
| Ctrl+Shift+S | Capture a screenshot or start a recording |
| Ctrl+Shift+C / Ctrl+Shift+F | Copy path / copy the file itself |
| Ctrl+Shift+Enter | Run as administrator |
| Alt+Enter | Properties |
| Ctrl+D | Add to / remove from Favorites |
| Ctrl+Tab / Ctrl+Shift+Tab | Next / previous type filter |
| Ctrl+Shift+Up/Down, F2 | Move / rename a favorite (on the empty-box screen) |
| Ctrl+1…9 | Open the nth result |
| Backspace (empty box) | Drop the type filter, then the Explorer folder |
| Esc | Clear, then close |

- **Favorites:** the empty search box shows your pinned results (apps, web pages, Settings
  pages, folders, repos: anything you press Ctrl+D on), then your last five picks.
- **Type filters:** `type:pdf`, `type:image`, `type:video`, `type:doc`, `type:sheet`,
  `type:slides`, `type:code`, `type:md`, `type:html`, `type:archive`, `type:3d`, `type:font`,
  `type:exe`, `type:file`, `type:folder`, `type:app`, `type:window`, `type:project`,
  `type:command`, or any extension (`type:stl`, `type:blend`). Typing a space turns it into a
  chip; the button at the right of the search bar picks one; Ctrl+Tab cycles. With no other
  text, a file filter lists the newest of that type (`type:pdf` = recent PDFs). Works inside an
  Explorer folder too.
- **From Explorer:** open it while an Explorer window is in front and it searches that folder
  (the active tab). Enter on a folder navigates that same tab. If the tab has closed, the
  folder opens separately. Backspace on an empty box searches everywhere instead.
- **Windows:** Alt+` (or `type:window`) lists open windows in Alt+Tab order.
- **Colors:** Ctrl+Shift+P picks one off the screen, or type `#3b82f6` / `rgb(59, 130, 246)`.
  Under it come colors that go with it (complementary, analogous, triadic) and lighter and
  darker versions, worked out in OKLCH so they keep the lightness you see. Enter copies HEX,
  Ctrl+R RGB, Ctrl+H HSL; Ctrl+Enter on a palette color builds a palette from that one.
- **Preview pane:** text files show their first lines, images and videos show Explorer's
  thumbnail, and WebView2 renders HTML, Markdown, SVG and PDF. Local previews disable scripts
  and block remote resources. Selected web addresses, including `localhost:3000`, load after
  a short pause.
- While file search is pending, Enter on an automatically selected web search or ambiguous
  link like `deploy.sh` waits for the result. An exact local match can open automatically.
  Otherwise, confirm your choice after the search finishes. If it times out, select the web
  row explicitly or use Ctrl+K.
- The calculator treats commas in `max(1,200)` as argument separators. For grouped numbers,
  add a space after the argument separator as in `max(1,000, 2,500)` or use `max(1_000,2_500)`.
- **Picking a project back up:** a repo shows its branch, uncommitted changes, commits to push
  or pull and the last commit, then its README. Point `notes` in settings at a notes folder (an
  Obsidian vault works) and any repo or folder whose note names it in front matter
  (`path: C:\Code\my-app`) also shows that note's newest Log entry and Next steps, with Current
  state folded below. Ctrl+O opens the note.
- **Learns:** whatever you pick for a search ranks first for that search next time.
- **Everything syntax works:** `ext:pdf invoice`, `*.rs`, `dm:today`, paths.
- Built-in commands: lock, sleep, restart (asks twice), Settings pages, admin tools, folders,
  toggle dark mode, empty the Recycle Bin, restart Everything.

## Search shortcuts

- **Find text in files.** Type `/authentication` to search local Git projects, or press Ctrl+F
  on a project or folder and type the text. The preview includes surrounding lines. Enter
  opens VS Code on the match. Install [ripgrep](https://github.com/BurntSushi/ripgrep) so
  `rg.exe` is on the launcher's PATH. Searches use literal text, respect ignore files, skip
  files over 2 MB, and show up to 60 matches. Narrow the scope if a search reaches 12 seconds.
- **Search favorites.** Pin a result with Ctrl+D and rename it with F2 on the home screen.
  Typing the new name finds the pin, including pinned web pages. Aliases also match favorite
  names, installed app names, command IDs, projects, absolute folder paths and web addresses.
- **Use a provider.** Try `gh slothsearch`, `yt rust tutorial`, or `npm react`. The destination
  opens in your browser when you select the result. Custom providers take an HTTP or HTTPS
  URL with a `{}` placeholder. A custom key overrides the built-in provider.
- **Describe a file search.** Try `pdf last week`, `images this month`, `videos over 1gb`,
  `screenshots yesterday`, `files under 20 mb today`, or `recent downloads`. Dates refer to
  modification time. These are local rules that translate complete phrases into Everything queries.

## Desktop workflows

**Resume a workspace.** Ctrl+Shift+R on a project or folder opens VS Code, a terminal and the
project note when available. SlothSearch looks for matching editor and terminal window titles
first. Configure individual workspaces by folder name or full path to include a Git remote
and development URLs. This opens pages without starting a development server.

**Fill a file dialog.** Press Alt+Space from a standard Windows Open or Save dialog.
When the footer says **Fill dialog**, Enter puts the selected path into the original filename
field and returns focus. A folder gets a trailing backslash. Review and confirm inside the
dialog. Custom pickers without a recognized filename control keep normal launcher behavior.

**Collect files.** Mark files or folders across searches with Ctrl+Space. Ctrl+B shows the
collection until you clear it or quit. Drag a file from the shelf to drag the whole selection.
Use the shelf actions to copy paths, copy or move to a folder, or create a ZIP. For batch rename,
type a prefix in the shelf, select **Rename files** and confirm twice. `invoice` produces
`invoice-001.pdf`, `invoice-002.jpg`, and so on, preserving the extensions. Rename refuses
existing names. A transfer or rename that encounters an error can finish only part of the batch.
ZIP requires distinct top-level names and rejects links and reparse points.

**Edit a snip.** Ctrl+Shift+S opens capture. A picture now opens in the editor before anything
is copied. Choose **Markup** for arrows, rectangles, highlighting or permanent black redaction.
Edits go directly into the image and cannot be undone. Use **Copy text** for Windows OCR,
**Pin** to keep the picture on top, Ctrl+C to copy or Ctrl+S to save. For drag-out, select
**Markup → Drag PNG** and drag the image to another app. Keep the preview open until the
recipient finishes reading the temporary PNG. Closing the window removes the temporary file.
Earlier exports are separate copies and will retain any content visible at export time.

**Use the clipboard.** The home screen offers relevant actions for the current clipboard,
including JSON formatting, minification and validation, removing common tracking parameters
from links, copying a QR code, opening paths, inspecting colors, converting Unix timestamps
and saving or reading text from images. OCR needs a supported Windows language pack.
Alt+Shift+V opens clipboard search. Enter restores text as plain text, files as files and
images as images. Paste requires the original application to regain focus. Ctrl+Shift+C copies
without pasting. If the target refuses simulated input, paste manually.

Clipboard history is off by default. Enabling it keeps up to 60 items and 48 MiB of payloads
in memory, with a 24 MiB limit per image. Ctrl+D pins an item for this session, Ctrl+Delete
forgets a row, and **Clear clipboard history** clears the list including pins. These actions
leave the system clipboard alone. The app checks clipboard exclusion markers and the owning
program against the configured list. Some applications omit ownership or sensitivity metadata.
Disable both history and clipboard actions if you don't want automatic clipboard reads.

## Settings

`%APPDATA%\SlothSearch\config.toml` (search "SlothSearch settings" or press Ctrl+, in the
launcher). Hotkeys, Explorer scoping, the web search engine, theme, domain endings for names on
your own network (`link_domains`, so `nas.home` opens as a link), the folders kept out of
file results (node_modules, build caches, AppData...), and the project notes folder (`notes`).
Changes apply the next time it opens.

These optional keys go at the top level of the settings file. Edit existing keys in place.
Replace the example paths with your own. Leave `content_roots` empty to use discovered Git projects.

```toml
aliases = { ss = "SlothSearch", dl = "downloads", dash = "https://example.org" }
providers = { docs = "https://docs.rs/releases/search?query={}" }
content_roots = ['C:\Code']
workspaces = { SlothSearch = { editor = true, terminal = true, note = true, remote = true, urls = ["http://localhost:3000"] } }

clipboard_hotkey = "Alt+Shift+V"
clipboard_actions = true
clipboard_history = false
clipboard_minutes = 60
clipboard_exclude = ["1Password", "KeePass", "KeePassXC", "Bitwarden", "ProtonPass"]
diagnostics_days = 0
```

**Search diagnostics** are off by default. A positive `diagnostics_days` records eligible
query text, selected rank, file-search time and empty results in local `diagnostics.json`.
Use `slothsearch misses` to see frequent searches, skips of the first result, slow searches
and empty results. The file keeps at most 1,000 samples for up to 365 days. Clipboard,
file-content, scoped and window-switcher queries are excluded. Ordinary search text may
still contain private information. **Clear SlothSearch history** clears diagnostics too.

## How it works

- `everything.rs` speaks Everything's IPC directly (WM_COPYDATA, the protocol the SDK DLL uses),
  so there's no DLL to ship. All queries go through one worker thread: Everything slows to a
  crawl when two clients query at once. Exclusions are filtered in Rust after the query,
  because path filters inside an Everything query cost ~150 ms each.
- `search.rs` ranks: exact > prefix > word start > initials > substring > tight fuzzy match,
  weighted by kind (apps first), recency, location, and history.
- `apps.rs` reads `shell:AppsFolder` (the Start menu's list, Store apps included); `wins.rs`
  filters windows the way Alt+Tab does; `explorer.rs` finds the active Explorer tab's folder
  through `IShellWindows`.
- The UI is egui (eframe/glow) in a transparent always-on-top window; `shell.rs` owns the
  hotkeys and tray icon on its own thread.
- A CLI for testing ranking: `slothsearch query devduck`,
  `slothsearch typing devduck` (replays keystrokes through the worker), `slothsearch wins`.

## Windows checks

Run `cargo test --locked` for the regular suite. Tests use a separate profile under
`target`. To check Everything on a machine where it is installed and running, use
`cargo test --locked everything_is_found -- --ignored` and
`cargo test --locked a_running_everything -- --ignored`. Running all ignored tests also
moves a test file to the Recycle Bin. The other opt-in checks run individually with
`cargo test --locked rg_reads_fixture -- --ignored`,
`cargo test --locked ocr_reads_generated_image -- --ignored` and
`cargo test --locked dialog_only_fills_the_original_edit -- --ignored`.

## Brand

The sloth was generated with gpt-image-2 (via Codex) on flat magenta. `python scripts/make-brand.py`
keys it out and builds the app icon, the two images the UI embeds, and the website's icons and
social card. The website's vector sloth (`docs/img/sloth.svg`) was traced in VectorCraft from the
art flattened to 14 colours at 2x (Image Trace: colour, abutting, paths 70, corners 50, noise 8),
then `scripts/clean-trace.py` swaps the background and outline shapes for one silhouette,
VectorCraft's Simplify trims anchors, and `scripts/compact-svg.py --clip` shrinks the path data.
The editable source is `assets/brand/sloth.vectorcraft`.
