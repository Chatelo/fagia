//! Safety tests: every disk safety rule must refuse.

use super::*;
use crate::disk::{Progress, ScanOptions, scan};
use crate::platform::Dirs;
use crate::platform::linux::LinuxPlatform;
use std::fs;
use std::process::Command;
use tempfile::TempDir;

struct Fx {
    tmp: TempDir,
    plat: LinuxPlatform,
    rules: RuleSet,
}

impl Fx {
    fn new() -> Self {
        let tmp = TempDir::new().unwrap();
        let home = tmp.path().canonicalize().unwrap().join("home");
        fs::create_dir_all(&home).unwrap();
        let dirs = Dirs {
            cache: home.join(".cache"),
            data: home.join(".local/share"),
            config: home.join(".config"),
            state: home.join(".local/state"),
            cargo_home: home.join(".cargo"),
            home,
        };
        let plat = LinuxPlatform::with_roots("/proc", "/sys", "/dev", dirs.clone());
        let rules = RuleSet::builtin(&dirs).unwrap();
        Self { tmp, plat, rules }
    }

    fn home(&self) -> PathBuf {
        self.plat.dirs().home.clone()
    }

    fn file(&self, rel: &str, len: usize) -> PathBuf {
        let p = self.home().join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, vec![b'x'; len]).unwrap();
        p
    }

    fn project(&self, name: &str) -> PathBuf {
        self.file(&format!("code/{name}/Cargo.toml"), 10);
        self.file(
            &format!("code/{name}/.pytest_cache/v/cache/lastfailed"),
            64 * 1024,
        );
        self.home().join(format!("code/{name}/.pytest_cache"))
    }

    fn gate(&self, protected: Vec<PathBuf>) -> Gate<'_> {
        Gate::with_parts(
            &self.plat,
            &self.rules,
            &self.home(),
            vec![PathBuf::from("/"), self.home()],
            protected,
            ActionLog::new(self.home().join(".local/state/fagia/actions.jsonl")),
            false,
        )
        .unwrap()
    }

    fn findings(&self) -> Vec<Finding> {
        scan(
            &self.plat,
            Some(&self.rules),
            &ScanOptions::new(self.home()),
            &Progress::default(),
        )
        .unwrap()
        .findings
    }

    fn plan(&self, gate: &Gate, mode: Mode) -> Plan {
        gate.plan(self.findings(), mode)
    }
}

fn item<'a>(plan: &'a Plan, suffix: &str) -> &'a PlanItem {
    plan.items
        .iter()
        .find(|i| i.finding.path.ends_with(suffix))
        .unwrap_or_else(|| panic!("no plan item {suffix}"))
}

fn run(gate: &Gate, plan: &Plan) -> CleanResult {
    gate.execute(plan, &AtomicBool::new(false), &mut |_| {})
}

#[test]
fn trash_then_undo_round_trip() {
    let fx = Fx::new();
    let target = fx.project("api");
    let gate = fx.gate(vec![]);
    let plan = fx.plan(&gate, Mode::Trash);
    assert!(item(&plan, "api/.pytest_cache").selected);
    let res = run(&gate, &plan);
    assert!(res.all_done(), "{:?}", res.results);
    assert!(!target.exists());
    let trashed = fx.home().join(".local/share/Trash/files/.pytest_cache");
    assert!(trashed.join("v/cache/lastfailed").exists());
    assert!(
        fx.home()
            .join(".local/share/Trash/info/.pytest_cache.trashinfo")
            .exists()
    );

    let entries = gate.log().read();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].action, "trash");
    assert_eq!(runs(gate.log())[0].restorable, 1);

    let (_, restored) = undo(gate.log(), None).unwrap();
    assert_eq!(restored[0].outcome, ItemOutcome::Done);
    assert!(target.join("v/cache/lastfailed").exists());
    assert!(undo(gate.log(), None).is_err(), "nothing left to undo");
}

#[test]
fn permanent_delete_removes() {
    let fx = Fx::new();
    let target = fx.project("api");
    let gate = fx.gate(vec![]);
    let res = run(&gate, &fx.plan(&gate, Mode::Permanent));
    assert!(res.all_done());
    assert!(!target.exists());
    assert!(
        !fx.home()
            .join(".local/share/Trash/files/.pytest_cache")
            .exists()
    );
    assert_eq!(gate.log().read()[0].action, "delete");
}

#[test]
fn symlink_escape_refused() {
    let fx = Fx::new();
    let outside = TempDir::new().unwrap();
    fs::create_dir_all(outside.path().join("target")).unwrap();
    fs::write(outside.path().join("Cargo.toml"), "x").unwrap();
    std::os::unix::fs::symlink(outside.path(), fx.home().join("linked")).unwrap();
    let gate = fx.gate(vec![]);
    let mut f = fx.findings().into_iter().next().unwrap_or_else(|| {
        Finding::from_match(
            PathBuf::new(),
            EntryKind::Dir,
            &crate::model::Match {
                rule_id: "test-caches".into(),
                category: "Test caches".into(),
                evidence: String::new(),
                report_only: false,
                regenerable: true,
                regenerate: None,
                risk: crate::model::Risk::Low,
                project_dir: None,
            },
        )
    });
    // A finding forged to point through the symlink.
    f.path = fx.home().join("linked/target");
    let plan = gate.plan(vec![f], Mode::Trash);
    let why = plan.items[0].refusal.clone().unwrap();
    assert!(why.contains("symlink"), "{why}");
    assert!(outside.path().join("target").exists());
}

#[test]
fn outside_root_refused() {
    let fx = Fx::new();
    let target = fx.project("api");
    let gate = Gate::with_parts(
        &fx.plat,
        &fx.rules,
        &fx.home().join("code/other"),
        vec![],
        vec![],
        ActionLog::new(fx.home().join("log.jsonl")),
        false,
    );
    // Root does not exist: no gate at all.
    assert!(gate.is_err());
    fs::create_dir_all(fx.home().join("code/other")).unwrap();
    let gate = Gate::with_parts(
        &fx.plat,
        &fx.rules,
        &fx.home().join("code/other"),
        vec![],
        vec![],
        ActionLog::new(fx.home().join("log.jsonl")),
        false,
    )
    .unwrap();
    let plan = gate.plan(fx.findings(), Mode::Trash);
    assert!(
        item(&plan, "api/.pytest_cache")
            .refusal
            .as_ref()
            .unwrap()
            .contains("outside")
    );
    assert!(target.exists());
}

#[test]
fn protected_paths_refused() {
    let fx = Fx::new();
    fx.project("keep");
    let gate = fx.gate(vec![fx.home().join("code/keep")]);
    let plan = fx.plan(&gate, Mode::Trash);
    let it = item(&plan, "keep/.pytest_cache");
    assert!(it.refusal.as_ref().unwrap().contains("protected"));
    assert!(!it.selected);
}

fn git(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .is_ok_and(|o| o.status.success())
}

#[test]
fn git_tracked_and_unignored_refused() {
    let fx = Fx::new();
    fx.project("tracked");
    fx.project("unignored");
    fx.project("ignored");
    for (name, ignore, add) in [
        ("tracked", false, true),
        ("unignored", false, false),
        ("ignored", true, false),
    ] {
        let dir = fx.home().join("code").join(name);
        if !git(&dir, &["init", "-q"]) {
            return; // git not installed
        }
        if ignore {
            fs::write(dir.join(".gitignore"), ".pytest_cache/\n").unwrap();
        }
        if add {
            assert!(git(&dir, &["add", "-f", ".pytest_cache"]));
            assert!(git(&dir, &["commit", "-qm", "x"]));
        }
    }
    let gate = fx.gate(vec![]);
    let plan = fx.plan(&gate, Mode::Trash);
    assert!(
        item(&plan, "tracked/.pytest_cache")
            .refusal
            .as_ref()
            .unwrap()
            .contains("tracked")
    );
    assert!(
        item(&plan, "unignored/.pytest_cache")
            .refusal
            .as_ref()
            .unwrap()
            .contains("not git-ignored")
    );
    assert!(item(&plan, "ignored/.pytest_cache").refusal.is_none());
}

#[test]
fn in_use_folder_refused() {
    let fx = Fx::new();
    let target = fx.project("busy");
    let mut child = Command::new("sleep")
        .arg("30")
        .current_dir(&target)
        .spawn()
        .unwrap();
    // Give /proc a moment to show the new process's cwd.
    std::thread::sleep(std::time::Duration::from_millis(100));
    let gate = fx.gate(vec![]);
    let plan = fx.plan(&gate, Mode::Trash);
    let why = item(&plan, "busy/.pytest_cache").refusal.clone();
    let _ = child.kill();
    let _ = child.wait();
    assert!(why.unwrap().contains("in use by process"));
}

/// A process that starts using an item midway through the run must still
/// stop it from being cleaned.
#[test]
fn folder_used_after_the_run_started_is_skipped() {
    let fx = Fx::new();
    let dirs = [fx.project("a"), fx.project("b")];
    let gate = fx.gate(vec![]);
    let plan = fx.plan(&gate, Mode::Trash);
    let mut child = None;
    let res = gate.execute(&plan, &AtomicBool::new(false), &mut |_| {
        if child.is_none() {
            let left = dirs.iter().find(|d| d.exists()).unwrap();
            child = Command::new("sleep")
                .arg("30")
                .current_dir(left)
                .spawn()
                .ok();
        }
    });
    let mut child = child.unwrap();
    let _ = child.kill();
    let _ = child.wait();
    assert_eq!(res.results[0].outcome, ItemOutcome::Done);
    assert_eq!(res.results[1].outcome, ItemOutcome::Skipped);
    let why = res.results[1].detail.as_deref().unwrap();
    assert!(why.contains("in use by process"), "{why}");
}

#[test]
fn growth_since_dry_run_is_skipped() {
    let fx = Fx::new();
    let target = fx.project("grow");
    let gate = fx.gate(vec![]);
    let plan = fx.plan(&gate, Mode::Trash);
    fx.file("code/grow/.pytest_cache/new.bin", 4 << 20);
    let res = run(&gate, &plan);
    assert_eq!(res.results[0].outcome, ItemOutcome::Skipped);
    assert!(res.results[0].detail.as_ref().unwrap().contains("grew"));
    assert!(target.exists());
    assert_eq!(gate.log().read()[0].outcome, "skipped");
}

#[test]
fn vanished_evidence_is_skipped() {
    let fx = Fx::new();
    let marker = fx.file("code/gone/Makefile", 10);
    fx.file("code/gone/build/obj", 64 * 1024);
    let gate = fx.gate(vec![]);
    let mut plan = fx.plan(&gate, Mode::Trash);
    plan.select(&[0]);
    fs::rename(marker, fx.tmp.path().join("moved.toml")).unwrap();
    let res = run(&gate, &plan);
    assert!(res.results[0].detail.as_ref().unwrap().contains("evidence"));
    assert!(fx.home().join("code/gone/build").exists());
}

#[test]
fn swapped_for_symlink_after_plan_is_skipped() {
    let fx = Fx::new();
    let target = fx.project("swap");
    let outside = TempDir::new().unwrap();
    let gate = fx.gate(vec![]);
    let plan = fx.plan(&gate, Mode::Trash);
    fs::rename(&target, fx.tmp.path().join("real-cache")).unwrap();
    std::os::unix::fs::symlink(outside.path(), &target).unwrap();
    let res = run(&gate, &plan);
    assert_eq!(res.results[0].outcome, ItemOutcome::Skipped);
    assert!(outside.path().exists());
}

#[test]
fn cancel_stops_before_next_item() {
    let fx = Fx::new();
    let a = fx.project("a");
    let b = fx.project("b");
    let gate = fx.gate(vec![]);
    let plan = fx.plan(&gate, Mode::Trash);
    let cancel = AtomicBool::new(false);
    let mut seen = 0;
    let res = gate.execute(&plan, &cancel, &mut |_| {
        seen += 1;
        cancel.store(true, Ordering::SeqCst);
    });
    assert!(res.interrupted);
    assert_eq!(seen, 2);
    assert_eq!(
        res.results
            .iter()
            .filter(|r| r.outcome == ItemOutcome::Done)
            .count(),
        1
    );
    assert!(a.exists() != b.exists(), "exactly one item handled");
}

#[test]
fn running_as_root_refused_without_flag() {
    let fx = Fx::new();
    let plat = LinuxPlatform::with_roots("/proc", "/sys", "/dev", fx.plat.dirs().clone())
        .with_effective_uid(0);
    let log = ActionLog::new(fx.home().join("log.jsonl"));
    let err = Gate::with_parts(
        &plat,
        &fx.rules,
        &fx.home(),
        vec![],
        vec![],
        log.clone(),
        false,
    )
    .err()
    .unwrap();
    assert!(err.to_string().contains("--as-root"));
    assert!(Gate::with_parts(&plat, &fx.rules, &fx.home(), vec![], vec![], log, true).is_ok());
}

#[test]
fn trash_contents_and_providers_refused() {
    let fx = Fx::new();
    fx.file(".local/share/Trash/files/old.bin", 10);
    let gate = fx.gate(vec![]);
    let plan = fx.plan(&gate, Mode::Trash);
    assert!(
        item(&plan, "share/Trash")
            .refusal
            .as_ref()
            .unwrap()
            .contains("fagia trash --empty")
    );
    let docker = crate::providers::docker::parse(
        r#"{"Reclaimable":"1GB (50%)","Size":"2GB","TotalCount":"3","Type":"Images"}"#,
    );
    let plan = gate.plan(docker, Mode::Permanent);
    assert!(
        plan.items[0]
            .refusal
            .as_ref()
            .unwrap()
            .contains("docker image prune")
    );
}

/// Even a hand-picked item (the TUI selects whatever the user marks) is
/// refused inside installed software, app data or a bin folder; known
/// caches named by path rules stay cleanable.
#[test]
fn installed_software_refused_even_when_picked() {
    let fx = Fx::new();
    let gate = fx.gate(vec![]);
    let pick = |rel: &str| {
        let path = fx.home().join(rel);
        fs::create_dir_all(&path).unwrap();
        let m = crate::model::Match {
            rule_id: "node-modules".into(),
            category: "Node deps".into(),
            evidence: "picked by hand".into(),
            report_only: false,
            regenerable: true,
            regenerate: None,
            risk: crate::model::Risk::Low,
            project_dir: None,
        };
        Finding::from_match(path, EntryKind::Dir, &m)
    };
    let refused = [
        ".nvm/versions/node/v24/lib/node_modules/npm/node_modules",
        ".local/share/pnpm/.tools/pnpm/10/node_modules",
        ".config/google-chrome/Default/IndexedDB",
        ".ssh",
        "bin/mytool",
        "code/app/node_modules/esbuild/bin",
        "tools/venv/lib/site-packages/pkg",
    ];
    let mut findings: Vec<Finding> = refused.iter().map(|r| pick(r)).collect();
    findings.push(pick(".npm"));
    let plan = gate.plan(findings, Mode::Trash);
    for rel in refused {
        let it = item(&plan, rel);
        assert!(!it.selected, "{rel}");
        let why = it
            .refusal
            .as_deref()
            .unwrap_or_else(|| panic!("{rel} not refused"));
        assert!(why.contains("inside"), "{rel}: {why}");
    }
    assert!(
        item(&plan, ".npm")
            .refusal
            .as_deref()
            .is_some_and(|why| why.contains("inside")),
        "npm cache is protected"
    );
}

/// The second clean reuses the trash name the first undo freed.
#[test]
fn undo_works_again_after_cleaning_the_same_path_again() {
    let fx = Fx::new();
    let gate = fx.gate(vec![]);
    for round in 1..=2 {
        let target = fx.project("api");
        assert!(run(&gate, &fx.plan(&gate, Mode::Trash)).all_done());
        assert!(!target.exists());
        undo(gate.log(), None).unwrap_or_else(|e| panic!("round {round}: {e}"));
        assert!(target.exists(), "round {round}");
        assert!(undo(gate.log(), None).is_err(), "nothing left to undo");
    }
}

/// Once the trash is emptied its names are free again: an old run must not
/// claim the item a newer run put under the same name.
#[test]
fn undo_ignores_a_run_whose_trash_name_was_reused() {
    let fx = Fx::new();
    let gate = fx.gate(vec![]);
    let old = fx.project("old");
    assert!(run(&gate, &fx.plan(&gate, Mode::Trash)).all_done());
    let trash = fx.home().join(".local/share/Trash");
    for d in ["files", "info"] {
        fs::rename(trash.join(d), fx.tmp.path().join(d)).unwrap();
    }
    let new = fx.project("new");
    assert!(run(&gate, &fx.plan(&gate, Mode::Trash)).all_done());

    let (_, restored) = undo(gate.log(), None).unwrap();
    assert_eq!(restored.len(), 1, "{restored:?}");
    assert!(new.exists() && !old.exists());
}

#[test]
fn undo_restores_a_folder_whose_name_is_not_utf8() {
    use std::os::unix::ffi::OsStrExt;
    let fx = Fx::new();
    let dir = fx.home().join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("a.txt"), "a").unwrap();
    let gate = fx.gate(vec![]);
    let picked = Finding::picked(dir.clone(), EntryKind::Dir, 4096, 1, 0);
    let mut plan = gate.plan(vec![picked], Mode::Trash);
    plan.select(&[0]);
    assert!(run(&gate, &plan).all_done());
    assert!(!dir.exists());

    undo(gate.log(), None).unwrap();
    assert!(dir.join("a.txt").exists());
}

/// A folder picked by hand in the folder browser has no rule: it is never
/// preselected, it can be trashed and undone, and the gate still refuses
/// home itself, hidden folders in home, git work (inside or below it) and
/// report-only trees.
#[test]
fn picked_folder_trashes_but_path_checks_still_refuse() {
    let fx = Fx::new();
    fx.file("old-stuff/notes/a.txt", 4096);
    fx.file(".mt5/data.bin", 10);
    fx.file("projects/app/work/b.txt", 10);
    fx.file("py/.venv/pyvenv.cfg", 10);
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .current_dir(fx.home().join("projects/app"))
            .status()
            .unwrap()
            .success()
    );
    let pick = |rel: &str| {
        let path = if rel.is_empty() {
            fx.home()
        } else {
            fx.home().join(rel)
        };
        Finding::picked(path, EntryKind::Dir, 4096, 1, 0)
    };
    let gate = fx.gate(vec![]);
    let mut plan = gate.plan(
        vec![
            pick("old-stuff"),
            pick(""),
            pick(".mt5"),
            pick("projects/app/work"),
            pick("projects"),
            pick("py/.venv"),
        ],
        Mode::Trash,
    );
    assert!(plan.items.iter().all(|i| !i.selected), "never preselected");
    for rel in [".mt5", "projects/app/work", "py/.venv"] {
        assert!(item(&plan, rel).refusal.is_some(), "{rel} not refused");
    }
    let why = item(&plan, "projects").refusal.as_deref().unwrap_or("");
    assert!(why.contains("git repository"), "{why}");
    assert!(
        plan.items
            .iter()
            .any(|i| i.finding.path == fx.home() && i.refusal.is_some()),
        "home itself not refused"
    );
    assert!(item(&plan, "old-stuff").refusal.is_none());

    let all: Vec<usize> = (0..plan.items.len()).collect();
    plan.select(&all);
    let res = run(&gate, &plan);
    assert!(res.all_done(), "{:?}", res.results);
    assert_eq!(res.results.len(), 1);
    assert!(!fx.home().join("old-stuff").exists());

    undo(gate.log(), None).unwrap();
    assert!(fx.home().join("old-stuff/notes/a.txt").exists());
}

#[test]
fn report_only_virtual_environment_is_hidden_and_refused() {
    let fx = Fx::new();
    fx.file("code/py/.venv/pyvenv.cfg", 10);
    fx.file("code/py/.venv/lib/x.py", 10);
    let gate = fx.gate(vec![]);
    let plan = fx.plan(&gate, Mode::Trash);
    assert!(
        plan.items
            .iter()
            .all(|i| !i.finding.path.ends_with(".venv")),
        "virtual environment listed as a suspect"
    );

    let path = fx.home().join("code/py/.venv");
    let m = crate::model::Match {
        rule_id: "python-venv".into(),
        category: "Python venv".into(),
        evidence: "pyvenv.cfg inside".into(),
        report_only: true,
        regenerable: true,
        regenerate: None,
        risk: crate::model::Risk::Medium,
        project_dir: None,
    };
    let plan = gate.plan(
        vec![Finding::from_match(path, EntryKind::Dir, &m)],
        Mode::Trash,
    );
    assert!(!plan.items[0].selected);
    assert!(plan.items[0].refusal.as_deref().unwrap().contains("inside"));
    assert!(fx.home().join("code/py/.venv").exists());
}
