<p align="center">
  <img src="docs/banner.png" alt="Claudia showing a list of Claude Code sessions above three agents working side by side, two of them exchanging a message">
</p>

<p align="center">
  <a href="https://github.com/Metwas/Claudia/releases/latest"><img src="https://img.shields.io/github/v/release/Metwas/Claudia?color=d97757&label=release" alt="Latest release"></a>
  <a href="https://github.com/Metwas/Claudia/actions/workflows/release.yml"><img src="https://github.com/Metwas/Claudia/actions/workflows/release.yml/badge.svg" alt="Release build status"></a>
  <img src="https://img.shields.io/badge/platform-Linux-555" alt="Platform: Linux">
  <img src="https://img.shields.io/badge/Rust-GTK%204-555" alt="Built with Rust and GTK 4">
</p>

Claudia is a native Linux app for [Claude Code](https://code.claude.com). It finds every session on your computer, resumes any of them in a built-in terminal, and lets you run several agents on one project side by side.

**[Install](#install)** · **[Agents](#working-with-several-agents)** · **[Themes](#themes)** · **[Shortcuts](#keyboard-shortcuts)** · **[Updates](#updates)** · **[Development](#development)**

## Features

- **All your sessions in one place.** Grouped by project folder, with the one you used last on top. Search titles, folders and branches, and resume with one click.
- **Quick clean-up.** Select several sessions and remove them together.
- **Split terminals.** Put agents next to each other, sharing the same files or each in its own git worktree.
- **Drag to arrange.** Drag a terminal or tab where you want it, with a preview of where it will land.
- **Splits that come back.** Open one session and the ones it was split with reopen beside it.
- **Live status.** See which agents are working, which are waiting for you, and which have exited.
- **Visible conversations.** When one agent messages another, both terminals light up in the other's colour.
- **Image previews.** Pictures an agent makes or links to appear under its terminal.
- **Four themes**, including true black for OLED screens.
- **Updates itself** from GitHub releases, when you say so.

## Install

You need the [Claude Code](https://code.claude.com) `claude` command, and a distribution with GTK 4.14, libadwaita 1.5 and VTE 0.76 or newer, such as Ubuntu 24.04. Prebuilt downloads are for x86_64.

### AppImage

The AppImage uses your system's GTK libraries, so install those first:

| Distribution | Command |
|---|---|
| Ubuntu, Debian, Zorin | `sudo apt install libgtk-4-1 libadwaita-1-0 libvte-2.91-gtk4-0` |
| Fedora, Nobara | `sudo dnf install gtk4 libadwaita vte291-gtk4` |
| Arch | `sudo pacman -S gtk4 libadwaita vte4` |

Then download and run it:

```sh
curl -LO https://github.com/Metwas/Claudia/releases/latest/download/Claudia-x86_64.AppImage
chmod +x Claudia-x86_64.AppImage
./Claudia-x86_64.AppImage
```

### From source

```sh
git clone https://github.com/Metwas/Claudia.git
cd Claudia
./install.sh
```

The script installs the build packages (it asks for your password) and Rust if you don't have it. It then builds Claudia, installs it to `~/.local/bin/claudia`, adds it to your app menu and opens it. Pass `--no-launch` to skip that last step.

## Using Claudia

Click a session to resume it in the terminal drawer. Its **⋮** menu has more:

| Option | What it does |
|---|---|
| Resume Beside Project's Agents | Opens it in a split next to agents already running on that project |
| Resume in External Terminal | Uses your own terminal app instead |
| New Session in This Folder | Starts a fresh session there |
| Open Folder | Shows the project in your file manager |
| Copy Resume Command | Copies a command you can paste in any terminal |
| Select | Starts selecting sessions, with this one ticked |
| Remove Session… | Moves the session to the Trash |

### Removing several sessions

Click the tick button in the header, or `Ctrl`+click a session, to start selecting. Then click the sessions you want and choose **Remove…**. `Shift`+click ticks everything in between, and **Select All** ticks everything the current search or folder shows. Claudia asks before moving them to the Trash.

To start in a folder that has no sessions yet, use the folder button next to the sidebar button.

## Working with several agents

Click the split button in a terminal's header to add another agent, to the right or below:

- **Same files:** the agents share one folder. Good when one is reading or reviewing. A **Shared files** badge reminds you that their edits can collide.
- **Own worktree:** Claude gives the new agent a separate git worktree and branch, so agents can't overwrite each other's work. You merge the branches afterwards. This needs a git repository.

### Arranging terminals

Drag a terminal by its header, or drag a whole tab down from the tab bar. The spot where it will land is highlighted in the accent colour:

| Drop it | Result |
|---|---|
| Near a side of a terminal | Splits that terminal in half. Splitting a half again gives you quarters |
| Along an outer edge | Takes that whole side of the tab |
| On the middle of another terminal in the same tab | The two swap places |
| In the centre of the tab, or on an empty part of the tab bar | Full size, in its own tab |

To move a terminal into another tab, hold it over that tab for a moment until it opens. Drag the divider between terminals to resize them.

### Reopening a split

Claudia remembers how sessions were split when you close the tab or quit. Open any one of them and the whole split comes back. If you close a single agent, it stays closed, but returns to its old place when you open it again.

### Status

Each agent's status appears in its header and in the session list.

| Status | Meaning |
|---|---|
| **Starting** | Claude is loading |
| **Working** | It's busy with your request |
| **Your turn** | It finished, or needs an answer from you |
| **Exited** | Claude has quit, and the terminal is now a normal shell |

The sidebar shows how many agents are open per project, and a tab is highlighted when an agent finishes while you're looking elsewhere.

### Messages between agents

Claude Code sessions can send each other messages. Try asking one: *"Tell the agent writing the tests that the API is ready."*

Every agent has its own colour dot. When a message is sent, both terminals are tinted with the other agent's colour and briefly show what was said. The **⇄** button in the drawer lists messages from the agents you have open, with a ✓ once received.

### Images

When an agent links to an image file on your computer, or writes one, a preview appears under its terminal. Click it to see it large, or to open it in your image viewer. The **✕** hides the previews until the next image. Web links aren't loaded, and images from before you opened the session aren't shown.

## Themes

<p align="center">
  <img src="docs/themes.png" alt="The same Claudia window in four slices: Light, Dark, OLED Black and Follow System">
</p>

Pick one from the main menu (`F10`). Terminals change with it.

| Theme | Look |
|---|---|
| **Follow System** | Your desktop's light or dark setting. If your GTK theme has its own colours, Claudia uses those (the picture shows one example). |
| **Light** | Light, with Claudia's orange accent |
| **Dark** | Dark, with Claudia's orange accent |
| **OLED Black** | Pure black, so OLED pixels switch off |

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl+Shift+E` | Add an agent to the right |
| `Ctrl+Shift+O` | Add an agent below |
| `F6` | Go to the next agent in the tab |
| `Ctrl+Shift+W` | Close the current agent |
| `Ctrl+Shift+C` / `Ctrl+Shift+V` | Copy / paste in a terminal |
| `` Ctrl+` `` | Show or hide the terminal drawer |
| `Ctrl+F` | Search sessions |
| `F5` or `Ctrl+R` | Rescan sessions |
| `Ctrl`+click / `Shift`+click | Select a session / a range of sessions |
| `Ctrl+A`, `Delete`, `Esc` | While selecting: select all, remove, stop |
| `F9` | Show or hide the sidebar |
| `F10` | Main menu |
| `Ctrl+Q` | Quit |

## Updates

Claudia looks for a new release when it starts and every six hours. You can also choose **Check for Updates** in the main menu. Nothing is downloaded until you click **Update**. The download is checked against the checksum GitHub publishes, then replaces your current copy. Restarting stops open agents, so Claudia asks first; you can resume their sessions afterwards.

This works for the AppImage and for copies installed with `install.sh`. Other copies get a link to the release page.

## Privacy

Claudia reads the session files Claude Code already keeps in `~/.claude`. It doesn't upload them. The only connection Claudia itself makes is to GitHub, for updates.

## Settings

Claudia stores its settings and your splits in `~/.config/claudia`. These environment variables are optional:

| Variable | Purpose |
|---|---|
| `CLAUDE_CONFIG_DIR` | Where Claude Code keeps its data, if not `~/.claude` |
| `CLAUDIA_TERMINAL` | Terminal to use for **Resume in External Terminal**, such as `kitty` |
| `GSK_RENDERER` | How GTK draws. Claudia prefers OpenGL; set `vulkan` or `cairo` to override it |

`claudia --list` prints your sessions in the terminal without opening a window.

## Troubleshooting

- **Text flickers or looks broken:** start Claudia with `GSK_RENDERER=cairo claudia`. If that helps, please [open an issue](https://github.com/Metwas/Claudia/issues) with your graphics card and distribution.
- **`claude: command not found` in the terminal:** Claudia starts Claude through a Bash login shell, so `claude` must be on the `PATH` set in `~/.profile` or `~/.bash_profile`.
- **The AppImage won't start:** run it from a terminal to see which library is missing, then check the [table above](#appimage).

## Development

```sh
cargo run        # build and start
cargo test       # run the tests
./appimage.sh    # package release/Claudia-<arch>.AppImage
```

| File | Contents |
|---|---|
| `src/main.rs` | Window, session list, terminal drawer and actions |
| `src/agents.rs` | Agent panes: splitting, status and colours |
| `src/drag.rs` | Dragging terminals and tabs, and the drop highlight |
| `src/placement.rs` | Works out where a dragged terminal lands |
| `src/layout.rs` | Remembers splits between runs |
| `src/select.rs` | Selecting and removing several sessions |
| `src/images.rs` | Previews of images agents link to |
| `src/comms.rs` | Finds messages and image links in agents' transcripts |
| `src/sessions.rs` | Finds and reads Claude Code sessions |
| `src/theme.rs` | Themes and GTK theme colours |
| `src/update.rs` | Checks for and installs updates |

### Publishing a release

1. Set the new `version` in `Cargo.toml`, run `cargo build` to update `Cargo.lock`, and commit both.
2. Tag that commit and push it:

   ```sh
   git tag v1.2.3
   git push origin main v1.2.3
   ```

GitHub Actions tests, builds and publishes the release, and running copies of Claudia then offer it. The tag must match the version in `Cargo.toml`.

---

Claudia is an independent project and isn't affiliated with or endorsed by Anthropic. The screenshots show the real app with made-up demo sessions.
