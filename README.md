**English** · [Русский](README.ru.md)

<p align="center"><img src="src-tauri/icons/icon.png" width="88" height="88" alt="Takt app icon"></p>
<h1 align="center">Takt</h1>
<p align="center">A local-first task manager for macOS, with a keyboard shortcut for capture and a CLI for automation.</p>

Double-tap **Command (⌘)** anywhere on your Mac to capture a task. Give it a deadline, ask Takt to remind you every two hours until it’s done, or leave it in your inbox. The desktop app and CLI share one SQLite profile. Both work offline with AI turned off.

<p align="center"><img src="docs/images/today-en.png" width="680" alt="Takt’s Today view with five open tasks for a field journal, a print deadline, and one completed task"></p>

## Working in Takt

| | What you can do |
| --- | --- |
| **Plan** | Schedule time to work on a task separately from its deadline. See what needs attention in Today, Upcoming and Overdue. Drag the tabs into the order you use them. |
| **Capture** | Use Quick Add from another app. With AI enabled, paste a paragraph into AI Quick Capture, review the proposed tasks and dates, then save the ones you want. |
| **Remember** | Set several reminders on the same day or repeat one until completion. Complete or snooze a task from its macOS notification. |
| **Keep context** | Break work into subtasks, write notes and attach files. Move or delete a selection of tasks together and undo it in one step. |
| **Sync with Apple** | Connect Apple Reminders and Calendar independently. Takt can sync tasks with a dedicated reminders list and dated tasks with events in a dedicated calendar. Select your iCloud account to use them across devices. |

Quick Add accepts `Prepare report /start Monday 09:00 /due Friday 17:00 /every 2h`. The first alert fires at the planned start. Further alerts continue until completion. Click the Takt icon on the left to open the board and keep your draft.

In **Settings → Shortcuts**, use **Open Input Monitoring** to grant Takt access for Double Command across apps. Quick Add preserves title text after a date and asks you to choose between alternatives.

Esc closes Quick Add and returns focus to the app you were using. A local ad-hoc build can change its signature after an update. If Input Monitoring shows Takt enabled while `takt doctor` reports `shortcuts.inputMonitoring: false`, remove Takt from that list, add the installed copy of Takt.app, and reopen it.

Use **Today → Already started** to see tasks whose start has passed. In **Inbox**, find tasks without a next reminder or check which upcoming signals macOS has registered for delivery after Quit. You can add a reminder to a selection, restrict an interval to work hours, or pause all reminders on one task.

**Settings → Tasks → Board review** can run a weekly review with an external AI provider. Choose the provider in AI settings before enabling it. Takt queues proposals for approval and catches up on the current week after launch or wake.

## Download for macOS

Download **Takt-macOS-universal.zip** from [GitHub Releases](https://github.com/NightNo1r/Takt/releases/latest). Extract **Takt.app** and move it to `~/Applications`. The app supports Apple Silicon and Intel on macOS 14 or later and includes the CLI and Codex skill.

GitHub Actions publishes one stable release for each new app version on `main`. Each release includes a SHA-256 checksum. These builds are ad-hoc signed and have no Apple notarization.

## Build on your Mac

Use **macOS 14 or later** with Xcode Command Line Tools (including Swift), **Rust 1.92+** and **Node.js 24+** with npm. Apple Silicon also supports the optional Bonsai runtime.

```sh
git clone https://github.com/NightNo1r/Takt.git
cd Takt
npm ci
npm run package
open src-tauri/target/release/bundle/macos/
```

Move the locally signed **Takt.app** from the Finder window to `~/Applications`, then open it. Choose **EN** or **RU** on the welcome screen. English is the default. You can switch later in **Settings → General → Language**. For development, run `npm start` from the checkout.

## Use the CLI or give it to an agent

The app bundle includes the CLI and a Codex skill. Run the installer once with Python 3.9+ and make sure `~/.local/bin` is on your `PATH`.

```sh
"$HOME/Applications/Takt.app/Contents/Resources/cli/install-cli.py"

takt task add "Send the print proof" --due tomorrow --at 09:15
takt task add "Check the test prints" --in 30m --remind-every 2h
takt task list --view upcoming --sort due
```

Commands return JSON. When the app is closed, the CLI starts Takt in the background without loading a model. An external assistant with terminal access can use the same commands. In Codex, try “Use $takt-cli to remind me tomorrow at 09:15 to send the print proof.” [CLI skill and command examples](skills/takt-cli/SKILL.md)

Preview an external assistant’s proposed edits with `takt task batch --dry-run --file changes.json`. Apply the approved file as one undoable batch.

## Optional AI and storage

Choose a provider in **Settings → Assistant**. For local inference on Apple Silicon, Takt can download Ternary Bonsai 2 9B and its matching PrismML fork of llama.cpp. You can also use Ollama or enter an OpenAI-compatible server URL. When you select a remote provider, chat and AI Quick Capture send their input to that server.

Tasks, notes, attachments and chat history live in `~/Library/Application Support/dev.takt.desktop/`. **Settings → Backup** supports backup and restore, including import from Untask. Backup archives contain readable data.

## Project

Takt builds on [Untask 0.2.1](https://github.com/mbenhard/untask/tree/5564911474759563513307cef9b94f7c595d3631). Its React interface runs in the system WKWebView through Tauri 2. Rust manages SQLite, files and assistant requests. Swift connects to EventKit and macOS notifications.

[Detailed user guide in Russian](docs/guide.ru.md) · [MIT license](LICENSE) · [Third-party notices](THIRD-PARTY-NOTICES.txt)
