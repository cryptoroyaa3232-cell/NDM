//! "Run a program when a download finishes", the way IDM hands files to a virus scanner.
//!
//! The command is the user's own text from the settings, e.g. `"C:\Program Files\Scanner\scan.exe" /file "%FILE%"`.
//! It is split into arguments here and started directly, never through a shell, so a file name can not add commands.

use std::path::Path;

/// Splits a command line into program and arguments. Double quotes group words; `%FILE%` becomes `file`.
pub fn split_command(line: &str, file: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    args.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        args.push(cur);
    }
    args.into_iter().map(|a| a.replace("%FILE%", file)).collect()
}

/// Starts the command for `file` in the background. Does nothing for an empty command and on Android.
pub fn run(line: &str, file: &Path) {
    if cfg!(target_os = "android") || line.trim().is_empty() {
        return;
    }
    let args = split_command(line, &file.to_string_lossy());
    let Some((program, rest)) = args.split_first() else { return };
    let (program, rest) = (program.clone(), rest.to_vec());
    std::thread::spawn(move || {
        let mut cmd = std::process::Command::new(&program);
        cmd.args(&rest)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        match cmd.status() {
            Ok(s) if !s.success() => {
                tracing::warn!(program = %program, code = ?s.code(), "after-download command failed")
            }
            Err(e) => tracing::warn!(program = %program, error = %e, "after-download command did not start"),
            Ok(_) => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::split_command;

    #[test]
    fn splits_quotes_and_substitutes_the_file() {
        let a = split_command(r#""C:\Program Files\AV\scan.exe" /f "%FILE%" -x"#, r"C:\Dl\a b.zip");
        assert_eq!(a, vec![r"C:\Program Files\AV\scan.exe", "/f", r"C:\Dl\a b.zip", "-x"]);
    }

    #[test]
    fn a_hostile_file_name_stays_one_argument() {
        let a = split_command("scan %FILE%", "x; rm -rf / && evil");
        assert_eq!(a, vec!["scan", "x; rm -rf / && evil"]);
    }

    #[test]
    fn empty_input_has_no_command() {
        assert!(split_command("   ", "f").is_empty());
    }
}
