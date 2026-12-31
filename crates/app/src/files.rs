//! Icons for files, chosen by their names as T3 Code does.

use gpui::Hsla;

use crate::{
    assets::{Icon, Symbol},
    theme::{Document, hex, theme},
};

macro_rules! file_icons {
    ($($icon:ident $drawing:literal $color:literal [$($name:literal)*] [$($extension:literal)*];)*) => {
        /// What a file's icon shows.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum FileIcon { $($icon),* }

        impl FileIcon {
            pub fn path(self) -> &'static str {
                match self { $(Self::$icon => concat!("files/", $drawing),)* }
            }

            fn color(self) -> Hsla {
                hex(shade(match self { $(Self::$icon => $color,)* }))
            }

            fn by_name(name: &str) -> Option<Self> {
                match name {
                    $($($name => Some(Self::$icon),)*)*
                    _ => None,
                }
            }

            fn by_extension(extension: &str) -> Option<Self> {
                match extension {
                    $($($extension => Some(Self::$icon),)*)*
                    _ => None,
                }
            }
        }

        /// The SVG file of a drawing. Some icons share theirs.
        #[allow(unreachable_patterns)]
        pub fn drawing(name: &str) -> Option<&'static str> {
            match name {
                $($drawing => Some(include_str!(concat!("../assets/files/", $drawing, ".svg"))),)*
                _ => None,
            }
        }
    };
}

// The icon, its drawing and color, and the names and extensions of the files that have it.
file_icons! {
    Agents "agents" 0xadadb1 ["agents.md"] [];
    Astro "astro" 0xd568ea [] ["astro"];
    Babel "babel" 0xffd452 [
        ".babelrc" ".babelrc.json" "babel.config.cjs" "babel.config.js" "babel.config.json" "babel.config.mjs"
    ] [];
    Bash "bash" 0x5ecc71 [
        ".bash_profile" ".bashrc" ".zprofile" ".zshenv" ".zshrc"
    ] ["bash" "csh" "fish" "ksh" "sh" "zsh"];
    Biome "biome" 0x69b1ff ["biome.json" "biome.jsonc"] [];
    Bootstrap "bootstrap" 0x9d6afb [
        "bootstrap.bundle.js" "bootstrap.bundle.min.js" "bootstrap.css" "bootstrap.js" "bootstrap.min.css"
        "bootstrap.min.js"
    ] [];
    Browserslist "browserslist" 0xffd452 [".browserslistrc"] [];
    Bun "bun" 0x79697b ["bun.lock" "bun.lockb"] [];
    C "c" 0x69b1ff [] ["c" "h"];
    Claude "claude" 0xffa359 ["claude.md"] [];
    Cpp "cpp" 0x69b1ff [] ["cc" "cpp" "cxx" "hh" "hpp" "hxx" "inl"];
    CSharp "csharp" 0xd568ea [] ["cs" "csx"];
    Css "css" 0x9d6afb [] ["css" "less" "postcss" "styl"];
    Dart "dart" 0x68cdf2 [] ["dart"];
    Database "database" 0xd568ea [] ["db" "sql" "sqlite" "sqlite3"];
    Default "default" 0xadadb1 [] [];
    Diff "diff" 0x5ecc71 [] ["diff" "patch"];
    Docker "docker" 0x69b1ff [
        ".dockerignore" "compose.yaml" "compose.yml" "docker-compose.override.yml" "docker-compose.yaml"
        "docker-compose.yml" "dockerfile"
    ] [];
    Elixir "elixir" 0xd568ea ["mix.lock"] ["ex" "exs"];
    Epub "epub" 0x9d6afb [] ["epub"];
    Eslint "eslint" 0x9d6afb [
        ".eslintignore" ".eslintrc" ".eslintrc.cjs" ".eslintrc.js" ".eslintrc.json" ".eslintrc.yaml"
        ".eslintrc.yml" "eslint.config.cjs" "eslint.config.js" "eslint.config.mjs" "eslint.config.mts"
        "eslint.config.ts"
    ] [];
    Font "font" 0xadadb1 [] ["eot" "otf" "ttf" "woff" "woff2"];
    Git "git" 0xd5512f [".gitattributes" ".gitignore" ".gitkeep" ".gitmodules"] [];
    Go "go" 0x68cdf2 [] ["go"];
    GraphQl "graphql" 0xff678d [] ["gql" "graphql"];
    Haskell "haskell" 0x9d6afb [] ["hs" "lhs"];
    Html "html" 0xffa359 [] ["htm" "html" "xhtml"];
    Image "image" 0xff678d [] ["avif" "bmp" "gif" "heic" "heif" "icns" "ico" "jpeg" "jpg" "png" "tif" "tiff" "webp"];
    Java "java" 0xffa359 [] ["java"];
    JavaScript "javascript" 0xffd452 [] ["cjs" "js" "mjs"];
    JavaScriptTest "javascript-test" 0xff6762 [] ["spec.js" "spec.jsx" "test.js" "test.jsx"];
    Json "json" 0xffa359 [] ["json" "json5" "jsonc" "jsonl"];
    Kotlin "kotlin" 0xff678d [] ["kt" "kts"];
    Lua "lua" 0x69b1ff [] ["lua" "luau"];
    Markdown "markdown" 0x5ecc71 [] ["markdown" "md" "mdx" "mdx.tsx"];
    Mcp "mcp" 0x64d1db [] ["mcp"];
    NextJs "nextjs" 0xadadb1 ["next.config.js" "next.config.mjs" "next.config.mts" "next.config.ts"] [];
    Npm "npm" 0xadadb1 ["package.json"] [];
    ObjectiveC "objc" 0xff8c5b [] ["m" "mm"];
    OxcConfig "oxc" 0xadadb1 [
        ".oxfmtrc.json" ".oxfmtrc.jsonc" ".oxlintrc.jsonc" "oxfmt.config.mts" "oxfmt.config.ts"
        "oxlint.config.mts" "oxlint.config.ts"
    ] [];
    Oxc "oxc" 0x68cdf2 [".oxlintrc.json"] [];
    Pdf "pdf" 0xff6762 [] ["pdf"];
    Php "php" 0x9d6afb [] ["php"];
    Pnpm "pnpm" 0xffa359 [
        "pnpm-lock.yaml" "pnpm-lock.yml" "pnpm-workspace.yaml" "pnpm-workspace.yml" "pnpmfile.cjs"
        "pnpmfile.js"
    ] [];
    PostCss "postcss" 0xff6762 [
        ".postcssrc" ".postcssrc.json" ".postcssrc.yaml" ".postcssrc.yml" "postcss.config.cjs"
        "postcss.config.js" "postcss.config.mjs" "postcss.config.ts"
    ] [];
    PowerShell "powershell" 0x69b1ff [] ["ps1" "psd1" "psm1"];
    Prettier "prettier" 0x64d1db [
        ".prettierignore" ".prettierrc" ".prettierrc.cjs" ".prettierrc.js" ".prettierrc.json"
        ".prettierrc.mjs" ".prettierrc.yaml" ".prettierrc.yml" "prettier.config.cjs" "prettier.config.js"
        "prettier.config.mjs"
    ] [];
    Python "python" 0x69b1ff [] ["py" "pyi" "pyw" "pyx"];
    R "r" 0x69b1ff [] ["r"];
    React "react" 0x68cdf2 [] ["jsx" "tsx"];
    Rolldown "rolldown" 0xff8c5b [
        "rolldown.config.cjs" "rolldown.config.cts" "rolldown.config.js" "rolldown.config.mjs"
        "rolldown.config.mts" "rolldown.config.ts"
    ] [];
    Ruby "ruby" 0xff6762 ["gemfile" "rakefile"] ["erb" "gemspec" "rake" "rb"];
    Rust "rust" 0xffa359 [] ["rs"];
    Sass "sass" 0xff678d [] ["sass" "scss"];
    Scala "scala" 0xff6762 [] ["scala"];
    Slides "slides" 0xffa359 [] ["odp" "ppt" "pptx"];
    Spreadsheet "spreadsheet" 0x5ecc71 [] ["csv" "ods" "tsv" "xls" "xlsx"];
    Stylelint "stylelint" 0xadadb1 [
        ".stylelintignore" ".stylelintrc" ".stylelintrc.cjs" ".stylelintrc.js" ".stylelintrc.json"
        ".stylelintrc.mjs" ".stylelintrc.yaml" ".stylelintrc.yml" "stylelint.config.cjs" "stylelint.config.js"
        "stylelint.config.mjs"
    ] [];
    Svelte "svelte" 0xff6762 [] ["svelte"];
    Svg "svg" 0xffa359 [] ["svg"];
    Svgo "svgo" 0x5ecc71 ["svgo.config.cjs" "svgo.config.js" "svgo.config.mjs" "svgo.config.ts"] [];
    Swift "swift" 0xffa359 [] ["swift"];
    Tailwind "tailwind" 0x68cdf2 [
        "tailwind.config.cjs" "tailwind.config.js" "tailwind.config.mjs" "tailwind.config.ts"
    ] [];
    Terraform "terraform" 0x9d6afb [".terraform.lock.hcl"] ["tf" "tfstate" "tfvars"];
    Text "text" 0xadadb1 [

    ] ["cfg" "conf" "editorconfig" "env" "env.development" "env.local" "env.production" "ini" "log" "rst" "txt"];
    Toml "toml" 0xadadb1 [] ["toml"];
    TypeScript "typescript" 0x69b1ff [] ["cts" "mts" "ts"];
    TypeScriptConfig "typescript" 0xadadb1 ["tsconfig.json"] [];
    TypeScriptTest "typescript-test" 0xff6762 [] ["spec.ts" "spec.tsx" "test.ts" "test.tsx"];
    Video "video" 0xa631be [] ["avi" "m2t" "m2ts" "m4v" "mkv" "mov" "mp4" "ogv" "webm"];
    Vite "vite" 0xd568ea ["vite.config.js" "vite.config.mjs" "vite.config.mts" "vite.config.ts"] [];
    Vitest "vitest" 0x5ecc71 [
        "vitest.config.cjs" "vitest.config.cts" "vitest.config.js" "vitest.config.mjs" "vitest.config.mts"
        "vitest.config.ts" "vitest.workspace.js" "vitest.workspace.mjs" "vitest.workspace.mts"
        "vitest.workspace.ts"
    ] [];
    VsCode "vscode" 0x69b1ff [] ["code-workspace"];
    Vue "vue" 0x5ecc71 [] ["vue"];
    Wasm "wasm" 0x9d6afb [] ["wasm" "wast" "wat"];
    Webpack "webpack" 0x69b1ff [
        "webpack.config.babel.js" "webpack.config.cjs" "webpack.config.js" "webpack.config.mjs"
        "webpack.config.ts"
    ] [];
    Word "word" 0x69b1ff [] ["doc" "docx" "odt" "rtf"];
    Xml "xml" 0xffa359 [] ["xml" "xsd" "xsl" "xslt"];
    Yaml "yml" 0xff6762 [] ["yaml" "yml"];
    Zig "zig" 0xffa359 [] ["zig"];
    Zip "zip" 0xffa359 [] ["7z" "bz2" "gz" "jar" "rar" "tar" "tgz" "war" "xz" "zip"];
}

/// The colors of icons are written down for dark themes. Light ones need darker colors.
fn shade(dark: u32) -> u32 {
    match dark {
        _ if theme().is_dark => dark,
        0x5ecc71 => 0x199f43,
        0x69b1ff => 0x1a85d4,
        0x9d6afb => 0x693acf,
        0xffd452 => 0xd5a910,
        0xffa359 => 0xd47628,
        0xd568ea => 0xa631be,
        0xadadb1 => 0x84848a,
        0xff678d => 0xd32a61,
        0x68cdf2 => 0x1ca1c7,
        0xff6762 => 0xd52c36,
        0x64d1db => 0x17a5af,
        0x79697b => 0x594c5b,
        0xd5512f => 0xff8c5b,
        0xff8c5b => 0xd5512f,
        // The rest has one color for both.
        _ => dark,
    }
}

/// The icon for a file or a path to one.
pub fn file_icon(path: &str) -> (Symbol, Hsla) {
    let icon = find(path).unwrap_or(FileIcon::Default);
    (Symbol::File(icon), icon.color())
}

/// The icon in a link to a file and the color of the link's text, if it is not the text's around it.
pub fn link_look(path: &str) -> (Symbol, Hsla, Option<Hsla>) {
    if path.ends_with('/') {
        return (Symbol::Icon(Icon::Folder), theme().muted, Some(theme().document(Document::Other)));
    }
    let (icon, color) = file_icon(path);
    let named = |document| (icon, theme().document(document), Some(theme().document(document)));
    match icon {
        // Red text would look like an error.
        Symbol::File(FileIcon::Pdf) => (icon, theme().document(Document::Pdf), None),
        Symbol::File(FileIcon::Word) => named(Document::Word),
        Symbol::File(FileIcon::Spreadsheet) => named(Document::Spreadsheet),
        Symbol::File(FileIcon::Slides) => named(Document::Slides),
        Symbol::File(FileIcon::Epub) => named(Document::Epub),
        _ => (icon, color, Some(theme().document(Document::Other))),
    }
}

/// The icon for code in a language, if there is one.
pub fn language_icon(language: &str) -> Option<(Symbol, Hsla)> {
    let extension = match language {
        "bash" | "shell" | "shellscript" => "sh",
        "csharp" => "cs",
        "elixir" => "ex",
        "haskell" => "hs",
        "javascript" => "js",
        "kotlin" => "kt",
        "markdown" => "md",
        "plaintext" => "txt",
        "powershell" => "ps1",
        "python" => "py",
        "ruby" => "rb",
        "rust" => "rs",
        "typescript" => "ts",
        other => other,
    };
    let icon = if extension == "dockerfile" { Some(FileIcon::Docker) } else { FileIcon::by_extension(extension) }?;
    Some((Symbol::File(icon), icon.color()))
}

fn find(path: &str) -> Option<FileIcon> {
    let name = path.rsplit(['/', '\\']).next()?;
    // Links may point to a line.
    let name = name.split([':', '#']).next()?.to_ascii_lowercase();
    // "a.test.ts" has the extensions "test.ts" and "ts".
    let mut extensions = name.match_indices('.').map(|(dot, _)| &name[dot + 1..]);
    FileIcon::by_name(&name).or_else(|| extensions.find_map(FileIcon::by_extension))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_come_before_extensions_and_long_extensions_before_short_ones() {
        assert_eq!(find("crates/app/src/main.rs"), Some(FileIcon::Rust));
        assert_eq!(find("src/App.TSX:12:3"), Some(FileIcon::React));
        assert_eq!(find("src/App.test.tsx"), Some(FileIcon::TypeScriptTest));
        assert_eq!(find("docs/CLAUDE.md"), Some(FileIcon::Claude));
        assert_eq!(find("web/package.json#L4"), Some(FileIcon::Npm));
        assert_eq!(find("docker-compose.yml"), Some(FileIcon::Docker));
        assert_eq!(find(".env.local"), Some(FileIcon::Text));
        assert_eq!(find("Report.v2.PDF"), Some(FileIcon::Pdf));
        assert_eq!(find("Makefile"), None);
        assert_eq!(find("PasswordField.qml"), None);
    }

    #[test]
    fn documents_color_their_links() {
        let text_color = |path| link_look(path).2;
        assert_eq!(text_color("a/b.rs"), Some(theme().document(Document::Other)));
        assert_eq!(text_color("a/b/"), Some(theme().document(Document::Other)));
        assert_eq!(text_color("a/b.pdf"), None);
        assert_ne!(text_color("a/b.docx"), Some(theme().document(Document::Other)));
    }

    #[test]
    fn every_icon_has_a_drawing() {
        for path in ["a.rs", "a.pdf", "tsconfig.json", ".oxfmtrc.json", "a"] {
            let (icon, _) = file_icon(path);
            assert!(drawing(icon.path().strip_prefix("files/").unwrap()).is_some(), "{path}");
        }
    }
}
