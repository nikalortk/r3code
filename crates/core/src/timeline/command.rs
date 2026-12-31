//! Reads just enough shell to name a command in one line.

use std::borrow::Cow;

/// One word of a command, or what separates two commands.
#[derive(Debug, PartialEq)]
enum Token {
    Word(String),
    /// `&&`, `||`, `;`, `|`, `&` or a line break.
    Separator,
}

/// `None` when quotes do not balance.
fn tokenize(command: &str) -> Option<Vec<Token>> {
    let mut tokens = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_default();
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\\' => match chars.next()? {
                            c @ ('"' | '\\' | '$' | '`') => word.push(c),
                            '\n' => {}
                            c => word.extend(['\\', c]),
                        },
                        c => word.push(c),
                    }
                }
            }
            '\\' => match chars.next()? {
                '\n' => {}
                c => word.get_or_insert_default().push(c),
            },
            '#' if word.is_none() => while chars.next_if(|c| *c != '\n').is_some() {},
            ' ' | '\t' | '\r' => tokens.extend(word.take().map(Token::Word)),
            '\n' | ';' | '&' | '|' => {
                // `2>&1` and `>|` are part of a redirection.
                if word.as_ref().is_some_and(|word| word.ends_with('>')) {
                    word.get_or_insert_default().push(c);
                    continue;
                }
                tokens.extend(word.take().map(Token::Word));
                if tokens.last() != Some(&Token::Separator) {
                    tokens.push(Token::Separator);
                }
            }
            c => word.get_or_insert_default().push(c),
        }
    }
    tokens.extend(word.map(Token::Word));
    Some(tokens)
}

fn base_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn is_shell(program: &str) -> bool {
    matches!(program, "bash" | "sh" | "zsh" | "dash" | "fish")
}

/// The script of a command such as `/usr/bin/bash -lc '…'`.
fn wrapped_script(tokens: &[Token]) -> Option<&str> {
    let mut words = tokens.iter().map(|token| match token {
        Token::Word(word) => Some(word.as_str()),
        Token::Separator => None,
    });
    if !is_shell(base_name(words.next()??)) {
        return None;
    }
    loop {
        let option = words.next()??;
        if !option.starts_with('-') {
            return None;
        }
        if !option.starts_with("--") && option.ends_with('c') {
            return words.next()?;
        }
    }
}

/// The command as the user reads it: without a shell around it, and with control characters
/// made visible.
pub fn display_text(command: &str) -> String {
    let command = command.trim();
    let tokens = tokenize(command);
    // Arguments after the script belong to it and must stay visible.
    let script = tokens.as_deref().and_then(|tokens| {
        let script = wrapped_script(tokens)?;
        matches!(tokens.last(), Some(Token::Word(last)) if last == script).then_some(script)
    });
    visible_controls(script.map_or(command, str::trim)).into_owned()
}

/// Escape bytes would render as gaps. Tabs and line breaks lay out as whitespace.
pub fn visible_controls(text: &str) -> Cow<'_, str> {
    let is_control = |c: char| matches!(c, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}');
    if !text.contains(is_control) {
        return text.into();
    }
    let symbol = |c: char| match c {
        '\u{7f}' => '\u{2421}',
        c if is_control(c) => char::from_u32(0x2400 + u32::from(c)).unwrap_or(c),
        c => c,
    };
    text.chars().map(symbol).collect::<String>().into()
}

/// The program a command mainly runs, such as "cargo" for `cd app && FOO=1 cargo test`.
pub fn program(command: &str) -> Option<String> {
    program_within(command, 0)
}

fn program_within(command: &str, depth: u8) -> Option<String> {
    let tokens = tokenize(command)?;
    if depth < 3
        && let Some(script) = wrapped_script(&tokens)
    {
        return program_within(script, depth + 1);
    }
    let mut fallback = None;
    for segment in tokens.split(|token| *token == Token::Separator) {
        let mut words = segment.iter().filter_map(|token| match token {
            Token::Word(word) => Some(word.as_str()),
            Token::Separator => None,
        });
        let is_assignment = |word: &str| {
            word.split_once('=').is_some_and(|(name, _)| {
                !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            })
        };
        let program = words.by_ref().find(|word| {
            !is_assignment(word)
                && !matches!(
                    *word,
                    "sudo" | "env" | "time" | "nohup" | "exec" | "command" | "then" | "do" | "!" | "{" | "("
                )
                && !word.starts_with('-')
        });
        let Some(program) = program.map(|word| base_name(word.trim_start_matches('('))) else {
            continue;
        };
        // Setting up is not what the command is about.
        if matches!(program, "cd" | "export" | "set" | "source" | "." | "pushd" | "unset" | "ulimit") {
            fallback.get_or_insert(program.to_owned());
            continue;
        }
        let is_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '+');
        // Shell syntax such as `for` or `$(…)` names no program.
        let is_syntax = matches!(program, "for" | "while" | "until" | "if" | "case" | "function" | "[[" | "[");
        return (!is_syntax && !program.is_empty() && program.chars().all(is_name)).then(|| program.to_owned());
    }
    fallback
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hides_the_shell_around_a_command() {
        assert_eq!(display_text("/usr/bin/bash -lc 'git status && ls'"), "git status && ls");
        assert_eq!(display_text(r#"bash -c "echo \"hi\"""#), r#"echo "hi""#);
        assert_eq!(display_text("git status"), "git status");
        assert_eq!(display_text("bash -c 'echo $1' _ arg"), "bash -c 'echo $1' _ arg");
        assert_eq!(display_text("bash -c 'unbalanced"), "bash -c 'unbalanced");
        assert_eq!(display_text("printf '\u{1b}[0m'"), "printf '␛[0m'");
    }

    #[test]
    fn names_the_program() {
        let named = |command: &str| program(command).unwrap_or_default();
        assert_eq!(named("cargo test"), "cargo");
        assert_eq!(named("cd /tmp && FOO=1 /usr/bin/cargo test | tail"), "cargo");
        assert_eq!(named("# note\ngit status"), "git");
        assert_eq!(named("bash -lc 'cd x; npm run build'"), "npm");
        assert_eq!(named("sudo -n systemctl restart x"), "systemctl");
        assert_eq!(named("cd /tmp"), "cd");
        assert_eq!(program("for i in 1 2; do echo $i; done"), None);
        assert_eq!(program("$TOOL run"), None);
        assert_eq!(program("echo 'open"), None);
    }
}
