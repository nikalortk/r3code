<p align="center">
  <img src="./assets/logo/icon-512.png" width="160" height="160" alt="R3 Code logo" />
</p>

<h1 align="center">R3 Code</h1>

<p align="center">T3 Code, rewritten in Rust.</p>

All your coding agents in one native app that opens instantly and barely touches your memory. No browser, no Electron, no web page in disguise: R3 Code draws every pixel itself, in pure Rust.

> [!NOTE]
> R3 Code is an unofficial project. It is not affiliated with, endorsed by, or maintained by T3 Tools, Inc. The original is [T3 Code](https://github.com/pingdotgg/t3code).

## What works

R3 Code connects to the T3 Code on your computer and shows its threads live: prompts, replies, code, images, plans, questions, and everything your agents do in between.

Start a thread with the button next to the search, or with Ctrl+N. Choose a project and a model, then write your prompt. The paperclip attaches pictures and documents, and so do pasting and dropping them. Click an attached picture to see it in full, and the cross to remove it. Prompts to threads that are already there work the same way, even while the agent is busy.

Drag over the text of a thread to select it, across as many messages as you like, and copy it with Ctrl+C. It is copied as Markdown, so lists, tables and links stay what they are. Two clicks select a word, three a paragraph or a line of code, a click with Shift extends the selection, and Ctrl+A then selects the whole thread. The right mouse button opens a menu with the same, also for links and in the prompt.

Click a picture in a reply or among an agent's steps to open it. Click it again to zoom in, or use Ctrl and the wheel, and drag it around. The arrow keys go to the next one, and Escape closes it. The button next to the cross adds it to your prompt.

The filter next to the search limits the list to a project. Click one with Shift to add it to others, or to take it out again, and use the pin to keep a project at the top. Clones of a repository count as one project, on whatever computer they are. If you [paired other computers](#other-computers), you can also choose whose threads show. The arrow keys, Enter and Ctrl+Shift+P do the same as the mouse. R3 Code remembers the filter for its next start.

The button in the top left corner hides the list of threads, and so does Ctrl+B. R3 Code remembers that for its next start.

Drag the edge of the list to make it wider or narrower. Two clicks on the edge bring back the usual width. Drag it all the way to the left to hide the list. To get it back, move the pointer to the middle of the window's left edge, and click the handle there or drag it to the right. R3 Code remembers the width, too.

In a window narrower than 768 pixels, the list lies over the page instead of next to it, as in T3 Code. It is hidden at first, and closes when you open a thread, press Escape or click beside it. If your desktop has larger text, this already happens in wider windows: at a text scale of 1.25, below 960 pixels. R3 Code reads that scale when it starts.

The arrows next to the logo go back to what was open before, and forward again. So do Ctrl+[ and Ctrl+], and the thumb buttons of a mouse.

It looks like your T3 Code, too: see [Themes](#themes).

Much is still missing: you can't answer an agent's questions, stop it, or draw on pictures yet, and new threads take their branch and permissions from T3 Code's settings. Buttons for such things are there, but do nothing.

## Run it

You need [Rust](https://rustup.rs) 1.95 or newer and a running [T3 Code](https://github.com/pingdotgg/t3code). R3 Code only runs on Linux so far, on Wayland or X11.

```sh
cargo run --release
```

On its first start, R3 Code asks T3 Code for a session that can read and send prompts, and keeps it in `~/.config/r3code/sessions`. `t3 auth session list` shows it, and `t3 auth session revoke <id>` ends it.

| Variable | Meaning |
| --- | --- |
| `T3CODE_HOME` | T3 Code's folder, if it isn't `~/.t3` |
| `R3CODE_SERVER_URL` | Another server, such as `http://192.168.1.20:3773`. It needs a token, too. |
| `R3CODE_TOKEN` | The token of a T3 Code session, instead of asking for one |

### Other computers

R3 Code can show the threads of T3 Code on other computers next to yours. T3 Code has to accept connections from your network there, as it does with `t3 serve --lan`. Then run `t3 pair` on that computer, and give R3 Code the link that it prints:

```sh
cargo run --release -- pair "http://192.168.1.20:3773/pair#token=…"
```

From its next start on, R3 Code connects to that computer, too. A link works only once, and `t3 auth session list` on the other computer shows the session that it was traded for. R3 Code keeps it in `~/.config/r3code/environments`. Delete the computer's file there to disconnect it.

Each computer has to be paired with R3 Code itself, even if T3 Code already knows it: T3 Code encrypts the access it has, and R3 Code doesn't touch that. Only `http://` addresses work so far, so the other computer has to be in the same network or VPN. The connection isn't encrypted by itself.

## Themes

R3 Code has the theme that T3 Code's desktop app has on the same computer: light, dark or the system's, its built-in themes, and the ones you or your agents made. Change it there, and R3 Code changes with it, without a restart. If the desktop app was never used here, R3 Code takes the theme that the T3 Code server has as its default.

It only reads T3 Code's files, `~/.config/t3code-v2/Local Storage` and `~/.t3/userdata`, and never writes to them.

A theme can bring its own CSS. R3 Code isn't a web page, so it takes over the colors, borders, corners, shadows and fonts of the parts that T3 Code names for themes, and leaves out the rest, such as background images, animations and layout.

## Work on it

A debug build, from `cargo run`, has fake models, as T3 Code's own development mode does. It starts a T3 Code server just for this checkout, with its threads in `.t3`, apart from your own. That server's only agent is T3 Code's Replay (dev), which plays recorded turns: its models are scenarios, such as Showcase, Write approval or Question. Every real provider is off there, so nothing reaches a paid model. The server stops when the app does.

The replay agent comes from T3 Code's source, so clone [T3 Code](https://github.com/pingdotgg/t3code) to `t3code` next to this repository, or set `T3CODE_SOURCE` to it. You also need Node.js and an installed `t3`, or `T3CODE_CLI` set to it. `R3CODE_FAKE_MODELS=0` makes a debug build use your own T3 Code instead.

`cargo run --profile fast` and `--release` always use your own T3 Code. The fast profile is optimised too, but much quicker to rebuild.

A new Git worktree starts without a build. Run `scripts/seed-target.sh` in it to copy the one from your main checkout, so that only R3 Code itself is compiled again. Keep that build fresh by running this in the main checkout after a pull:

```sh
cargo build --profile fast
```

## License

[MIT](./LICENSE). R3 Code also contains work by others: see the [third-party notices](./THIRD_PARTY_NOTICES.md).
