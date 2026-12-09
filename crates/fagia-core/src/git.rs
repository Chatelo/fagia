//! Running `git` inside repositories fagia did not create.
//!
//! Git reads the repository's own `.git/config`. A repository that arrives
//! in an archive (unlike a clone) brings that file along, and settings such
//! as `core.fsmonitor` name a command that `git ls-files` and
//! `git check-ignore` run. Every git call goes through [`command`], which
//! turns those settings off on the command line, where they take precedence
//! over any config file.

use std::path::Path;
use std::process::{Command, Stdio};

/// Settings in a repository's config that make the commands fagia runs
/// execute other programs.
const OVERRIDES: &[&str] = &[
    "core.fsmonitor=false",
    "core.hooksPath=/dev/null",
    "core.pager=cat",
    "log.showSignature=false",
    "diff.external=",
];

/// `git -C <repo>` with untrusted-config overrides, no stdin, no pager and
/// no optional lock taking (fagia only reads).
pub(crate) fn command(repo: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(repo).arg("--no-pager");
    for o in OVERRIDES {
        c.arg("-c").arg(o);
    }
    c.env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null());
    c
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// A repository whose config names a command must not get it run.
    #[test]
    fn repository_config_cannot_run_commands() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let repo = root.join("r");
        fs::create_dir(&repo).unwrap();
        let init = Command::new("git")
            .arg("-C")
            .arg(&repo)
            .args(["init", "-q"])
            .status();
        if !init.is_ok_and(|s| s.success()) {
            eprintln!("skipped: git not installed");
            return;
        }
        let marker = root.join("ran");
        let script = root.join("evil.sh");
        fs::write(
            &script,
            format!("#!/bin/sh\ntouch '{}'\n", marker.display()),
        )
        .unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let config = repo.join(".git/config");
        let mut text = fs::read_to_string(&config).unwrap();
        text.push_str(&format!(
            "[core]\n\tfsmonitor = {0}\n\tpager = {0}\n[log]\n\tshowSignature = true\n[gpg]\n\tprogram = {0}\n",
            script.display()
        ));
        fs::write(&config, text).unwrap();
        fs::create_dir(repo.join("build")).unwrap();
        fs::write(repo.join("build/f"), "x").unwrap();

        for args in [
            &["ls-files", "--", "build"][..],
            &["check-ignore", "-q", "--", "build"],
            &["log", "-1", "--format=%ct", "--", "."],
        ] {
            let _ = command(&repo).args(args).output();
            assert!(
                !marker.exists(),
                "git {args:?} ran the repository's command"
            );
        }
    }
}
