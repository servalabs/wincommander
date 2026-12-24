// SPDX-License-Identifier: AGPL-3.0-or-later
//! Changes real files on a real volume and checks that the live index follows each one.
//! Usage: roundtrip [drive letter, default D]   (run elevated; the volume needs a change journal)
//! Works only inside one folder it creates in the volume root, and removes only that folder.
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use wincmd_fileindex::ntfs::journal::{self, Position};
use wincmd_fileindex::{AllowAll, EligibleVolume, FileIndexHost, HostAnswer, HostQuery};

/// How long a step may take to show up; a refresh runs when the table is two seconds old.
const STEP_TIMEOUT: Duration = Duration::from_secs(12);

struct Run {
    host: FileIndexHost,
    root: PathBuf,
    failures: usize,
}

impl Run {
    fn hits(&self, text: &str, scope: &Path) -> Vec<(String, u64)> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_secs())
            .unwrap_or(0);
        let request = HostQuery {
            text: text.into(),
            limit: 100,
            scope_path: Some(scope.display().to_string()),
            now_unix: now,
            ..HostQuery::default()
        };
        match self.host.search(&request, &mut AllowAll) {
            HostAnswer::Ready { hits, .. } => hits
                .into_iter()
                .map(|hit| (hit.path.to_lowercase(), hit.size))
                .collect(),
            _ => Vec::new(),
        }
    }

    fn has(&self, text: &str, scope: &Path, path: &Path) -> bool {
        let wanted = path.display().to_string().to_lowercase();
        self.hits(text, scope)
            .iter()
            .any(|(found, _)| *found == wanted)
    }

    fn size_of(&self, text: &str, path: &Path) -> Option<u64> {
        let wanted = path.display().to_string().to_lowercase();
        self.hits(text, &self.root)
            .into_iter()
            .find(|(found, _)| *found == wanted)
            .map(|(_, size)| size)
    }

    /// Passes once `check` holds, failing if it does not within the timeout.
    fn step(&mut self, name: &str, check: impl Fn(&Run) -> bool) {
        let started = Instant::now();
        let passed = loop {
            if check(self) {
                break true;
            }
            if started.elapsed() > STEP_TIMEOUT {
                break false;
            }
            std::thread::sleep(Duration::from_millis(250));
        };
        println!(
            "{} {name} ({:.1}s)",
            if passed { "PASS" } else { "FAIL" },
            started.elapsed().as_secs_f64()
        );
        if !passed {
            self.failures += 1;
        }
    }
}

fn main() {
    let drive = std::env::args()
        .nth(1)
        .and_then(|arg| arg.chars().next())
        .unwrap_or('D')
        .to_ascii_uppercase();
    match journal::query(drive) {
        Ok(Position::Active(_)) => {}
        Ok(Position::NoJournal) => {
            eprintln!(
                "{drive}: has no change journal; this tool never creates one. Nothing tested."
            );
            std::process::exit(2);
        }
        Err(error) => {
            eprintln!("{drive}: cannot read the change journal: {error} (run elevated)");
            std::process::exit(2);
        }
    }
    let root = PathBuf::from(format!(
        r"{drive}:\wincmd-fileindex-roundtrip-{}",
        std::process::id()
    ));
    fs::create_dir(&root).expect("create test folder");
    let host = FileIndexHost::new(Box::new(move || {
        vec![EligibleVolume {
            drive,
            identity: "roundtrip".into(),
        }]
    }));
    let mut run = Run {
        host,
        root: root.clone(),
        failures: 0,
    };

    let started = Instant::now();
    run.step("index for the volume is built", |run| {
        !matches!(
            run.host.search(
                &HostQuery {
                    text: "zq9".into(),
                    limit: 1,
                    ..HostQuery::default()
                },
                &mut AllowAll
            ),
            HostAnswer::Building
        )
    });
    println!("     built in {:.1}s", started.elapsed().as_secs_f64());

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| exercise(&mut run)));
    if result.is_err() {
        run.failures += 1;
        println!("FAIL a step panicked");
    }

    // Only the folder created above is removed, and only after checking its name.
    let name = root
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if root.parent() == Some(Path::new(&format!(r"{drive}:\")))
        && name.starts_with("wincmd-fileindex-roundtrip-")
    {
        let _ = fs::remove_dir_all(&root);
    }
    println!("{} failure(s)", run.failures);
    std::process::exit(if run.failures == 0 { 0 } else { 1 });
}

fn exercise(run: &mut Run) {
    let root = run.root.clone();
    let alpha = root.join("zq9-alpha.txt");
    let beta = root.join("zq9-beta.txt");
    fs::write(&alpha, "hello").unwrap();
    run.step("created file is found", |run| {
        run.has("zq9 alpha", &root, &alpha)
    });

    fs::rename(&alpha, &beta).unwrap();
    run.step("renamed file: old name gone, new name found", |run| {
        run.has("zq9 beta", &root, &beta) && !run.has("zq9 alpha", &root, &alpha)
    });

    let folder = root.join("zq9-dir");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("zq9-inner1.txt"), "1").unwrap();
    fs::write(folder.join("zq9-inner2.txt"), "22").unwrap();
    run.step("new folder with files is found", |run| {
        run.has("zq9 inner1", &root, &folder.join("zq9-inner1.txt"))
            && run.has("zq9 inner2", &root, &folder.join("zq9-inner2.txt"))
    });

    let renamed = root.join("zq9-dir2");
    fs::rename(&folder, &renamed).unwrap();
    run.step(
        "renamed folder: children found under the new path, not the old",
        |run| {
            run.has("zq9 inner1", &root, &renamed.join("zq9-inner1.txt"))
                && run.has("zq9 inner2", &root, &renamed.join("zq9-inner2.txt"))
                && !run.has("zq9 inner1", &root, &folder.join("zq9-inner1.txt"))
                && run.has("zq9 inner1", &renamed, &renamed.join("zq9-inner1.txt"))
                && run.hits("zq9 inner1", &folder).is_empty()
        },
    );

    let target = root.join("zq9-target");
    fs::create_dir(&target).unwrap();
    let moved = target.join("zq9-dir2");
    fs::rename(&renamed, &moved).unwrap();
    run.step("folder moved into another folder: paths updated", |run| {
        run.has("zq9 inner1", &root, &moved.join("zq9-inner1.txt"))
            && !run.has("zq9 inner1", &root, &renamed.join("zq9-inner1.txt"))
            && run.has("zq9 inner2", &target, &moved.join("zq9-inner2.txt"))
            && run.hits("zq9 inner2", &renamed).is_empty()
    });

    let link = root.join("zq9-link.txt");
    fs::hard_link(&beta, &link).unwrap();
    run.step("hard link: both names found", |run| {
        run.has("zq9 beta", &root, &beta) && run.has("zq9 link", &root, &link)
    });

    fs::remove_file(&beta).unwrap();
    run.step("one link deleted: the other remains", |run| {
        run.has("zq9 link", &root, &link) && !run.has("zq9 beta", &root, &beta)
    });

    fs::remove_file(&link).unwrap();
    run.step("last link deleted: file gone", |run| {
        !run.has("zq9 link", &root, &link)
    });

    let grow = root.join("zq9-grow.txt");
    fs::write(&grow, "0123456789").unwrap();
    run.step("new file reports its size", |run| {
        run.size_of("zq9 grow", &grow) == Some(10)
    });
    fs::write(&grow, vec![b'x'; 5000]).unwrap();
    run.step("written file: size updated", |run| {
        run.size_of("zq9 grow", &grow) == Some(5000)
    });
}
