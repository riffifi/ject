use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn assert_success(output: Output) -> Output {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
fn concurrent_locked_installs_share_a_cold_git_cache() {
    let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let scratch = Scratch(std::env::temp_dir().join(format!(
        "ject-git-race-{}-{}",
        std::process::id(),
        unique.as_nanos()
    )));
    let dependency = scratch.0.join("dependency");
    let seed = scratch.0.join("seed");
    fs::create_dir_all(&dependency).unwrap();
    fs::create_dir_all(&seed).unwrap();

    let git = |args: &[&str]| {
        assert_success(
            Command::new("git")
                .current_dir(&dependency)
                .args(args)
                .output()
                .unwrap(),
        )
    };
    let ject = || Command::new(env!("CARGO_BIN_EXE_ject"));

    assert_success(
        ject()
            .current_dir(&dependency)
            .args(["init", "--lib"])
            .output()
            .unwrap(),
    );
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&[
        "-c",
        "user.name=Ject Test",
        "-c",
        "user.email=ject@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-qm",
        "Fixture",
    ]);
    let revision = String::from_utf8(git(&["rev-parse", "HEAD"]).stdout).unwrap();
    let path = dependency.to_str().unwrap().replace('\\', "/");
    let url = format!("file:///{}", path.trim_start_matches('/'));
    assert_success(ject().current_dir(&seed).arg("init").output().unwrap());
    assert_success(
        ject()
            .current_dir(&seed)
            .env("JECT_HOME", scratch.0.join("warm"))
            .args(["add", "dependency", "--git", &url, "--rev", revision.trim()])
            .output()
            .unwrap(),
    );

    let cache = scratch.0.join("cold");
    let mut processes = Vec::new();
    for index in 0..12 {
        let consumer = scratch.0.join(format!("consumer-{index}"));
        fs::create_dir(&consumer).unwrap();
        for file in ["Ject.toml", "Ject.lock"] {
            fs::copy(seed.join(file), consumer.join(file)).unwrap();
        }
        processes.push(
            ject()
                .current_dir(consumer)
                .env("JECT_HOME", &cache)
                .args(["install", "--locked"])
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        );
    }
    let results: Vec<_> = processes
        .into_iter()
        .map(|child| child.wait_with_output().unwrap())
        .collect();
    for output in results {
        assert_success(output);
    }

    let repositories = fs::read_dir(cache.join("git/checkouts")).unwrap();
    let checkouts: Vec<_> = repositories
        .flat_map(|repository| fs::read_dir(repository.unwrap().path()).unwrap())
        .collect();
    assert_eq!(
        checkouts.len(),
        1,
        "expected exactly one published checkout"
    );
    assert!(checkouts
        .into_iter()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("Ject.toml")
        .is_file());
}
