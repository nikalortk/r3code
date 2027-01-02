# Third-party notices

R3 Code is [MIT licensed](./LICENSE). It also contains work by others, which keeps its own license. The Rust crates it uses aren't copied into this repository; [`Cargo.lock`](./Cargo.lock) lists them.

| What | Where | License |
| --- | --- | --- |
| [T3 Code](https://github.com/pingdotgg/t3code): the rules for what a thread shows, texts, sizes and colors, ported to Rust; its built-in themes; the send button's night sky, status marks and a few icons | `crates/*/src`, `crates/core/assets/themes`, `crates/app/assets/brand`, `crates/app/assets/files` | MIT, Copyright (c) 2026 T3 Tools Inc. |
| [`@pierre/highlights`](https://www.npmjs.com/package/@pierre/highlights) 0.5.1: the lexers that color code, as WebAssembly, and how to call them | `crates/core/assets/highlights`, `crates/core/src/highlight.rs` | Apache-2.0, with [notices](./crates/core/assets/highlights/NOTICE.md) |
| [`@pierre/theme`](https://www.npmjs.com/package/@pierre/theme) 2.0.0: the colors of code | `crates/core/src/theme/syntax.rs` | Apache-2.0; built on [GitHub's VS Code theme](https://github.com/primer/github-vscode-theme): MIT, Copyright (c) 2020 Primer |
| [`@pierre/trees`](https://www.npmjs.com/package/@pierre/trees) 1.0.0: most file icons | `crates/app/assets/files` | Apache-2.0 |
| [`@pierre/diffs`](https://www.npmjs.com/package/@pierre/diffs) 1.7.0-beta.4: the icons for added, changed, moved and deleted files | `crates/app/assets/icons/change-*.svg` | Apache-2.0 |
| Pierre VS Code Icons 0.0.10: some file icons | `crates/app/assets/files` | MIT |
| [Lucide](https://lucide.dev): icons | `crates/app/assets/icons`, `crates/app/assets/files` | ISC, Copyright (c) 2026 Lucide Icons and Contributors; those that come from [Feather](https://feathericons.com): MIT, Copyright (c) 2013-present Cole Bemis |
| [Simple Icons](https://simpleicons.org): logos of languages | `crates/app/assets/files` | CC0 1.0 |
| [`emojibase-data`](https://www.npmjs.com/package/emojibase-data) 18.0.0: the names of emoji on GitHub | `crates/core/assets/emoji` | MIT, Copyright (c) 2017-2019 Miles Johnson |
| [selfh.st icons](https://github.com/selfhst/icons): the logo of Azure DevOps, in one color | `crates/app/assets/brand/azure-devops.svg` | [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) |

The icons were changed: each one is a file of its own, without the size, class and color it had. The app sets those itself.

T3 Code's license doesn't cover its name, wordmark and logos, so R3 Code has its own. The logos of Azure DevOps, Bitbucket, Claude, Cursor, Forgejo, GitCafe, GitHub, GitLab, OpenAI, OpenCode, TanStack and of languages and tools belong to their owners. They only show what something is about.

## MIT License

Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated documentation files (the "Software"), to deal in the Software without restriction, including without limitation the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the Software is furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

## ISC License

Permission to use, copy, modify, and/or distribute this software for any purpose with or without fee is hereby granted, provided that the above copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.

## Apache License 2.0

The full text is in [`crates/core/assets/highlights/LICENSE.md`](./crates/core/assets/highlights/LICENSE.md).
