<p align="center"><img src="assets/brand/sloth-mascot-transparent.png" width="220" alt="SlothSearch's mascot: a smug sloth with aviator goggles holding a magnifying glass"></p>

# SlothSearch

Spotlight for Windows, in Rust. Press **Alt+Space** and type: apps, files, open windows, git
repos, Settings pages, math and unit conversions, and web addresses all come back in one ranked
list, as you type. Files come from [Everything](https://www.voidtools.com/), so the whole disk is
searched in about 50 ms. The mascot is a sloth. It is not a sloth.

Website: **https://slothsearch.drhalto.com**

![SlothSearch with a web address typed and a live preview of the page in the side pane](assets/screenshot.png)

## Install

Needs Windows 11 (or 10 with WebView2) and Everything 1.4 running.

```powershell
.\scripts\install.ps1            # build, install to %LOCALAPPDATA%\Programs\SlothSearch, start at login
.\scripts\install.ps1 -Uninstall # remove (settings in %APPDATA%\SlothSearch stay)
```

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

## Settings

`%APPDATA%\SlothSearch\config.toml` (search "SlothSearch settings" or press Ctrl+, in the
launcher). Hotkeys, Explorer scoping, the web search engine, theme, domain endings for names on
your own network (`link_domains`, so `nas.home` opens as a link), the folders kept out of
file results (node_modules, build caches, AppData...), and the project notes folder (`notes`).
Changes apply the next time it opens.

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
moves a test file to the Recycle Bin.

## Brand

The sloth was generated with gpt-image-2 (via Codex) on flat magenta. `python scripts/make-brand.py`
keys it out and builds the app icon, the two images the UI embeds, and the website's icons and
social card. The website's vector sloth (`docs/img/sloth.svg`) was traced in VectorCraft from the
art flattened to 14 colours at 2x (Image Trace: colour, abutting, paths 70, corners 50, noise 8),
then `scripts/clean-trace.py` swaps the background and outline shapes for one silhouette,
VectorCraft's Simplify trims anchors, and `scripts/compact-svg.py --clip` shrinks the path data.
The editable source is `assets/brand/sloth.vectorcraft`.
