//! Command line. Spechy-Setup.exe accepts exactly what the inner Tauri NSIS setup accepts and
//! hands it on: `/S` (silent, case-sensitive like NSIS), `/UPDATE`, `/R`, `/P`, `/NS`, `/ARGS`
//! and `/D=<folder>` (must be last, unquoted, rest of the line).

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Args {
    /// Everything after the program name, verbatim.
    pub tail: String,
    pub silent: bool,
    pub update: bool,
    /// The folder of a trailing `/D=`.
    pub dir: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mode {
    /// The window with Welcome, Options, Installing, Done.
    Interactive,
    /// `/UPDATE` from Spechy's updater: small progress view without focus, then gone.
    Update,
    /// `/S` without `/UPDATE`: no window at all.
    Silent,
}

impl Args {
    pub fn mode(&self) -> Mode {
        if self.update {
            Mode::Update
        } else if self.silent {
            Mode::Silent
        } else {
            Mode::Interactive
        }
    }
}

/// Strips the program name from a Windows command line (CommandLineToArgvW rules for argv[0]).
pub fn program_tail(cmdline: &str) -> &str {
    let s = cmdline.trim_start();
    let rest = if let Some(r) = s.strip_prefix('"') {
        match r.find('"') {
            Some(i) => &r[i + 1..],
            None => "",
        }
    } else {
        match s.find([' ', '\t']) {
            Some(i) => &s[i..],
            None => "",
        }
    };
    rest.trim_start()
}

fn dir_start(tail: &str) -> Option<usize> {
    let bytes = tail.as_bytes();
    let mut from = 0;
    while let Some(i) = tail[from..].find("/D=") {
        let at = from + i;
        if at == 0 || bytes[at - 1] == b' ' || bytes[at - 1] == b'\t' {
            return Some(at);
        }
        from = at + 3;
    }
    None
}

/// Whitespace-separated tokens, double quotes group.
pub fn tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
                cur.push(c);
            }
            ' ' | '\t' if !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            _ => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

pub fn parse(tail: &str) -> Args {
    let tail = tail.trim();
    let (head, dir) = match dir_start(tail) {
        Some(i) => (&tail[..i], Some(tail[i + 3..].trim().to_string()).filter(|d| !d.is_empty())),
        None => (tail, None),
    };
    let toks = tokens(head);
    Args {
        tail: tail.to_string(),
        silent: toks.iter().any(|t| t == "/S"),
        update: toks.iter().any(|t| t.eq_ignore_ascii_case("/UPDATE")),
        dir,
    }
}

/// Arguments for the inner setup in the interactive flow: always silent, the user's folder as a
/// trailing `/D=`, and every other switch the user gave passed on unchanged.
pub fn interactive_inner(args: &Args, dir: &str) -> String {
    let head = match dir_start(&args.tail) {
        Some(i) => &args.tail[..i],
        None => &args.tail[..],
    };
    let mut parts: Vec<String> = vec!["/S".into()];
    parts.extend(tokens(head).into_iter().filter(|t| t != "/S"));
    parts.push(format!("/D={}", dir.trim_end_matches(['\\', '/'])));
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_the_program_name() {
        assert_eq!(program_tail(r#""C:\a b\Spechy-Setup.exe" /S /UPDATE /R"#), "/S /UPDATE /R");
        assert_eq!(program_tail(r"Spechy-Setup.exe   /S"), "/S");
        assert_eq!(program_tail(r#""C:\x\Spechy-Setup.exe""#), "");
        assert_eq!(program_tail("Spechy-Setup.exe"), "");
    }

    #[test]
    fn updater_contract_is_an_update() {
        // updates.rs starts the downloaded file with exactly these arguments.
        let a = parse("/S /UPDATE /R");
        assert!(a.silent && a.update);
        assert_eq!(a.mode(), Mode::Update);
        assert_eq!(a.tail, "/S /UPDATE /R");
        assert_eq!(a.dir, None);
    }

    #[test]
    fn silent_without_update_is_headless() {
        assert_eq!(parse("/S").mode(), Mode::Silent);
        assert_eq!(parse("/S /NS /D=C:\\Apps\\Spechy").mode(), Mode::Silent);
        // NSIS only knows an upper-case /S.
        assert_eq!(parse("/s").mode(), Mode::Interactive);
        assert_eq!(parse("").mode(), Mode::Interactive);
        assert_eq!(parse("/update").mode(), Mode::Update);
    }

    #[test]
    fn folder_is_the_rest_of_the_line() {
        let a = parse(r"/S /D=C:\Program Files\My Apps\Spechy");
        assert_eq!(a.dir.as_deref(), Some(r"C:\Program Files\My Apps\Spechy"));
        assert!(a.silent);
        // A /D= inside a word is not the folder switch.
        assert_eq!(parse("/ARGS=x/D=y").dir, None);
    }

    #[test]
    fn interactive_runs_silent_with_the_chosen_folder_last() {
        let a = parse("/NS /D=C:\\Old");
        assert_eq!(interactive_inner(&a, r"D:\Tools\Spechy\"), r"/S /NS /D=D:\Tools\Spechy");
        assert_eq!(interactive_inner(&parse(""), r"C:\U\Spechy"), r"/S /D=C:\U\Spechy");
        assert_eq!(interactive_inner(&parse("/S"), r"C:\U\Spechy"), r"/S /D=C:\U\Spechy");
    }

    #[test]
    fn quoted_tokens_stay_together() {
        assert_eq!(tokens(r#"/ARGS "--a b" /R"#), vec!["/ARGS", "\"--a b\"", "/R"]);
    }
}
