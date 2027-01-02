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

Start a thread with the button next to the search, or with Ctrl+N. Choose a project and a model, then write your prompt. The paperclip attaches pictures and documents, and so do pasting and dropping them. Click an attached picture to see it in full, and the cross to remove it. The pencil above the full picture lets you draw on it: lines, arrows and text (D, A and T) in six colors, and an eraser (E). Ctrl+Z undoes, Enter saves, and Escape leaves the picture as it was. Prompts to threads that are already there work the same way, even while the agent is busy.

Add a project with "Add project", at the top of the filter next to the search or at the end of the list that a click on the project's name above a new prompt opens. It is T3 Code's own dialog with the same four ways. "New project" makes a Git repository from just a name, and a private one on GitHub too, if you like. "Local folder" goes through your folders as you type: Tab completes, and a folder that isn't there yet is made. "Git URL" and "GitHub repository" clone one into a folder that you choose. T3 Code clones in the background: the line above the prompt shows how far it is, and lets you cancel, try again or remove the project. You can write your first prompt meanwhile, and send it once the clone is done. GitLab, Bitbucket, Azure DevOps and the others show up, too, if you have turned them on in T3 Code.

Search the list with the field above it. Titles, branches, projects and pull requests count, and so do the messages of every thread: those results show the part that fits. A small mistake is forgiven, quotes ask for exactly these words, and the number of a pull request or its link finds its threads. The arrow keys and Enter choose a result, and Escape brings the whole list back. An empty field offers your last searches. While the list is filtered, only what it shows is searched.

The filter next to the search limits the list to a project. Click one with Shift to add it to the others, or to take it out again, and use the pin to keep a project at the top, in T3 Code as well. Clones of a repository count as one project. The arrow keys, Enter, Shift+Enter and Ctrl+Shift+P do the same as the mouse. While the list shows a single project, the button for a new thread and Ctrl+N start right there. Opening a thread that the filter hides, such as with the back button, adds its project. R3 Code remembers the filter for its next start.

Drag over the text of a thread to select it, across as many messages as you like, and copy it with Ctrl+C. It is copied as Markdown, so lists, tables and links stay what they are. Two clicks select a word, three a paragraph or a line of code, a click with Shift extends the selection, and Ctrl+A then selects the whole thread. The right mouse button opens a menu with the same, also for links and in the prompt.

Point at a prompt to copy it with the button below it. The button next to that copies a link, which opens T3 Code with the same prompt, ready to send. Prompts of more than 8,000 characters have no link, since T3 Code wouldn't open it.

Click a picture in a reply or among an agent's steps to open it. Click it again to zoom in, or use Ctrl and the wheel, and drag it around. The arrow keys go to the next one, and Escape closes it. The button next to the cross adds it to your prompt.

Right-click a thread in the list for a menu with what T3 Code offers there. You can pin the thread to the top, rename it in place, copy its link, its ID, its branch or its folder's path, and delete it, which asks first. The other choices are greyed out: R3 Code can't do them yet. Ctrl+Shift+P pins the open thread, and unpins it again.

The two buttons on the right above a thread open terminals: one below the thread, with Ctrl+J, and a panel next to it, with Ctrl+Alt+B. They run where the thread works, and they are T3 Code's own, so they keep running when you hide them, open another thread or close R3 Code. On the page for a new thread they work too, once a project is chosen, and start in its folder. In a terminal, Ctrl+D splits it side by side and Ctrl+Shift+D one below the other, up to four times. Ctrl+N opens another one, Ctrl+Alt+[ and Ctrl+Alt+] go through them, and Ctrl+W closes one for good, which asks first. Drag the edge to make room, and click it twice to go back. Ctrl+Alt+E gives the panel the whole page. It can show files, side chats and the thread's pull request, too; the browser, the diff and the rest are greyed out so far.

The button to the left of those two, or Ctrl+Shift+B, opens and closes a card with the thread's computer, folder, branch, pull request and side chats. The card is next to the thread if there is room. Otherwise, such as with the panel open, it lies over the thread, and a click elsewhere or Escape closes it again.

In the panel, Ctrl+T and then F opens the project's files. Click one to look at it, and click twice or type in it to keep its tab. What you write is saved by itself. Markdown, with the HTML in it, and pictures show as they are meant to look, and the button above them changes to their text. Links to files, in replies and in Markdown, open here as well.

A side chat is a conversation next to a thread, for a question that shouldn't go into the thread itself. Its agent knows what the thread is about, and it stays out of the list. Choose Side chat in the panel, or write `/side` or `/btw` in the prompt, with the question after it to send it at once. A thread can have several, each in a tab with a dot while its agent works. "Add to chat" refers to one in the thread's next prompt. Closing the tab keeps the side chat, and the card with the thread's details opens it again; one that you never wrote in is deleted. The bin deletes it for good, which asks first.

Click the number of a pull request in the list of threads to open it in the panel. The card with the thread's details and "Pull request" in the panel's own list (P) do the same, and a click with Ctrl opens it in your browser instead. It is T3 Code's page. Summary has the description, reviewers, labels, checks and comments. Timeline has everything that happened, in order. Code has the changes of all commits or of one, with the conversations about their lines; the buttons above them show both versions of a file side by side, leave out changes of whitespace or test files, wrap lines and open a tree of the files. Artifacts has what was made for the pull request. Point at a line and click the plus to comment on it: these comments wait until you submit your review. You can comment, reply, react, resolve, approve and edit there, choose reviewers and labels, mark files as viewed, and merge, which asks once more. The button with the three dots has the rest: how to merge, draft, update the branch and close. "Fix" writes a prompt about a comment or a failed check into the thread, for you to send.

Terminals copy with Ctrl+Shift+C and paste with Ctrl+Shift+V. Ctrl+C copies, too, if something is selected, and otherwise stops the program. Ctrl+click opens a link. Shift+Page Up and the wheel scroll back, and Shift selects text in programs that use the mouse themselves.

The button in the top left corner hides the list of threads, and so does Ctrl+B. R3 Code remembers that for its next start.

Drag the edge of the list to make it wider or narrower. Two clicks on the edge bring back the usual width. Drag it all the way to the left to hide the list. To get it back, move the pointer to the middle of the window's left edge, and click the handle there or drag it to the right. R3 Code remembers the width, too.

In a window narrower than 768 pixels, the list lies over the page instead of next to it, as in T3 Code. It is hidden at first, and closes when you open a thread, press Escape or click beside it. If your desktop has larger text, this already happens in wider windows: at a text scale of 1.25, below 960 pixels. R3 Code reads that scale when it starts.

The arrows next to the logo go back to what was open before, and forward again. So do Ctrl+[ and Ctrl+], and the thumb buttons of a mouse.

The chart button below the list, or Ctrl+U, opens what your agents used, as T3 Code's usage page has it. Cost shows what they would have cost at API prices, per provider and per day, what went to input, cache and output, and what fast modes added. Tokens shows the same in tokens. Both break it down per model, or per day, over the past 24 hours, 7, 30 or 90 days. Limits shows how much of each subscription's session and week is left, when it fills up again, and whether you spend it faster than time passes. Several accounts of one provider share a bar. The menus at the top leave out providers. C, T and L switch between the three, Ctrl+Shift+1 to 4 pick the period, and R3 Code remembers all of that.

It looks like your T3 Code, too: see [Themes](#themes).

Much is still missing: you can't answer an agent's questions or stop it yet, and new threads take their branch and permissions from T3 Code's settings. Buttons for such things are there, but do nothing.

## Run it

You need [Rust](https://rustup.rs) 1.95 or newer and a running [T3 Code](https://github.com/pingdotgg/t3code). R3 Code only runs on Linux so far, on Wayland or X11.

```sh
cargo run --release
```

On its first start, R3 Code asks T3 Code for a session that can read, send prompts, use terminals, read what the agents used, clone and publish repositories, and work with pull requests, and keeps it in `~/.config/r3code/sessions`. A session from an older R3 Code can't do all of that, so it asks for a new one once. `t3 auth session list` shows it, and `t3 auth session revoke <id>` ends it.

| Variable | Meaning |
| --- | --- |
| `T3CODE_HOME` | T3 Code's folder, if it isn't `~/.t3` |
| `R3CODE_SERVER_URL` | Another server, such as `http://192.168.1.20:3773`. It needs a token, too. |
| `R3CODE_TOKEN` | The token of a T3 Code session, instead of asking for one |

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
