//! Colours code with the lexers that T3 Code uses.
//!
//! `highlights.wasm` is Pierre's `@pierre/highlights` 0.5.1 (Apache-2.0): hand-written lexers for
//! 150 languages. They run in an interpreter here, where a typical block takes less than a
//! millisecond. They only tell kinds of tokens apart; [`Syntax`](crate::theme::Syntax) has the colours.

use std::{
    ops::Range,
    sync::{Arc, LazyLock, Mutex, OnceLock, PoisonError},
};

use wasmi::{Caller, CompilationMode, Config, Engine, Error, Instance, Linker, Memory, Module, Store, TypedFunc};

/// The kind of code that is nothing special.
pub const PLAIN: u8 = 0;

/// Longer blocks stay plain, as working out their colours would delay a frame.
const MAX_CODE: usize = 256 * 1024;
/// The server sends no more of a file than this, and the user may add some.
const MAX_FILE: usize = 2 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Token {
    pub end: usize,
    pub kind: u8,
}

/// The colours of one code block, worked out when it is first shown.
#[derive(Debug, Default)]
pub struct Highlight {
    colored: OnceLock<Arc<Colored>>,
    is_continued: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Colored {
    /// Covers the code in order.
    pub tokens: Vec<Token>,
}

impl Colored {
    /// The colours of a whole file. This can take too long for a frame.
    pub fn of_file(language: &str, code: &str) -> Self {
        // Blocks have another one, so that none of them waits for a file.
        static LEXER: Mutex<Option<Lexer>> = Mutex::new(None);
        let language = language_id(language);
        let is_plain = language == 0 || code.len() > MAX_FILE;
        let tokens = (!is_plain).then(|| whole(&LEXER, language, code)).flatten();
        Self { tokens: tokens.unwrap_or_else(|| plain(code)) }
    }

    /// Moves the colours along with a change, until they are worked out again. What is new looks
    /// like what it was added to.
    pub fn change(&mut self, removed: &Range<usize>, added: usize) {
        let mut before = 0;
        self.tokens.retain_mut(|token| {
            if token.end >= removed.end {
                token.end = token.end + added - removed.len();
            } else {
                token.end = token.end.min(removed.start);
            }
            let is_empty = token.end <= before;
            before = before.max(token.end);
            !is_empty
        });
        if self.tokens.is_empty() && added > 0 {
            self.tokens.push(Token { end: added, kind: PLAIN });
        }
    }

    /// The tokens in a part of the code, where each of them ends at the latest.
    pub fn within(&self, range: Range<usize>) -> impl Iterator<Item = Token> {
        let first = self.tokens.partition_point(|token| token.end <= range.start);
        let mut is_done = range.is_empty();
        self.tokens[first..].iter().map_while(move |token| {
            let token = (!is_done).then(|| Token { end: token.end.min(range.end), ..*token });
            is_done |= token.is_some_and(|token| token.end == range.end);
            token
        })
    }
}

fn plain(code: &str) -> Vec<Token> {
    vec![Token { end: code.len(), kind: PLAIN }]
}

impl Highlight {
    /// For a new version of a block that is still being written.
    pub fn after(earlier: &Highlight) -> Self {
        Self { colored: OnceLock::new(), is_continued: earlier.is_continued || earlier.get().is_some() }
    }

    pub fn get(&self) -> Option<&Arc<Colored>> {
        self.colored.get()
    }

    /// Whether an earlier version already had its colours, so that this one should too.
    pub fn is_continued(&self) -> bool {
        self.is_continued
    }

    pub fn compute(&self, language: &str, code: &str) -> &Arc<Colored> {
        self.colored.get_or_init(|| {
            static LEXER: Mutex<Option<Lexer>> = Mutex::new(None);
            let language = language_id(language);
            let colored = if language == 0 || code.len() > MAX_CODE {
                None
            } else if self.is_continued {
                continued(language, code)
            } else {
                whole(&LEXER, language, code)
            };
            // Without its colours the code is still readable.
            Arc::new(Colored { tokens: colored.unwrap_or_else(|| plain(code)) })
        })
    }
}

fn whole(lexer: &Mutex<Option<Lexer>>, language: u8, code: &str) -> Option<Vec<Token>> {
    let mut kept = lexer.lock().unwrap_or_else(PoisonError::into_inner);
    let mut lexer = kept.take().or_else(|| Lexer::new().ok())?;
    let tokens = lexer.whole(language, code).ok()?;
    *kept = Some(lexer).filter(Lexer::is_small);
    Some(tokens)
}

/// Only one block grows at a time, so only the last one is kept.
fn continued(language: u8, code: &str) -> Option<Vec<Token>> {
    static GROWING: Mutex<Option<Growing>> = Mutex::new(None);
    let mut kept = GROWING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut growing = match kept.take() {
        Some(growing) if growing.language == language && code.starts_with(&growing.code) => growing,
        _ => Growing::new(language).ok()?,
    };
    // This may turn out to be half of a line break.
    growing.grow(code.strip_suffix('\r').unwrap_or(code)).ok()?;
    let mut tokens = growing.tokens.clone();
    push(&mut tokens, code.len(), None);
    *kept = Some(growing);
    Some(tokens)
}

/// One instance of the module, which has its own memory.
struct Lexer {
    store: Store<()>,
    instance: Instance,
    memory: Memory,
}

impl Lexer {
    fn new() -> Result<Self, Error> {
        static LEXERS: LazyLock<Result<(Module, Linker<()>), Error>> = LazyLock::new(|| {
            let mut config = Config::default();
            // Each language only uses a few of the functions.
            config.compilation_mode(CompilationMode::Lazy);
            let engine = Engine::new(&config);
            let module = Module::new(&engine, include_bytes!("../assets/highlights/highlights.wasm"))?;
            let mut linker = Linker::new(&engine);
            linker.func_wrap("env", "is_id_start", |caller: Caller<()>, at: u32, len: u32| {
                u32::from(character(&caller, at, len).is_some_and(unicode_ident::is_xid_start))
            })?;
            linker.func_wrap("env", "is_id_continue", |caller: Caller<()>, at: u32, len: u32| {
                let continues = |c| matches!(c, '\u{200c}' | '\u{200d}') || unicode_ident::is_xid_continue(c);
                u32::from(character(&caller, at, len).is_some_and(continues))
            })?;
            Ok((module, linker))
        });
        let (module, linker) = LEXERS.as_ref().map_err(|error| Error::new(error.to_string()))?;
        let mut store = Store::new(module.engine(), ());
        let instance = linker.instantiate_and_start(&mut store, module)?;
        let memory = instance.get_memory(&store, "memory").ok_or_else(missing)?;
        Ok(Self { store, instance, memory })
    }

    /// Memory never shrinks, so an instance that has seen a long text is not worth keeping.
    fn is_small(&self) -> bool {
        self.memory.size(&self.store) <= 32
    }

    fn whole(&mut self, language: u8, code: &str) -> Result<Vec<Token>, Error> {
        // The module's own data ends where the text starts, and it reads a little beyond the text.
        const TEXT: usize = 81920;
        const BEYOND: usize = 96;
        const LINE_RECORDS: u8 = 3;
        const NEW_LINE: usize = u32::MAX as usize;

        let pages = (TEXT + code.len() + BEYOND).div_ceil(65536) as u64;
        let missing = pages.saturating_sub(self.memory.size(&self.store));
        if missing > 0 {
            self.memory.grow(&mut self.store, missing)?;
        }
        let memory = self.memory.data_mut(&mut self.store);
        memory[0] = language;
        memory[1] = LINE_RECORDS;
        memory[2..6].copy_from_slice(&(code.len() as u32).to_le_bytes());
        memory[TEXT..TEXT + code.len()].copy_from_slice(code.as_bytes());
        memory[TEXT + code.len()] = 0;
        self.instance.get_typed_func::<(), ()>(&self.store, "highlight")?.call(&mut self.store, ())?;

        let memory = self.memory.data(&self.store);
        let start = number(memory, 6);
        let records = memory.get(start..start + number(memory, 10)).unwrap_or_default();
        let mut offsets = Offsets::new(code);
        let mut tokens = Vec::with_capacity(records.len() / 16);
        for record in records.as_chunks::<8>().0 {
            let end = offsets.advance(number(record, 0));
            let kind = number(record, 4);
            push(&mut tokens, end, if kind == NEW_LINE { None } else { Some(kind as u8) });
        }
        push(&mut tokens, code.len(), None);
        Ok(tokens)
    }

    fn number(&mut self, name: &str, line: u32) -> Result<usize, Error> {
        let function: TypedFunc<u32, u32> = self.instance.get_typed_func(&self.store, name)?;
        Ok(function.call(&mut self.store, line)? as usize)
    }
}

/// A block that is still being written. The module keeps the state of its lexer for each line, so
/// only new text has to be read.
struct Growing {
    lexer: Lexer,
    language: u8,
    code: String,
    tokens: Vec<Token>,
    /// The last line, which may still change.
    line: u32,
    line_start: usize,
    /// How many tokens end before the last line.
    finished: usize,
}

impl Growing {
    fn new(language: u8) -> Result<Self, Error> {
        let mut lexer = Lexer::new()?;
        let Lexer { store, instance, .. } = &mut lexer;
        let at = instance.get_typed_func::<u32, u32>(&*store, "liveStage")?.call(&mut *store, 0)?;
        let start = instance.get_typed_func::<(u32, u32, u32), ()>(&*store, "liveInitDoc")?;
        start.call(store, (at, 0, language.into()))?;
        Ok(Self { lexer, language, code: String::new(), tokens: Vec::new(), line: 0, line_start: 0, finished: 0 })
    }

    fn grow(&mut self, code: &str) -> Result<(), Error> {
        let added = &code[self.code.len()..];
        if added.is_empty() {
            return Ok(());
        }
        let column = self.code[self.line_start..].encode_utf16().count() as u32;
        self.append(self.line, column, added)?;
        self.code.push_str(added);

        self.tokens.truncate(self.finished);
        // The last token may have reached into the line that is read again.
        if let Some(last) = self.tokens.last_mut() {
            last.end = self.line_start;
        }
        let lines = self.lexer.instance.get_typed_func::<(), u32>(&self.lexer.store, "liveLineCount")?;
        let last = lines.call(&mut self.lexer.store, ())?.saturating_sub(1);
        for line in self.line..=last {
            self.finished = self.tokens.len();
            self.line = line;
            let len = self.lexer.number("liveLineByteLen", line)?;
            let flags = self.lexer.number("liveLineFlags", line)?;
            let count = self.lexer.number("liveLineTokCount", line)?;
            let records = self.lexer.number("liveLineTokPtr", line)?;
            let end = self.line_start + len;
            let is_wide = flags & 4 != 0;
            let size = if is_wide { 8 } else { 4 };
            let memory = self.lexer.memory.data(&self.lexer.store);
            let mut offsets = Offsets::new(&self.code[self.line_start..end]);
            for record in memory.get(records..records + count * size).unwrap_or_default().chunks_exact(size) {
                let first = number(record, 0);
                let (at, kind) = if is_wide { (first, number(record, 4)) } else { (first & 0xff_ffff, first >> 24) };
                push(&mut self.tokens, self.line_start + offsets.advance(at), Some(kind as u8));
            }
            let end = if line == last { self.code.len() } else { end + (flags & 3) };
            push(&mut self.tokens, end, None);
            if line < last {
                self.line_start = end;
            }
        }
        Ok(())
    }

    fn append(&mut self, line: u32, column: u32, text: &str) -> Result<(), Error> {
        const HEAD: u32 = 28;
        let Lexer { store, instance, memory } = &mut self.lexer;
        let stage = instance.get_typed_func::<u32, u32>(&*store, "liveStage")?;
        let at = stage.call(&mut *store, HEAD + text.len() as u32)? as usize;
        let head = [1, line, column, line, column, HEAD, text.len() as u32];
        let staged = memory.data_mut(&mut *store).get_mut(at..at + HEAD as usize + text.len()).ok_or_else(missing)?;
        for (place, value) in staged.as_chunks_mut().0.iter_mut().zip(head) {
            *place = value.to_le_bytes();
        }
        staged[HEAD as usize..].copy_from_slice(text.as_bytes());
        instance.get_typed_func::<(u32, u32), ()>(&*store, "liveApplyEdits")?.call(&mut *store, (at as u32, 0))?;
        instance.get_typed_func::<(u32, u32, u32), u32>(&*store, "liveRun")?.call(store, (i32::MAX as u32, 0, 0))?;
        Ok(())
    }
}

/// The module counts UTF-16 units.
struct Offsets<'a> {
    text: &'a str,
    is_ascii: bool,
    units: usize,
    bytes: usize,
}

impl<'a> Offsets<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, is_ascii: text.is_ascii(), units: 0, bytes: 0 }
    }

    /// The byte offset of a unit after the last one.
    fn advance(&mut self, units: usize) -> usize {
        if self.is_ascii {
            return units.min(self.text.len());
        }
        for c in self.text[self.bytes..].chars() {
            if self.units >= units {
                break;
            }
            self.units += c.len_utf16();
            self.bytes += c.len_utf8();
        }
        self.bytes
    }
}

/// Text without a kind is a line break, which looks the same in any colour.
fn push(tokens: &mut Vec<Token>, end: usize, kind: Option<u8>) {
    match tokens.last_mut() {
        Some(last) if last.end >= end => {}
        Some(last) if kind.is_none_or(|kind| kind == last.kind) => last.end = end,
        None if end == 0 => {}
        _ => tokens.push(Token { end, kind: kind.unwrap_or(PLAIN) }),
    }
}

fn character(caller: &Caller<()>, at: u32, len: u32) -> Option<char> {
    let memory = caller.get_export("memory")?.into_memory()?;
    let bytes = memory.data(caller).get(at as usize..(at + len) as usize)?;
    std::str::from_utf8(bytes).ok()?.chars().next()
}

fn number(bytes: &[u8], at: usize) -> usize {
    bytes.get(at..at + 4).map_or(0, |bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize)
}

fn missing() -> Error {
    Error::new("the lexers are incomplete")
}

/// A name of 0 is plain text.
fn language_id(name: &str) -> u8 {
    // `gitignore` has no lexer; T3 Code uses this one.
    let name = if name == "gitignore" { "ini" } else { name };
    LANGUAGES.iter().position(|names| names.split(' ').any(|known| known == name)).unwrap_or(0) as u8
}

/// The names of each lexer, by its number.
#[rustfmt::skip]
const LANGUAGES: [&str; 153] = [
    "plain plaintext text txt", "abap", "ada adb ads", "angular-html", "apache apacheconf htaccess", "apex",
    "applescript", "adoc asciidoc", "asm assembly mips mipsasm riscv s", "astro", "awk",
    "bash sh shell shellscript shellsession zsh", "bat batch batchfile cmd dos", "bib bibtex", "bicep", "blade", "c h",
    "c3", "clj cljc cljs clojure edn", "cmake", "cbl cob cobol", "codeowners", "codeql ql", "coffee coffeescript",
    "coq rocq", "c++ cc cpp cxx hh hpp hxx", "c# cs csharp", "css postcss qss", "csv", "cu cuda cuh", "cql cypher", "d",
    "dart", "dax", "diff git-commit git-rebase patch", "containerfile docker dockerfile", "dotenv env", "elixir ex exs",
    "elm", "erb", "erl erlang hrl", "fish", "f03 f08 f90 f95 fortran fortran-free-form", "f f77 for fortran-fixed-form",
    "f# fs fsharp fsi fsx", "gdresource godot-resource tres tscn", "gd gdscript", "gdshader gdshaderinc godot-shader",
    "cucumber feature gherkin", "gleam", "comp frag geom glsl vert", "gnuplot gp", "go golang", "gql graphql", "groq",
    "gradle groovy gsh gvy gy nextflow nextflow-groovy nf", "hack", "haml", "handlebars hbs mustache", "haskell hs",
    "haxe hx", "hlsl", "htm html html-derivative", "http", "desktop ini properties systemd", "java", "j2 jinja jinja2",
    "cjs javascript js mjs", "json jsonc", "json5", "jsonl", "jsonnet libsonnet", "jsx", "jl julia", "just justfile",
    "kdl", "kotlin kt kts", "latex tex", "lean lean4", "less", "liquid",
    "cl el elisp emacs-lisp lisp lsp racket rkt scheme scm", "llvm", "log", "lua", "luau", "make makefile mk",
    "markdown md mdc", "matlab octave", "mdx", "mermaid mmd", "mbt moonbit", "nginx", "nim", "nix",
    "m mm objc objcpp objective-c objective-cpp objectivec", "ml mli ocaml", "odin", "openscad scad",
    "delphi dpk dpr lpr object-pascal objectpascal pas pascal pp", "perl pl pm", "php", "plsql", "po pot potx",
    "powerquery pq", "powershell ps ps1 psd1 psm1 pwsh", "prisma", "prolog", "promql", "proto protobuf", "jade pug",
    "puppet", "py python", "qml", "r rscript", "cshtml razor", "reg", "rosmsg", "restructuredtext rst", "rb ruby",
    "rs rust", "sas", "sass", "sbt sc scala", "scss", "shader shaderlab", "sol solidity", "sparql", "sql", "stata",
    "styl stylus", "svelte", "swift", "tcl", "hcl terraform tf tfvars", "toml",
    "angular-ts cts lit mts ts ts-tags typescript", "tsrx", "tsv", "tsx", "ttl turtle", "twig", "typ typst",
    "sv svh system-verilog systemverilog verilog", "vhd vhdl", "vim viml vimscript", "vue vue-html", "wasm wat", "wgsl",
    "mathematica wl wolfram", "svg xml xsd xsl xslt", "yaml yml", "zig zon",
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{Appearance, Syntax, kind};

    fn kinds<'a>(language: &str, code: &'a str) -> Vec<(&'a str, u8)> {
        let highlight = Highlight::default();
        let mut start = 0;
        let mut parts = Vec::new();
        for token in &highlight.compute(language, code).tokens {
            parts.push((&code[start..token.end], token.kind));
            start = token.end;
        }
        assert_eq!(start, code.len());
        parts
    }

    /// Whether text has the colour of that kind. There are more kinds than colours.
    fn assert_kind(language: &str, code: &str, text: &str, name: &str) {
        let kinds = kinds(language, code);
        let found = kinds.iter().find(|(part, _)| part.trim() == text).unwrap_or_else(|| panic!("{text}: {kinds:?}")).1;
        let syntax = Syntax::standard(Appearance::Dark);
        assert_eq!(syntax.color(found), syntax.color(kind(name)), "{text}");
    }

    #[test]
    fn kinds_by_language() {
        let rust = "// ჰი\npub fn add(a: u32) -> String { let b = \"é\\n\"; add(1) }";
        assert_kind("rs", rust, "// ჰი", "comment");
        assert_kind("rust", rust, "add", "function");
        assert_kind("rust", rust, "u32", "type");
        assert_kind("rust", rust, "\\n", "string.escape");
        assert_kind("rust", rust, "1", "number");
        let shell = "gh pr view 12 --json state | head -40 > out.txt";
        assert_kind("sh", shell, "gh", "function");
        assert_kind("sh", shell, "|", "operator");
        assert_kind("sh", shell, "out.txt", "variable");
        assert_kind("diff", "-a\n+b\n", "b", "diff.plus");
        assert_eq!(kinds("nothing-known", "a b"), [("a b", PLAIN)]);
        assert_eq!(kinds("rust", ""), []);
    }

    #[test]
    fn long_code_is_read_whole() {
        let code = "let value = \"text\"; // comment\n".repeat(4000);
        assert_eq!(kinds("ts", &code).iter().filter(|(_, found)| *found == kind("comment")).count(), 4000);
        assert_eq!(kinds("ts", &code.repeat(4)).len(), 1);
    }

    #[test]
    fn colors_move_along_with_a_change() {
        let code = "let a = 1; // one\nlet b = 2;";
        let colored = Colored::of_file("rs", code);
        for (removed, with) in [(4..5, "name"), (0..0, "x"), (11..18, ""), (6..20, "é\n"), (28..28, "!"), (0..28, "a")]
        {
            let mut changed = code.to_owned();
            changed.replace_range(removed.clone(), with);
            let mut moved = colored.clone();
            moved.change(&removed, with.len());
            assert!(moved.tokens.windows(2).all(|pair| pair[0].end < pair[1].end), "{removed:?}");
            assert_eq!(moved.tokens.last().map(|token| token.end), Some(changed.len()), "{removed:?}");
        }
        let mut empty = Colored::of_file("rs", "");
        empty.change(&(0..0), 3);
        assert_eq!(empty.tokens, [Token { end: 3, kind: PLAIN }]);
        empty.change(&(0..3), 0);
        assert_eq!(empty.tokens, []);
    }

    #[test]
    fn a_part_has_the_colors_that_it_has_in_the_file() {
        let tokens = [(3, 1), (5, 2), (9, 3)].map(|(end, kind)| Token { end, kind }).to_vec();
        let colored = Colored { tokens };
        let within = |range| colored.within(range).map(|token| (token.end, token.kind)).collect::<Vec<_>>();
        assert_eq!(within(0..9), [(3, 1), (5, 2), (9, 3)]);
        assert_eq!(within(3..5), [(5, 2)]);
        assert_eq!(within(1..4), [(3, 1), (4, 2)]);
        assert_eq!(within(4..4), []);
    }

    #[test]
    fn growing_code_has_the_same_kinds() {
        let code = "/* a\nb */ let x = `t\n${1} u ${2}`;\r\nfoo(\"é😀\", y);\n\n// end\n";
        let mut highlight = Highlight::default();
        highlight.compute("ts", "");
        for end in (0..=code.len()).filter(|end| code.is_char_boundary(*end)) {
            let written = &code[..end];
            highlight = Highlight::after(&highlight);
            assert!(highlight.is_continued());
            let grown = &highlight.compute("ts", written).tokens;
            let at_once = &Highlight::default().compute("ts", written).tokens.clone();
            assert_eq!(grown.last().map_or(0, |token| token.end), end);
            let visible = |tokens: &[Token]| {
                let kind = |at| tokens[tokens.partition_point(|token| token.end <= at)].kind;
                (0..end).filter(|at| !written.as_bytes()[*at].is_ascii_whitespace()).map(kind).collect::<Vec<_>>()
            };
            assert_eq!(visible(grown), visible(at_once), "{written:?}");
        }
    }
}
