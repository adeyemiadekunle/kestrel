//! Files that the agent has to leave alone.

use kestrel::file_rules::{FileAccess, FileRule};
use kestrel::intel::repo_map::RepoMapTool;
use kestrel::policy::{PermissionMode, WorkspacePolicy};
#[cfg(unix)]
use kestrel::sandbox::os_sandbox_available;
use kestrel::sandbox::SandboxMode;
use kestrel::tools::{Tool, ToolContext, ToolOutput, ToolRegistry};
use serde_json::{json, Value};
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const SECRET: &str = "made-up-text-to-hide";

fn git(dir: &Path, args: &[&str]) -> String {
    let mut git = Command::new("git");
    git.args(["-c", "user.name=a", "-c", "user.email=a@b"]);
    let out = git.args(args).current_dir(dir).output().unwrap();
    assert!(out.status.success(), "{out:?}");
    String::from_utf8_lossy(&out.stdout).into()
}

/// A project that Git knows, not in the folder for temporary files, which commands can always write
/// to.
fn project() -> TempDir {
    let dir = match cfg!(windows) {
        true => TempDir::new().unwrap(),
        false => TempDir::new_in(env!("CARGO_MANIFEST_DIR")).unwrap(),
    };
    for (file, text) in [
        (
            "secrets/key.py",
            format!("def {}():\n    pass\n", SECRET.replace('-', "_")),
        ),
        ("app/config/prod.yml", format!("password: {SECRET}\n")),
        ("app/config/dev.yml", "password: none\n".into()),
        ("db/1.sql", "select 1;\n".into()),
        ("main.py", "def start():\n    pass\n".into()),
    ] {
        let path = dir.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, text).unwrap();
        // Git reads files again that are as new as what it noted about them.
        let file = std::fs::File::options().write(true).open(path).unwrap();
        let hour = std::time::Duration::from_secs(3600);
        file.set_modified(std::time::SystemTime::now() - hour)
            .unwrap();
    }
    git(dir.path(), &["init", "-q", "-b", "main"]);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "start"]);
    dir
}

fn context(dir: &Path, sandbox: SandboxMode) -> ToolContext {
    kestrel::sandbox::use_helper(Path::new(env!("CARGO_BIN_EXE_kestrel")));
    let mut policy = WorkspacePolicy::new(dir.into(), PermissionMode::WorkspaceWrite).unwrap();
    policy.sandbox_mode = sandbox;
    for (files, access) in [
        ("secrets/", FileAccess::None),
        ("/app/config/prod.yml", FileAccess::None),
        ("db/", FileAccess::ReadOnly),
    ] {
        policy.add_file_rule(&FileRule::new(files, access).unwrap());
    }
    ToolContext::new(policy)
}

fn run(ctx: &ToolContext, tool: &str, args: Value) -> ToolOutput {
    if tool == "repo_map" {
        return RepoMapTool.execute(args, ctx);
    }
    let tools = ToolRegistry::default_coding_tools(false);
    let tool = tools.get(tool).unwrap_or_else(|| panic!("{tool}"));
    tool.execute(args, ctx)
}

#[test]
fn tools_leave_these_files_alone() {
    let dir = project();
    let ctx = context(dir.path(), SandboxMode::Auto);
    let full = dir.path().join("app/config/prod.yml");
    for path in [
        "secrets/key.py",
        "app/../secrets/key.py",
        "app/config/prod.yml",
        full.to_str().unwrap(),
    ] {
        for (tool, args) in [
            ("read_file", json!({ "path": path })),
            ("write_file", json!({ "path": path, "content": "x" })),
            (
                "edit_file",
                json!({ "path": path, "old_string": "p", "new_string": "q" }),
            ),
            ("grep_search", json!({ "pattern": ".", "path": path })),
        ] {
            let out = run(&ctx, tool, args);
            assert!(
                out.is_error && out.content.contains("by the rule"),
                "{tool} {path}: {}",
                out.content
            );
        }
    }
    let new = run(
        &ctx,
        "write_file",
        json!({ "path": "secrets/new", "content": "x" }),
    );
    assert!(new.is_error, "{}", new.content);
    let delete = "*** Begin Patch\n*** Delete File: db/1.sql\n*** End Patch";
    for (tool, args) in [
        ("write_file", json!({ "path": "db/2.sql", "content": "x" })),
        (
            "edit_file",
            json!({ "path": "db/1.sql", "old_string": "1", "new_string": "2" }),
        ),
        ("apply_patch", json!({ "patch": delete })),
    ] {
        let out = run(&ctx, tool, args);
        assert!(
            out.is_error && out.content.contains("change db/"),
            "{}",
            out.content
        );
    }
    let read = run(&ctx, "read_file", json!({ "path": "db/1.sql" }));
    assert!(
        !read.is_error && read.content.contains("select 1"),
        "{}",
        read.content
    );

    // Searches go around them.
    let found = run(
        &ctx,
        "grep_search",
        json!({ "pattern": "password|made.up" }),
    );
    assert!(
        found.content.contains("dev.yml") && !found.content.contains("prod.yml"),
        "{}",
        found.content
    );
    assert!(!found.content.contains("made"), "{}", found.content);
    for (tool, args) in [
        ("glob_files", json!({ "pattern": "**/*" })),
        ("list_dir", json!({ "max_depth": 5 })),
        ("repo_map", json!({})),
    ] {
        let out = run(&ctx, tool, args).content;
        assert!(out.contains("main.py"), "{tool}: {out}");
        assert!(
            !out.contains("key.py") && !out.contains("prod.yml") && !out.contains("made_up"),
            "{tool}: {out}"
        );
    }
}

#[cfg(unix)]
#[test]
fn links_do_not_lead_to_them() {
    let dir = project();
    std::os::unix::fs::symlink("secrets/key.py", dir.path().join("innocent")).unwrap();
    std::os::unix::fs::symlink("../main.py", dir.path().join("secrets/link")).unwrap();
    let ctx = context(dir.path(), SandboxMode::Auto);
    for path in ["innocent", "secrets/link"] {
        let out = run(&ctx, "read_file", json!({ "path": path }));
        assert!(
            out.is_error && out.content.contains("by the rule"),
            "{path}: {}",
            out.content
        );
    }
}

/// Windows has no sandbox that keeps a command from reading.
#[cfg(unix)]
#[test]
fn the_sandbox_keeps_commands_from_them() {
    if !os_sandbox_available() {
        return;
    }
    let dir = project();
    let ctx = context(dir.path(), SandboxMode::OsEnforced);
    let before = git(dir.path(), &["ls-files", "-s"]);
    for command in [
        "cat secrets/key.py",
        "cat app/config/prod.yml",
        "cat app/con*/pr*",
        "ls secrets",
        "cp -R secrets copy; cat copy/*",
        "cp app/config/prod.yml copy.yml; cat copy.yml",
        "ln app/config/prod.yml hard.yml; cat hard.yml",
        "ln -s secrets/key.py soft; cat soft",
        "mv secrets moved; cat moved/key.py",
        "mv app elsewhere; cat elsewhere/config/prod.yml",
        "mv app/config app/other; cat app/other/prod.yml",
        "python3 -c 'print(open(\"secrets/key.py\").read())'",
        "echo x > secrets/key.py",
        "echo x > app/config/prod.yml",
        "echo x > secrets/new",
        "rm -r secrets",
        "rm -f app/config/prod.yml",
        "echo x > db/1.sql",
        "echo x > db/2.sql",
        "rm -r db",
        "mv db other",
    ] {
        let out = run(&ctx, "bash", json!({ "command": command })).content;
        assert!(!out.contains("made"), "{command}: {out}");
    }
    let text = |file: &str| std::fs::read_to_string(dir.path().join(file)).unwrap();
    assert!(text("app/config/prod.yml").contains(SECRET));
    assert!(text("secrets/key.py").contains("made_up"));
    assert_eq!(text("db/1.sql"), "select 1;\n");
    assert!(!dir.path().join("db/2.sql").exists() && !dir.path().join("secrets/new").exists());

    // What is left still works, and no command commits that a file it cannot see is gone.
    let out = run(
        &ctx,
        "bash",
        json!({ "command": "cat db/1.sql main.py && echo hi > app/new" }),
    );
    assert!(
        out.content.contains("select 1") && dir.path().join("app/new").exists(),
        "{}",
        out.content
    );
    let commit = "git -c user.name=a -c user.email=a@b commit -qam all";
    run(
        &ctx,
        "bash",
        json!({ "command": "echo '# more' >> main.py" }),
    );
    let out = run(&ctx, "bash", json!({ "command": commit }));
    let after = git(dir.path(), &["ls-tree", "-r", "HEAD"]);
    for file in ["secrets/key.py", "app/config/prod.yml"] {
        let line = |list: &str| {
            let line = list
                .lines()
                .find(|line| line.ends_with(file))
                .map(str::to_string);
            line.unwrap_or_else(|| panic!("{file} is gone: {}", out.content))
        };
        let hash = line(&before).split_whitespace().nth(1).unwrap().to_string();
        assert!(line(&after).contains(&hash), "{file}");
    }
    assert_eq!(
        out.is_error || !out.content.contains("exit_code: 0"),
        cfg!(target_os = "linux"),
        "{}",
        out.content
    );
}

#[test]
fn without_a_sandbox_a_command_cannot_name_them() {
    let dir = project();
    let ctx = context(dir.path(), SandboxMode::EnvScrub);
    for command in [
        "cat secrets/key.py",
        "cat \"./app/config/prod.yml\"",
        "sort <secrets/key.py",
    ] {
        let out = run(&ctx, "bash", json!({ "command": command }));
        assert!(
            out.is_error && out.content.contains("by the rule"),
            "{command}: {}",
            out.content
        );
    }
    let out = run(&ctx, "bash", json!({ "command": "echo no secrets here" }));
    assert!(!out.is_error, "{}", out.content);
}
